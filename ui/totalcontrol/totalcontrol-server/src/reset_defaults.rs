//! The channel-family field table.
//!
//! One table owns the state value, the setter write and the reset default of
//! every served channel property.  The reset, the serializer and the set
//! path all use it, so a field cannot be served in one place and forgotten in
//! another.
//!
//! The defaults are the host's post-reset state, verified with the dirty-state
//! experiment (see `docs/work/REMOTE-PROTOCOL-LAWS.md` §9).  The host builds
//! its model with the same transition, so the constructor and the reset share
//! this table.

use totalcontrol_core::channel::{Dynamics, EqBand, EqBandType, InputEq};
use totalcontrol_core::{InputChannel, InputLevel, OutputChannel, PlaybackChannel, RmeDevice};

/// First field in the host reset range.
pub const FIELD_MIN: u16 = 0x00;
/// Last field in the full host reset range.  The UCX serves through `0x33`.
pub const FIELD_MAX: u16 = 0x54;

/// Properties the input serializer emits for a displayed strip.
pub const INPUT_FIELDS: &[u16] = &[
    0x0002, 0x0003, 0x0004, 0x0005, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b, 0x000d,
    0x000e, 0x000f, 0x0010, 0x0011, 0x0014, 0x0015, 0x0016, 0x0017, 0x0018, 0x0019,
    0x001a, 0x001b, 0x001c, 0x001d, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023,
    0x0024, 0x0025, 0x0026, 0x0027, 0x0028, 0x0029, 0x002a, 0x002b, 0x002c, 0x002d,
    0x002e, 0x002f, 0x0033,
];

/// Properties the playback serializer emits for a displayed strip.
pub const PLAYBACK_FIELDS: &[u16] = &[
    0x0002, 0x0003, 0x0004, 0x0005, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b, 0x000f,
    0x0010, 0x0011, 0x0033,
];

/// Properties the output serializer emits for a displayed strip.
pub const OUTPUT_FIELDS: &[u16] = &[
    0x0002, 0x0003, 0x0004, 0x0005, 0x0007, 0x0008, 0x0009, 0x000a, 0x000b, 0x000f,
    0x0010, 0x0011, 0x0015, 0x0016, 0x0017, 0x0018, 0x0019, 0x001a, 0x001b, 0x001c,
    0x001d, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023, 0x0024, 0x0025, 0x0026,
    0x0027, 0x0028, 0x0029, 0x002a, 0x002b, 0x002c, 0x002d, 0x002e, 0x002f, 0x0033,
];

/// The mono device values a hidden side of a linked pair keeps.
pub const HIDDEN_FIELDS: &[u16] = &[0x0005, 0x0007, 0x0033];

/// The three channel families.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Input,
    Playback,
    Output,
}

/// The EQ state the host writes at Total Reset.
pub fn factory_eq() -> InputEq {
    InputEq {
        enabled: false,
        bands: [
            EqBand {
                band_type: EqBandType::LowShelf,
                freq_hz: 80,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                band_type: EqBandType::Bell,
                freq_hz: 1_000,
                q: 1.0,
                gain_db: 0.0,
            },
            EqBand {
                band_type: EqBandType::HighShelf,
                freq_hz: 5_000,
                q: 1.0,
                gain_db: 0.0,
            },
        ],
        low_cut_freq_hz: 20,
        low_cut_slope_db_oct: 12,
        low_cut_enabled: false,
    }
}

/// The dynamics state the host writes at Total Reset.
pub fn factory_dynamics() -> Dynamics {
    Dynamics {
        on: false,
        gain_db: 0.0,
        attack_ms: 9,
        release_ms: 299,
        comp_threshold_db: -30.0,
        comp_ratio: 1.0,
        exp_threshold_db: -60.0,
        exp_ratio: 1.0,
        auto_level: false,
        auto_max_gain_db: 6.0,
        auto_headroom_db: 6.0,
        auto_rise_s: 5.0,
    }
}

/// The descriptor default of one property.  `None` for a name, a status
/// record the model does not carry, the link field, or a property outside the
/// table.
pub fn scalar_default(family: Family, property: u16) -> Option<f32> {
    Some(match property {
        0x0002 => 0.0,   // mute
        0x0003 => -65.0, // FX return
        0x0004 => 1.0,   // reference level
        0x0005 => 0.0,   // preamp gain
        0x0007 => 0.0,   // phase
        0x0008 => 0.0,   // M/S
        0x0009 => 1.0,   // width
        0x000a => 0.0,   // PFL
        0x000b => -300.0, // FX send; the host stores off, not -65
        0x000d if family == Family::Input => 0.0, // phantom
        0x000e if family == Family::Input => 0.0, // instrument
        0x000f => 0.0,   // record
        0x0010 if family == Family::Input => 0.0, // auto set
        0x0011 => -1.0,  // talkback select
        0x0014 if family == Family::Input => 0.0, // pad
        0x0015 => 0.0,   // low cut enable
        0x0016 => 0.0,   // EQ enable
        0x0017 => 1.0,   // low cut slope, 12 dB/oct
        0x0018 => 20.0,  // low cut frequency
        0x0019 => 80.0,  // band 1 frequency
        0x001a => 1.0,   // band 1 Q
        0x001b => 0.0,   // band 1 gain
        0x001c => 1_000.0, // band 2 frequency
        0x001d => 1.0,   // band 2 Q
        0x001e => 0.0,   // band 2 gain
        0x001f => 5_000.0, // band 3 frequency
        0x0020 => 1.0,   // band 3 Q
        0x0021 => 0.0,   // band 3 gain
        0x0022 => 1.0,   // band 1 type, low shelf
        0x0023 => 1.0,   // band 3 type, high shelf
        0x0024 => 0.0,   // auto level
        0x0025 => 0.0,   // dynamics
        0x0026 => 6.0,   // auto max gain
        0x0027 => 6.0,   // auto headroom
        0x0028 => 5.0,   // auto rise
        0x0029 => 0.0,   // comp gain
        0x002a => 10.0,  // attack, ms + 1
        0x002b => 300.0, // release, ms + 1
        0x002c => -30.0, // comp threshold
        0x002d => 1.0,   // comp ratio
        0x002e => -60.0, // exp threshold
        0x002f => 1.0,   // exp ratio
        0x0030 => 0.0,
        0x0033 => 0.0,
        _ => return None,
    })
}

fn on(value: f32) -> bool {
    value >= 0.5
}

fn switch(value: bool) -> f32 {
    if value {
        1.0
    } else {
        0.0
    }
}

/// The state code of the low-cut slope: 6/12/18/24 dB per octave = 0..3.
pub fn low_cut_slope_code(db_oct: u8) -> f32 {
    (db_oct / 6).saturating_sub(1).min(3) as f32
}

/// Inverse of [`low_cut_slope_code`].
pub fn low_cut_slope_db(code: f32) -> u8 {
    (code.round().clamp(0.0, 3.0) as u8 + 1) * 6
}

/// The state code of a band type.
pub fn band_type_code(band: usize, kind: EqBandType) -> f32 {
    match (band, kind) {
        (0, EqBandType::LowShelf) => 1.0,
        (2, EqBandType::HighShelf) => 1.0,
        (2, EqBandType::LowPass) => 2.0,
        _ => 0.0,
    }
}

pub fn band_type_from_code(band: usize, code: f32) -> EqBandType {
    match (band, code.round().clamp(0.0, 3.0) as u8) {
        (0, 1) => EqBandType::LowShelf,
        (2, 1) => EqBandType::HighShelf,
        (2, 2) => EqBandType::LowPass,
        _ => EqBandType::Bell,
    }
}

/// Read one property of an input strip in state units.
pub fn read_input(channel: &InputChannel, property: u16) -> Option<f32> {
    Some(match property {
        0x0002 => switch(channel.mute),
        0x0003 => channel.rev_return_db,
        0x0004 => channel
            .level
            .map(|level| level.code() as f32)
            .unwrap_or(channel.ref_level as f32),
        0x0005 => channel
            .gain
            .map(|gain| gain as f32)
            .unwrap_or(channel.gain_value),
        0x0007 => switch(channel.phase),
        0x0008 => switch(channel.ms_proc),
        0x0009 => channel.width,
        0x000a => switch(channel.pfl),
        0x000b => channel.fx_send_db,
        0x000d => switch(channel.phantom),
        0x000e => switch(channel.instrument),
        0x000f => switch(channel.record),
        0x0010 => switch(channel.autoset),
        0x0011 => channel.talkback_select,
        0x0014 => switch(channel.pad),
        0x0015 => switch(channel.eq.as_ref()?.low_cut_enabled),
        0x0016 => switch(channel.eq.as_ref()?.enabled),
        0x0017 => low_cut_slope_code(channel.eq.as_ref()?.low_cut_slope_db_oct),
        0x0018 => channel.eq.as_ref()?.low_cut_freq_hz as f32,
        0x0019 => channel.eq.as_ref()?.bands[0].freq_hz as f32,
        0x001a => channel.eq.as_ref()?.bands[0].q,
        0x001b => channel.eq.as_ref()?.bands[0].gain_db,
        0x001c => channel.eq.as_ref()?.bands[1].freq_hz as f32,
        0x001d => channel.eq.as_ref()?.bands[1].q,
        0x001e => channel.eq.as_ref()?.bands[1].gain_db,
        0x001f => channel.eq.as_ref()?.bands[2].freq_hz as f32,
        0x0020 => channel.eq.as_ref()?.bands[2].q,
        0x0021 => channel.eq.as_ref()?.bands[2].gain_db,
        0x0022 => band_type_code(0, channel.eq.as_ref()?.bands[0].band_type),
        0x0023 => band_type_code(2, channel.eq.as_ref()?.bands[2].band_type),
        0x0024 => switch(channel.dynamics.as_ref()?.auto_level),
        0x0025 => switch(channel.dynamics.as_ref()?.on),
        0x0026 => channel.dynamics.as_ref()?.auto_max_gain_db,
        0x0027 => channel.dynamics.as_ref()?.auto_headroom_db,
        0x0028 => channel.dynamics.as_ref()?.auto_rise_s,
        0x0029 => channel.dynamics.as_ref()?.gain_db,
        0x002a => channel.dynamics.as_ref()?.attack_ms as f32,
        0x002b => channel.dynamics.as_ref()?.release_ms as f32,
        0x002c => channel.dynamics.as_ref()?.comp_threshold_db,
        0x002d => channel.dynamics.as_ref()?.comp_ratio,
        0x002e => channel.dynamics.as_ref()?.exp_threshold_db,
        0x002f => channel.dynamics.as_ref()?.exp_ratio,
        0x0033 => 0.0,
        _ => return None,
    })
}

/// Read one property of a playback strip in state units.
pub fn read_playback(channel: &PlaybackChannel, property: u16) -> Option<f32> {
    Some(match property {
        0x0002 => switch(channel.mute),
        0x0003 => channel.rev_return_db,
        0x0004 => 1.0,
        0x0005 => channel.gain_value,
        0x0007 => switch(channel.phase),
        0x0008 => switch(channel.ms_proc),
        0x0009 => channel.width,
        0x000a => switch(channel.pfl),
        0x000b => channel.fx_send_db,
        0x000f => switch(channel.record),
        0x0010 => 0.0,
        0x0011 => channel.talkback_select as f32,
        0x0033 => 0.0,
        _ => return None,
    })
}

/// Read one property of an output strip in state units.  `side` is 0 for the
/// left channel and 1 for the right; phase is per side.
pub fn read_output(channel: &OutputChannel, property: u16, side: usize) -> Option<f32> {
    Some(match property {
        0x0002 => switch(channel.mute),
        0x0003 => channel.fx_return_db,
        0x0004 => channel.ref_level as f32,
        0x0005 => channel.gain_value,
        0x0007 => switch(if side == 0 {
            channel.phase_l
        } else {
            channel.phase_r
        }),
        0x0008 => switch(channel.ms_proc),
        0x0009 => channel.width,
        0x000a => switch(channel.pfl),
        0x000b => -300.0,
        0x000f => switch(channel.record),
        0x0010 => 0.0,
        0x0011 => channel.talkback_select as f32,
        0x0015 => switch(channel.eq.as_ref()?.low_cut_enabled),
        0x0016 => switch(channel.eq.as_ref()?.enabled),
        0x0017 => low_cut_slope_code(channel.eq.as_ref()?.low_cut_slope_db_oct),
        0x0018 => channel.eq.as_ref()?.low_cut_freq_hz as f32,
        0x0019 => channel.eq.as_ref()?.bands[0].freq_hz as f32,
        0x001a => channel.eq.as_ref()?.bands[0].q,
        0x001b => channel.eq.as_ref()?.bands[0].gain_db,
        0x001c => channel.eq.as_ref()?.bands[1].freq_hz as f32,
        0x001d => channel.eq.as_ref()?.bands[1].q,
        0x001e => channel.eq.as_ref()?.bands[1].gain_db,
        0x001f => channel.eq.as_ref()?.bands[2].freq_hz as f32,
        0x0020 => channel.eq.as_ref()?.bands[2].q,
        0x0021 => channel.eq.as_ref()?.bands[2].gain_db,
        0x0022 => band_type_code(0, channel.eq.as_ref()?.bands[0].band_type),
        0x0023 => band_type_code(2, channel.eq.as_ref()?.bands[2].band_type),
        0x0024 => switch(channel.dynamics.as_ref()?.auto_level),
        0x0025 => switch(channel.dynamics.as_ref()?.on),
        0x0026 => channel.dynamics.as_ref()?.auto_max_gain_db,
        0x0027 => channel.dynamics.as_ref()?.auto_headroom_db,
        0x0028 => channel.dynamics.as_ref()?.auto_rise_s,
        0x0029 => channel.dynamics.as_ref()?.gain_db,
        0x002a => channel.dynamics.as_ref()?.attack_ms as f32,
        0x002b => channel.dynamics.as_ref()?.release_ms as f32,
        0x002c => channel.dynamics.as_ref()?.comp_threshold_db,
        0x002d => channel.dynamics.as_ref()?.comp_ratio,
        0x002e => channel.dynamics.as_ref()?.exp_threshold_db,
        0x002f => channel.dynamics.as_ref()?.exp_ratio,
        0x0033 => 0.0,
        _ => return None,
    })
}

/// Write one property of an input strip from a state value.  Returns false
/// when the strip has no field for the property.
pub fn write_input(channel: &mut InputChannel, property: u16, value: f32) -> bool {
    match property {
        0x0002 => channel.mute = on(value),
        0x0003 => channel.rev_return_db = value,
        0x0004 => {
            channel.ref_level = value.round().clamp(0.0, 4.0) as u16;
            if channel.level.is_some() {
                channel.level = InputLevel::from_code(channel.ref_level);
            }
        }
        0x0005 => {
            channel.gain_value = value;
            if channel.gain.is_some() {
                channel.gain = Some(value.max(0.0).round() as u32);
            }
        }
        0x0007 => channel.phase = on(value),
        0x0008 => channel.ms_proc = on(value),
        0x0009 => channel.width = value.clamp(-1.0, 1.0),
        0x000a => channel.pfl = on(value),
        0x000b => channel.fx_send_db = value,
        0x000d => channel.phantom = on(value),
        0x000e => channel.instrument = on(value),
        0x000f => channel.record = on(value),
        0x0010 => channel.autoset = on(value),
        0x0011 => channel.talkback_select = value,
        0x0014 => channel.pad = on(value),
        0x0015..=0x0023 => {
            let Some(eq) = channel.eq.as_mut() else {
                return false;
            };
            match property {
                0x0015 => eq.low_cut_enabled = on(value),
                0x0016 => eq.enabled = on(value),
                0x0017 => eq.low_cut_slope_db_oct = low_cut_slope_db(value),
                0x0018 => eq.low_cut_freq_hz = value.round().clamp(20.0, 500.0) as u16,
                0x0019 => eq.bands[0].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x001a => eq.bands[0].q = value,
                0x001b => eq.bands[0].gain_db = value.clamp(-20.0, 20.0),
                0x001c => eq.bands[1].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x001d => eq.bands[1].q = value,
                0x001e => eq.bands[1].gain_db = value.clamp(-20.0, 20.0),
                0x001f => eq.bands[2].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x0020 => eq.bands[2].q = value,
                0x0021 => eq.bands[2].gain_db = value.clamp(-20.0, 20.0),
                0x0022 => eq.bands[0].band_type = band_type_from_code(0, value),
                0x0023 => eq.bands[2].band_type = band_type_from_code(2, value),
                _ => unreachable!(),
            }
        }
        0x0024..=0x002f => {
            let Some(dynamics) = channel.dynamics.as_mut() else {
                return false;
            };
            match property {
                0x0024 => dynamics.auto_level = on(value),
                0x0025 => dynamics.on = on(value),
                0x0026 => dynamics.auto_max_gain_db = value.clamp(0.0, 18.0),
                0x0027 => dynamics.auto_headroom_db = value.clamp(3.0, 12.0),
                0x0028 => dynamics.auto_rise_s = value.clamp(0.1, 9.9),
                0x0029 => dynamics.gain_db = value.clamp(-30.0, 30.0),
                0x002a => dynamics.attack_ms = value.round().clamp(0.0, 200.0) as u16,
                0x002b => dynamics.release_ms = value.round().clamp(100.0, 999.0) as u16,
                0x002c => dynamics.comp_threshold_db = value.clamp(-60.0, 0.0),
                0x002d => dynamics.comp_ratio = value.clamp(1.0, 10.0),
                0x002e => dynamics.exp_threshold_db = value.clamp(-99.0, -20.0),
                0x002f => dynamics.exp_ratio = value.clamp(1.0, 10.0),
                _ => unreachable!(),
            }
        }
        0x0033 => {}
        _ => return false,
    }
    true
}

/// Write one property of a playback strip from a state value.
pub fn write_playback(channel: &mut PlaybackChannel, property: u16, value: f32) -> bool {
    match property {
        0x0002 => channel.mute = on(value),
        0x0003 => channel.rev_return_db = value,
        0x0005 => channel.gain_value = value,
        0x0007 => channel.phase = on(value),
        0x0008 => channel.ms_proc = on(value),
        0x0009 => channel.width = value.clamp(-1.0, 1.0),
        0x000a => channel.pfl = on(value),
        0x000b => channel.fx_send_db = value,
        0x000f => channel.record = on(value),
        0x0011 => channel.talkback_select = value.round().clamp(-1.0, 127.0) as i8,
        0x0033 => {}
        _ => return false,
    }
    true
}

/// Write one property of an output strip from a state value.
pub fn write_output(channel: &mut OutputChannel, property: u16, value: f32, side: usize) -> bool {
    match property {
        0x0002 => channel.mute = on(value),
        0x0003 => channel.fx_return_db = value,
        0x0004 => channel.ref_level = value.round().clamp(0.0, 255.0) as u8,
        0x0005 => channel.gain_value = value,
        0x0007 => {
            if side == 0 {
                channel.phase_l = on(value);
            } else {
                channel.phase_r = on(value);
            }
        }
        0x0008 => channel.ms_proc = on(value),
        0x0009 => channel.width = value.clamp(-1.0, 1.0),
        0x000a => channel.pfl = on(value),
        0x000b => {}
        0x000f => channel.record = on(value),
        0x0011 => channel.talkback_select = value.round().clamp(-1.0, 127.0) as i8,
        0x0015..=0x0023 => {
            let Some(eq) = channel.eq.as_mut() else {
                return false;
            };
            match property {
                0x0015 => eq.low_cut_enabled = on(value),
                0x0016 => eq.enabled = on(value),
                0x0017 => eq.low_cut_slope_db_oct = low_cut_slope_db(value),
                0x0018 => eq.low_cut_freq_hz = value.round().clamp(20.0, 500.0) as u16,
                0x0019 => eq.bands[0].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x001a => eq.bands[0].q = value,
                0x001b => eq.bands[0].gain_db = value.clamp(-20.0, 20.0),
                0x001c => eq.bands[1].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x001d => eq.bands[1].q = value,
                0x001e => eq.bands[1].gain_db = value.clamp(-20.0, 20.0),
                0x001f => eq.bands[2].freq_hz = value.round().clamp(20.0, 20_000.0) as u16,
                0x0020 => eq.bands[2].q = value,
                0x0021 => eq.bands[2].gain_db = value.clamp(-20.0, 20.0),
                0x0022 => eq.bands[0].band_type = band_type_from_code(0, value),
                0x0023 => eq.bands[2].band_type = band_type_from_code(2, value),
                _ => unreachable!(),
            }
        }
        0x0024..=0x002f => {
            let Some(dynamics) = channel.dynamics.as_mut() else {
                return false;
            };
            match property {
                0x0024 => dynamics.auto_level = on(value),
                0x0025 => dynamics.on = on(value),
                0x0026 => dynamics.auto_max_gain_db = value.clamp(0.0, 18.0),
                0x0027 => dynamics.auto_headroom_db = value.clamp(3.0, 12.0),
                0x0028 => dynamics.auto_rise_s = value.clamp(0.1, 9.9),
                0x0029 => dynamics.gain_db = value.clamp(-30.0, 30.0),
                0x002a => dynamics.attack_ms = value.round().clamp(0.0, 200.0) as u16,
                0x002b => dynamics.release_ms = value.round().clamp(100.0, 999.0) as u16,
                0x002c => dynamics.comp_threshold_db = value.clamp(-60.0, 0.0),
                0x002d => dynamics.comp_ratio = value.clamp(1.0, 10.0),
                0x002e => dynamics.exp_threshold_db = value.clamp(-99.0, -20.0),
                0x002f => dynamics.exp_ratio = value.clamp(1.0, 10.0),
                _ => unreachable!(),
            }
        }
        0x0033 => {}
        _ => return false,
    }
    true
}

fn reset_input(channel: &mut InputChannel, start: u16, end: u16) {
    for property in start..=end {
        if let Some(value) = scalar_default(Family::Input, property) {
            let _ = write_input(channel, property, value);
        }
    }
}

fn reset_playback(channel: &mut PlaybackChannel, start: u16, end: u16) {
    for property in start..=end {
        if let Some(value) = scalar_default(Family::Playback, property) {
            let _ = write_playback(channel, property, value);
        }
    }
}

fn reset_output(channel: &mut OutputChannel, start: u16, end: u16) {
    for property in start..=end {
        if let Some(value) = scalar_default(Family::Output, property) {
            // Phase is the one output field stored per side.
            let _ = write_output(channel, property, value, 0);
            if property == 0x0007 {
                let _ = write_output(channel, property, value, 1);
            }
        }
    }
}

/// Reset every strip of one family over the given field range.
pub fn reset_channels<D: RmeDevice>(device: &mut D, family: Family, start: u16, end: u16) {
    match family {
        Family::Input => {
            for channel in device.inputs_mut() {
                reset_input(channel, start, end);
            }
        }
        Family::Playback => {
            for channel in device.playbacks_mut() {
                reset_playback(channel, start, end);
            }
        }
        Family::Output => {
            for channel in device.outputs_mut() {
                reset_output(channel, start, end);
            }
        }
    }
}

/// Reset the strip defaults of all three families.
pub fn reset_channel_defaults<D: RmeDevice>(device: &mut D, start: u16, end: u16) {
    reset_channels(device, Family::Input, start, end);
    reset_channels(device, Family::Playback, start, end);
    reset_channels(device, Family::Output, start, end);
}
