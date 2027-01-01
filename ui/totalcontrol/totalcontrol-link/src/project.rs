//! Served records → typed core model (`Scene`) for client rendering.
//!
//! The base scene is the mock device's captured scene for the served
//! model: channel counts, types and defaults come from there.
//! Served records then overwrite field by field.
//! Property numbers and value scales are TOTALMIX-REMOTE-PROTOCOL-SPEC
//! §4.5, §4.6, §4.7 and §4.13.
//!
//! Slice 1 limits, to revisit with the write path:
//! - A split source pair's per-block pans ride in `balance` only;
//!   mono routing rides in `matrix_overrides` without its pan.
//! - Channel solo derives from any cell solo flag of the source.

use std::collections::BTreeMap;

use totalcontrol_core::channel::{EqBandType, InputEq};
use totalcontrol_core::{Dynamics, Echo, MockDevice, Reverb, RmeDevice, Scene};

use crate::record::{value_f32, Key, Record};

fn amp(db: f32) -> f32 {
    if db <= -65.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

fn on(value: f32) -> bool {
    value != 0.0
}

fn base_scene(model: &str) -> Scene {
    base_scene_and_order(None, model).0
}

/// The mock base scene and its output display order, cached per
/// model. Projection runs on every delta; opening a mock device per
/// call dominated that cost. Served records address outputs by
/// display channel. The scene array is internal-ordered.
fn base_scene_and_order(
    profile: Option<totalcontrol_core::profile::ProfileId>,
    model: &str,
) -> (Scene, crate::addressing::DisplayOrder) {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<BTreeMap<String, (Scene, Vec<usize>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key = profile
        .map(|id| id.label().to_string())
        .unwrap_or_else(|| model.to_ascii_uppercase());
    if let Some((scene, order)) = cache.lock().unwrap().get(&key) {
        return (scene.clone(), crate::addressing::DisplayOrder::from_pairs(order.clone()));
    }
    // Known served models only, resolved exactly through the
    // profile table (generic-audit B4/U5): by profile id when the
    // peer served one, else by exact model name for an older peer.
    // An unknown model projects onto an empty scene instead of
    // silently taking another model's topology.
    let mock = match profile {
        Some(id) => Some(MockDevice::open_for_profile(id)),
        None => MockDevice::open_for_model(model),
    };
    let (scene, order) = match mock {
        Some(Ok(device)) => {
            let order = device.output_display_order();
            let mut scene = device.capture_scene();
            // Main Out is always assigned (the serving law): a record
            // set without the assignment property — the placeholder
            // before the first handshake — still holds the factory
            // pair, so a client never renders a Control Room without
            // Main. Served 0x0011 records overwrite it.
            let factory = device.factory_main_out_channel();
            if factory >= 0.0 {
                let display_pair = factory.round() as usize / 2;
                scene.settings.main_out =
                    Some(order.get(display_pair).copied().unwrap_or(display_pair));
            }
            (scene, order)
        }
        _ => (Scene::new(model), Vec::new()),
    };
    cache
        .lock()
        .unwrap()
        .insert(key, (scene.clone(), order.clone()));
    (scene, crate::addressing::DisplayOrder::from_pairs(order))
}

/// The display order for `model`, for writers converting internal
/// scene indices to display wire channels.
pub fn display_order(model: &str) -> Vec<usize> {
    display_order_for(None, model)
}

/// The display order for one served unit, resolved by profile id
/// when the peer served one.
pub fn display_order_for(
    profile: Option<totalcontrol_core::profile::ProfileId>,
    model: &str,
) -> Vec<usize> {
    base_scene_and_order(profile, model).1.pairs().to_vec()
}

struct Cells {
    /// (source mono 0..36, destination block 0..18) -> (level dB, pan, flags)
    level: BTreeMap<(usize, usize), f32>,
    pan: BTreeMap<(usize, usize), f32>,
    flags: BTreeMap<(usize, usize), f32>,
}

fn decode_key(key: &Key) -> (u16, u16) {
    (
        u16::from_le_bytes([key[0], key[1]]),
        u16::from_le_bytes([key[2], key[3]]),
    )
}

fn channel_of(element: u16) -> usize {
    ((element >> 4) & 0xff) as usize
}

fn block_of(element: u16) -> u16 {
    (element >> 12) & 0x7
}

/// Project a complete record set onto the typed model for `model`,
/// resolving topology by profile id when the peer served one.
pub fn records_to_scene_for(
    profile: Option<totalcontrol_core::profile::ProfileId>,
    model: &str,
    records: &[Record],
) -> Scene {
    let (mut scene, order) = base_scene_and_order(profile, model);
    scene.model = model.to_string();
    // Block-5 property 0x0002 carries the TMFX version word in its
    // low 16 bits. It selects the reverb algorithm generation.
    let version_key = crate::payload::block5_record(0x0002, [0u8; 4]).0;
    for (key, value) in records {
        if *key == version_key {
            scene.settings.dsp_software_version =
                u16::from_le_bytes([value[0], value[1]]);
        }
    }

    let mut faders: BTreeMap<(usize, u8), f32> = BTreeMap::new();
    let mut names: BTreeMap<(u16, usize), [u8; 16]> = BTreeMap::new();
    let mut cells = Cells {
        level: BTreeMap::new(),
        pan: BTreeMap::new(),
        flags: BTreeMap::new(),
    };
    // Main-bus cells (destination byte 0) ride beside the hardware
    // destinations in `scene.main_sends`.
    let mut main_level: BTreeMap<usize, f32> = BTreeMap::new();
    let mut main_pan: BTreeMap<usize, f32> = BTreeMap::new();
    // The CueToChannel slot code resolves against the final assignment
    // values, so it is collected here and applied after the loop.
    let mut cue_code: Option<i32> = None;

    for (key, value) in records {
        let v = value_f32(value);
        // Mixer cells: 00 <dest> <src> <kind>, bit 6 of kind always set.
        if key[0] <= 2
            && matches!(key[3] & 0x7f, 0x40 | 0x41)
            && key[1] == 0
        {
            let src = key[2] as usize + if key[3] & 1 == 1 { 18 } else { 0 };
            match key[0] {
                0 => {
                    main_level.insert(src, v);
                }
                1 => {
                    main_pan.insert(src, v);
                }
                _ => {}
            }
            continue;
        }
        if key[0] <= 2 && key[3] & 0x40 != 0 && key[1] >= 2 {
            let dest_block = (key[1] - 2) as usize;
            let src = key[2] as usize + if key[3] & 1 == 1 { 18 } else { 0 };
            match key[0] {
                0 => {
                    cells.level.insert((src, dest_block), v);
                }
                1 => {
                    cells.pan.insert((src, dest_block), v);
                }
                _ => {
                    cells.flags.insert((src, dest_block), v);
                }
            }
            continue;
        }
        let (property, element) = decode_key(key);
        let block = block_of(element);
        let channel = channel_of(element);
        match block {
            0 | 1 | 2 => {
                // Output records are display-addressed. Convert once here;
                // every later stage works in the internal scene order.
                let channel = if block == 2 {
                    order.internal_channel(channel)
                } else {
                    channel
                };
                if matches!(property, 0x0001 | 0x0101 | 0x0201 | 0x0301) {
                    let chunk = ((property >> 8) & 0x3) as usize;
                    let entry = names.entry((block, channel)).or_insert([0u8; 16]);
                    entry[chunk * 4..chunk * 4 + 4].copy_from_slice(value);
                    continue;
                }
                apply_channel_property(&mut scene, block, channel, property, v);
            }
            3 => apply_block3(&mut scene, &order, property, v, &mut cue_code),
            4 => {
                // Output fader: block 4, bit 9 set, channel in the low byte.
                // Collected and applied after the link leaves are known: a
                // linked pair is served on its even channel and stands for
                // both sides.
                if element & 0x0200 != 0 {
                    let ch = order.internal_channel((element & 0xff) as usize);
                    faders.insert((ch, property as u8), v);
                }
            }
            _ => {}
        }
    }

    for ((block, channel), bytes) in &names {
        let text = bytes
            .iter()
            .take_while(|b| **b != 0)
            .map(|b| *b as char)
            .collect::<String>();
        if text.is_empty() {
            continue;
        }
        match block {
            0 => {
                if let Some(c) = scene.inputs.get_mut(*channel) {
                    c.name = text;
                }
            }
            1 => {
                if let Some(c) = scene.playbacks.get_mut(*channel) {
                    c.name = text;
                }
            }
            _ => {
                if let Some(c) = scene.outputs.get_mut(*channel) {
                    c.name = text;
                }
            }
        }
    }

    for ((ch, field), v) in faders {
        let pair = ch / 2;
        let linked = scene.settings.output_link.get(pair).copied().unwrap_or(false);
        // A linked pair is served on its even channel only. An odd
        // fader record in the cumulative map (for example a locally
        // provisional-written record the server never echoes) must
        // not overwrite the side the even record mirrors.
        if linked && ch % 2 == 1 {
            continue;
        }
        let targets: Vec<usize> = if linked && ch % 2 == 0 {
            vec![ch, ch + 1]
        } else {
            vec![ch]
        };
        for target in targets {
            if let Some(out) = scene.outputs.get_mut(target) {
                match field {
                    0 => out.volume = amp(v),
                    1 => out.balance = (v * 100.0).round() as i8,
                    _ => {}
                }
            }
        }
    }
    scene.main_sends = main_level
        .iter()
        .map(|(&source, &db)| totalcontrol_core::scene::MainSend {
            source,
            gain: amp(db),
            pan: (main_pan.get(&source).copied().unwrap_or(0.0) * 100.0).round() as i8,
        })
        .collect();
    apply_cells(&mut scene, &order, &cells, profile);
    if let Some(code) = cue_code.filter(|c| *c >= 0) {
        let s = &mut scene.settings;
        s.cue_target = Some(code as usize);
        s.cue_target_pair = match code {
            0 => s.main_out,
            1 => s.phones_out,
            2 => s.phones_2_out,
            3 => s.phones_3_out,
            4 => s.phones_4_out,
            _ => None,
        };
    }
    // Linked-pair right gain rides on the even channel's gain_right.
    for pair in 0..scene.inputs.len() / 2 {
        let (left, right) = (pair * 2, pair * 2 + 1);
        if let Some(gain) = scene.inputs[right].gain {
            scene.inputs[left].gain_right = Some(gain);
        }
    }
    scene
}

/// Project a complete record set onto the typed model for `model`,
/// resolved by exact model name through the profile table.
pub fn records_to_scene(model: &str, records: &[Record]) -> Scene {
    records_to_scene_for(None, model, records)
}

fn ensure_link_vec(v: &mut Vec<bool>, pair: usize) {
    if v.len() <= pair {
        v.resize(pair + 1, false);
    }
}

fn apply_channel_property(scene: &mut Scene, block: u16, ch: usize, property: u16, v: f32) {
    let pair = ch / 2;
    match block {
        0 => {
            let Some(c) = scene.inputs.get_mut(ch) else { return };
            match property {
                0x0000 => ensure_link_vec(&mut scene.settings.input_pair_link, pair),
                0x0002 => c.mute = on(v),
                0x0003 => c.rev_return_db = v,
                0x0004 => {
                    c.ref_level = v.round().max(0.0) as u16;
                    if c.level.is_some() {
                        c.level = totalcontrol_core::InputLevel::from_code(c.ref_level);
                    }
                }
                0x0005 => {
                    c.gain_value = v;
                    if c.gain.is_some() {
                        c.gain = Some(v.max(0.0).round() as u32);
                    }
                }
                0x0007 => {
                    if ch % 2 == 1 {
                        c.phase_r = on(v);
                    } else {
                        c.phase = on(v);
                    }
                }
                0x0008 => c.ms_proc = on(v),
                0x0009 => c.width = v,
                0x000a => c.pfl = on(v),
                0x000b => c.fx_send_db = v.max(-65.0),
                0x000d => c.phantom = on(v),
                0x000e => c.instrument = on(v),
                0x000f => c.record = on(v),
                0x0010 => c.autoset = on(v),
                0x0011 => c.talkback_select = v,
                0x0014 => c.pad = on(v),
                // 0x0031 is the remote-controls mask, never served;
                // trim travels on the TC publication, not records.
                0x0024 | 0x0025 | 0x0026 | 0x0027 | 0x0028 | 0x0029 | 0x002a | 0x002b
                | 0x002c | 0x002d | 0x002e | 0x002f => {
                    apply_dynamics(&mut c.dynamics, property, v);
                }
                _ => {
                    if is_eq_property(property) {
                        apply_eq(&mut c.eq, property, v);
                    }
                }
            }
        }
        1 => {
            let Some(c) = scene.playbacks.get_mut(ch) else { return };
            match property {
                0x0000 => c.split = !on(v),
                0x0002 => c.mute = on(v),
                0x0003 => c.rev_return_db = v,
                0x0005 => c.gain_value = v,
                0x0007 => c.phase = on(v),
                0x0008 => c.ms_proc = on(v),
                0x0009 => c.width = v,
                0x000a => c.pfl = on(v),
                0x000b => c.fx_send_db = v.max(-65.0),
                0x000f => c.record = on(v),
                0x0011 => c.talkback_select = v.round() as i8,
                _ => {}
            }
        }
        _ => {
            let Some(c) = scene.outputs.get_mut(ch) else { return };
            match property {
                0x0000 => ensure_link_vec(&mut scene.settings.output_link, pair),
                0x0002 => c.mute = on(v),
                0x0003 => c.fx_return_db = v,
                0x0004 => {
                    c.strip_level = v;
                    c.ref_level = v.round().clamp(0.0, 4.0) as u8;
                }
                0x0005 => c.gain_value = v,
                0x0007 => {
                    if ch % 2 == 1 {
                        c.phase_r = on(v);
                    } else {
                        c.phase_l = on(v);
                    }
                }
                0x0008 => c.ms_proc = on(v),
                0x0009 => c.width = v,
                0x000a => {
                    c.pfl = on(v);
                }
                0x000c => c.loopback = on(v),
                0x000f => c.record = on(v),
                0x0011 => {
                    c.talkback_select = v.round() as i8;
                    c.talkback = v >= 0.0;
                }
                0x0012 => c.no_trim = on(v),
                0x0024 | 0x0025 | 0x0026 | 0x0027 | 0x0028 | 0x0029 | 0x002a | 0x002b
                | 0x002c | 0x002d | 0x002e | 0x002f => {
                    apply_dynamics(&mut c.dynamics, property, v);
                }
                0x0035..=0x0054 => {
                    apply_room_eq(c, property, v);
                }
                _ => {
                    if is_eq_property(property) {
                        apply_eq(&mut c.eq, property, v);
                    }
                }
            }
        }
    }
    // Link leaves: the pair vec entries record the written value.
    // The served link record belongs to the displayed channels:
    // both sides of a split pair, the even base only of a joined
    // pair. An odd channel record is therefore ignored here.
    // A cumulative client map can hold the odd side's pre-join
    // record; it must not unlink a joined pair.
    if property == 0x0000 && ch % 2 == 0 {
        let linked = on(v);
        match block {
            0 => {
                ensure_link_vec(&mut scene.settings.input_pair_link, pair);
                scene.settings.input_pair_link[pair] = linked;
            }
            2 => {
                ensure_link_vec(&mut scene.settings.output_link, pair);
                scene.settings.output_link[pair] = linked;
            }
            _ => {}
        }
    }
}

fn is_eq_property(property: u16) -> bool {
    matches!(
        property,
        0x0015 | 0x0016 | 0x0017 | 0x0018 | 0x0019 | 0x001a | 0x001b | 0x001c | 0x001d
            | 0x001e | 0x001f | 0x0020 | 0x0021 | 0x0022 | 0x0023
    )
}

fn apply_eq(eq: &mut Option<InputEq>, property: u16, v: f32) {
    let Some(eq) = eq.as_mut() else { return };
    match property {
        0x0015 => eq.low_cut_enabled = on(v),
        0x0016 => eq.enabled = on(v),
        0x0017 => eq.low_cut_slope_db_oct = (v.round().max(0.0) as u8 + 1) * 6,
        0x0018 => eq.low_cut_freq_hz = v.round().max(0.0) as u16,
        0x0019 => eq.bands[0].freq_hz = v.round().max(0.0) as u16,
        0x001a => eq.bands[0].q = v,
        0x001b => eq.bands[0].gain_db = v,
        0x001c => eq.bands[1].freq_hz = v.round().max(0.0) as u16,
        0x001d => eq.bands[1].q = v,
        0x001e => eq.bands[1].gain_db = v,
        0x001f => eq.bands[2].freq_hz = v.round().max(0.0) as u16,
        0x0020 => eq.bands[2].q = v,
        0x0021 => eq.bands[2].gain_db = v,
        0x0021 => eq.bands[2].gain_db = v,
        0x0022 => {
            eq.bands[0].band_type = if v >= 0.5 { EqBandType::LowShelf } else { EqBandType::Bell }
        }
        0x0023 => {
            eq.bands[2].band_type = match v.round() as i32 {
                1 => EqBandType::HighShelf,
                2 => EqBandType::LowPass,
                _ => EqBandType::Bell,
            }
        }
        _ => {}
    }
}

/// Output-block RoomEQ properties reuse the output-DSP field
/// numbers (`0x35` enable, `0x36` delay, bands `0x37..=0x51` as
/// freq/Q/gain triples, types `0x52`/`0x53`/`0x54` on bands 1, 8
/// and 9), in model units.  The delay lands on the output itself;
/// every other property creates the RoomEQ block when absent.
fn apply_room_eq(c: &mut totalcontrol_core::OutputChannel, property: u16, v: f32) {
    if property == 0x0036 {
        c.delay_ms = v.max(0.0);
        return;
    }
    let room = c.roomeq.get_or_insert_with(totalcontrol_core::channel::RoomEq::default);
    match property {
        0x0035 => room.enabled = on(v),
        0x0052 => room.bands[0].type_code = Some(v.round() as i32),
        0x0053 => room.bands[7].type_code = Some(v.round() as i32),
        0x0054 => room.bands[8].type_code = Some(v.round() as i32),
        _ => {
            let offset = property - 0x0037;
            let band = &mut room.bands[(offset / 3) as usize];
            match offset % 3 {
                0 => band.freq_hz = v.round().max(0.0) as u16,
                1 => band.q = v,
                _ => band.gain_db = v,
            }
        }
    }
}

fn apply_dynamics(dyn_: &mut Option<Dynamics>, property: u16, v: f32) {
    let Some(d) = dyn_.as_mut() else { return };
    match property {
        0x0024 => d.auto_level = on(v),
        0x0025 => d.on = on(v),
        0x0026 => d.auto_max_gain_db = v,
        0x0027 => d.auto_headroom_db = v,
        0x0028 => d.auto_rise_s = v,
        0x0029 => d.gain_db = v,
        0x002a => d.attack_ms = v.round().max(0.0) as u16,
        0x002b => d.release_ms = v.round().max(0.0) as u16,
        0x002c => d.comp_threshold_db = v,
        0x002d => d.comp_ratio = v,
        0x002e => d.exp_threshold_db = v,
        0x002f => d.exp_ratio = v,
        _ => {}
    }
}

fn apply_cells(
    scene: &mut Scene,
    order: &crate::addressing::DisplayOrder,
    cells: &Cells,
    profile: Option<totalcontrol_core::profile::ProfileId>,
) {
    scene.matrix_overrides.clear();
    let dest_pairs = scene.outputs.len().div_ceil(2).max(1);
    let level = |src: usize, block: usize| cells.level.get(&(src, block)).copied();
    let pan = |src: usize, block: usize| cells.pan.get(&(src, block)).copied().unwrap_or(0.0);

    // (source base mono index, playback?) per source pair.
    let mut sources: Vec<(usize, bool)> = Vec::new();
    for pair in 0..scene.inputs.len() / 2 {
        sources.push((pair * 2, false));
    }
    for pair in 0..scene.playbacks.len() / 2 {
        sources.push((pair * 2 + 18, true));
    }

    for dest_pair in 0..dest_pairs {
        let (b0, b1) = (dest_pair * 2, dest_pair * 2 + 1);
        // The model keeps the destination pair in internal order; a split
        // destination is read through the per-side matrix cells.
        let internal_dest = order.internal_pair(dest_pair);
        let dest_split = !scene
            .settings
            .output_link
            .get(internal_dest)
            .copied()
            .unwrap_or(false);
        for &(base, is_playback) in &sources {
            let src_pair = if is_playback { (base - 18) / 2 } else { base / 2 };
            let linked = if is_playback {
                scene.playbacks.get(base - 18).is_some_and(|c| !c.split)
            } else {
                scene.settings.input_pair_link.get(src_pair).copied().unwrap_or(false)
            };
            // A linked source into a split destination keeps both mono
            // cells: each side carries its own level and pan record.
            let pair_linked = linked && !dest_split;
            let mono_sources: &[usize] = if pair_linked {
                &[base]
            } else {
                &[base, base + 1]
            };
            let mut pair_volume: Option<f32> = None;
            let mut pair_pan: Option<f32> = None;
            // A split source keeps one send per channel.  The per-pair
            // slot the strip reads for a linked destination is filled
            // from the channel's own cell.
            let mut mono_level: [Option<f32>; 2] = [None, None];
            let mut mono_pan: [Option<f32>; 2] = [None, None];
            for &src in mono_sources {
                for block in [b0, b1] {
                    let Some(db) = level(src, block) else { continue };
                    let gain = amp(db);
                    let p = pan(src, block);
                    if pair_linked {
                        if db <= -65.0 {
                            continue;
                        }
                        match pair_volume {
                            None => {
                                pair_volume = Some(gain);
                                pair_pan = Some(p);
                            }
                            Some(prev) if (prev - gain).abs() < 1e-4 => {}
                            Some(_) => {
                                scene.matrix_overrides.push(
                                    totalcontrol_core::scene::MatrixOverride { source: src, block, gain },
                                );
                            }
                        }
                    } else {
                        // Every present mono cell records an override,
                        // silent ones at gain 0: an explicit silent
                        // cell suppresses pair-volume derivation in
                        // readers, exactly as a gain-0 override does
                        // on the core devices. The pair slot below
                        // still never takes a silent block's level.
                        scene.matrix_overrides.push(
                            totalcontrol_core::scene::MatrixOverride { source: src, block, gain },
                        );
                        if db <= -65.0 {
                            continue;
                        }
                        let slot = src - base;
                        if slot < 2 {
                            // At a linked destination the two rows are
                            // one pair send (folded even row, parity
                            // row): the slot level is the pair level,
                            // the maximum of the rows. At a split
                            // destination the first row in wire order
                            // is this source's own side.
                            let take = match mono_level[slot] {
                                None => true,
                                Some(prev) => !dest_split && gain > prev,
                            };
                            if take {
                                mono_level[slot] = Some(gain);
                                mono_pan[slot] = Some(p);
                            }
                        }
                    }
                }
            }
            // A pan-only write (silent cell) still carries balance: the
            // level loop above skipped silent blocks, so recover the
            // pan from any block when no level-bearing block had one.
            if pair_linked && pair_pan.is_none() {
                'outer: for &src in mono_sources {
                    for block in [b0, b1] {
                        if let Some(p) = cells.pan.get(&(src, block)) {
                            pair_pan = Some(*p);
                            break 'outer;
                        }
                    }
                }
            }
            if !pair_linked {
                for slot in 0..2 {
                    if mono_pan[slot].is_none() {
                        mono_pan[slot] = [b0, b1]
                            .iter()
                            .find_map(|&b| cells.pan.get(&(base + slot, b)).copied());
                    }
                }
            }
            let volume = pair_volume.unwrap_or(0.0);
            let pan100 = (pair_pan.unwrap_or(0.0) * 100.0).round() as i8;
            let chan_index = if is_playback { base - 18 } else { base };
            // Per-channel slot for a linked destination.  A split source
            // writes its own cell level per channel; a linked source
            // writes the pair level on the base channel, as served, and
            // the base record stands for both channels (protocol
            // section 4.6), so the partner slot mirrors it.  Without
            // the mirror the partner keeps its base-scene default and
            // a linked strip reading max(L, R) shows that default. The
            // pair level splits into per-member volumes by the balance
            // law: readers derive pan from the L/R volume ratio, so
            // mirrored equal volumes would always read centre.
            let slots: Vec<(usize, f32, i8)> = if pair_linked {
                let (gl, gr) =
                    totalcontrol_core::device::output_balance_to_volumes(volume, pan100);
                let mut v = vec![(chan_index, gl, pan100)];
                if chan_index + 1 < if is_playback { scene.playbacks.len() } else { scene.inputs.len() } {
                    v.push((chan_index + 1, gr, pan100));
                }
                v
            } else {
                (0..2)
                    .map(|slot| {
                        (
                            chan_index + slot,
                            mono_level[slot].unwrap_or(0.0),
                            (mono_pan[slot].unwrap_or(0.0) * 100.0).round() as i8,
                        )
                    })
                    .collect()
            };
            // The wire addresses destinations by display pair; the model
            // stores them per internal pair.
            let dest_pair = internal_dest;
            // The stored per-block balance index: the DSP block on UCX,
            // the sequential block elsewhere. Readers fall back to it
            // at level zero, where no volume ratio exists.
            // Exact profile identity (generic-audit U5): a substring
            // test also matched "Fireface UCX II", which is not the
            // UCX (IF0/IF5) profile this DSP-block law belongs to.
            // The served profile id decides when the peer sent one;
            // an older peer resolves by exact model name.
            let is_ucx = matches!(
                profile,
                Some(
                    totalcontrol_core::profile::ProfileId::UcxIf0
                        | totalcontrol_core::profile::ProfileId::UcxIf5
                )
            );
            let is_ucx_profile = is_ucx
                || (profile.is_none()
                    && totalcontrol_core::profiles::by_model_name(&scene.model).is_some_and(
                        |p| {
                            matches!(
                                p.id,
                                totalcontrol_core::profile::ProfileId::UcxIf0
                                    | totalcontrol_core::profile::ProfileId::UcxIf5
                            )
                        },
                    ));
            let balance_block = if is_ucx_profile {
                totalcontrol_core::fireface::protocol::ucx::output_pair_dsp(internal_dest)
                    .unwrap_or(internal_dest * 2)
            } else {
                internal_dest * 2
            };
            for (index, level, pan) in slots {
                if is_playback {
                    if let Some(c) = scene.playbacks.get_mut(index) {
                        if c.volumes.len() > dest_pair {
                            c.volumes[dest_pair] = level;
                        }
                        if c.pans.len() > dest_pair {
                            c.pans[dest_pair] = pan;
                        }
                        if c.balance.len() <= balance_block {
                            c.balance.resize(balance_block + 1, 0);
                        }
                        c.balance[balance_block] = pan;
                    }
                } else if let Some(c) = scene.inputs.get_mut(index) {
                    if c.volumes.len() > dest_pair {
                        c.volumes[dest_pair] = level;
                    }
                    if c.pans.len() > dest_pair {
                        c.pans[dest_pair] = pan;
                    }
                    if c.balance.len() <= balance_block {
                        c.balance.resize(balance_block + 1, 0);
                    }
                    c.balance[balance_block] = pan;
                }
            }
            // At a split destination each side's pan leaf is that
            // block's stored balance, served under the base source.
            // Readers index the balance by the display block, so store
            // both sides at their own block indices; the pair-index
            // slot above cannot carry the right side's value.  A mono
            // source carries its own pan leaf per block, stored the
            // same way on its own channel.
            if dest_split && linked {
                for block in [b0, b1] {
                    if let Some(p) = cells.pan.get(&(base, block)) {
                        let balance100 = (p * 100.0).round() as i8;
                        let mut set_balance = |balance: &mut Vec<i8>| {
                            if balance.len() <= block {
                                balance.resize(block + 1, 0);
                            }
                            balance[block] = balance100;
                        };
                        for index in [base, base + 1] {
                            if is_playback {
                                if let Some(c) = scene.playbacks.get_mut(index - 18) {
                                    set_balance(&mut c.balance);
                                }
                            } else if let Some(c) = scene.inputs.get_mut(index) {
                                set_balance(&mut c.balance);
                            }
                        }
                    }
                }
            }
            if dest_split && !linked {
                for src in [base, base + 1] {
                    for block in [b0, b1] {
                        if let Some(p) = cells.pan.get(&(src, block)) {
                            let balance100 = (p * 100.0).round() as i8;
                            let balance = if is_playback {
                                scene
                                    .playbacks
                                    .get_mut(src - 18)
                                    .map(|c| &mut c.balance)
                            } else {
                                scene.inputs.get_mut(src).map(|c| &mut c.balance)
                            };
                            if let Some(balance) = balance {
                                if balance.len() <= block {
                                    balance.resize(block + 1, 0);
                                }
                                balance[block] = balance100;
                            }
                        }
                    }
                }
            }
            // Channel solo from cell solo flags (bit 6).  A linked pair
            // is one strip: a flag on either member solos both.  A split
            // pair keeps per-channel solo: each member follows only its
            // own flags (soloing the odd mono channel must not land on
            // the pair base).
            for slot in 0..2 {
                let src = base + slot;
                let src_solo = [b0, b1].iter().any(|&block| {
                    cells.flags.get(&(src, block)).is_some_and(|f| *f as i32 & 64 != 0)
                });
                if !src_solo {
                    continue;
                }
                let targets: &[usize] = if linked {
                    &[chan_index, chan_index + 1]
                } else {
                    &[chan_index + slot]
                };
                for &target in targets {
                    if is_playback {
                        if let Some(c) = scene.playbacks.get_mut(target) {
                            c.solo = true;
                        }
                    } else if let Some(c) = scene.inputs.get_mut(target) {
                        c.solo = true;
                    }
                }
            }
        }
    }
}

fn apply_block3(
    scene: &mut Scene,
    order: &crate::addressing::DisplayOrder,
    property: u16,
    v: f32,
    cue_code: &mut Option<i32>,
) {
    let s = &mut scene.settings;
    let chan = |v: f32| -> Option<usize> {
        if v < 0.0 {
            None
        } else {
            Some(v.round() as usize)
        }
    };
    match property {
        0x0010 => s.speaker_b_linked = on(v),
        // Assignment values are base display channels on the wire.
        // Typed settings carry internal pairs. Main Out always holds
        // a pair: a negative value is ignored, keeping the current
        // (or factory) assignment, as on the serving side.
        0x0011 => {
            if let Some(ch) = chan(v) {
                s.main_out = Some(order.internal_channel(ch) / 2);
            }
        }
        0x0012 => s.main_b_out = chan(v).map(|ch| order.internal_channel(ch) / 2),
        0x0013 => s.phones_out = chan(v).map(|ch| order.internal_channel(ch) / 2),
        0x0014 => s.phones_2_out = chan(v).map(|ch| order.internal_channel(ch) / 2),
        0x0015 => s.phones_3_out = chan(v).map(|ch| order.internal_channel(ch) / 2),
        0x0016 => s.phones_4_out = chan(v).map(|ch| order.internal_channel(ch) / 2),
        0x0017 => s.speaker_b = on(v),
        0x0018 => {
            // The cue value is a display channel on the wire.
            let cued = chan(v).map(|ch| order.internal_channel(ch));
            for (idx, out) in scene.outputs.iter_mut().enumerate() {
                out.cue = cued == Some(idx);
            }
        }
        0x0019 => {
            // Slot code (0 = Main, 1..4 = Phones slots), resolved to a
            // pair by the caller once assignments are final.
            *cue_code = Some(v.round() as i32);
        }
        0x001a => s.dim = on(v),
        0x001b => s.dim_amount_db = v,
        0x001f => s.recall_db = v,
        0x0020 => s.mute_fx = on(v),
        0x0022 => s.mono = on(v),
        0x0024 => s.external_input = on(v),
        0x0025 => s.external_input_channel = chan(v),
        0x0026 => s.external_input_gain_db = v,
        0x0028 => s.talk_channel = chan(v),
        0x0029 => s.listen_channel = chan(v),
        0x002a => s.talkback_dim_db = v,
        0x002b => s.listenback_dim_db = v,
        0x0023 => s.pfl_mode = on(v),
        0x0041 => s.pfl_exclusive = on(v),
        0x0027 => s.talkback_active = on(v),
        0x002c..=0x0039 => {
            let rev = s.reverb.get_or_insert_with(Reverb::default);
            match property {
                0x002c => rev.on = on(v),
                0x002d => rev.kind = v.round().max(0.0) as u8,
                0x002e => rev.pre_delay_ms = v.round().max(0.0) as u16,
                0x002f => rev.low_cut_hz = v.round().max(0.0) as u16,
                0x0030 => rev.high_cut_hz = v.round().max(0.0) as u16,
                0x0031 => rev.attack_ms = v.round().max(0.0) as u16,
                0x0032 => rev.hold_ms = v.round().max(0.0) as u16,
                0x0033 => rev.release_ms = v.round().max(0.0) as u16,
                0x0034 => rev.room_scale = v,
                0x0035 => rev.reverb_time_ds = (v * 10.0).round().max(0.0) as u16,
                0x0036 => rev.high_damp_hz = v.round().max(0.0) as u16,
                0x0037 => rev.smoothness = v.round().clamp(0.0, 100.0) as u8,
                0x0038 => rev.volume_db = v,
                0x0039 => rev.width = v.clamp(0.0, 1.0) * 100.0,
                _ => {}
            }
        }
        0x003a..=0x0040 => {
            let echo = s.echo.get_or_insert_with(Echo::default);
            match property {
                0x003a => echo.on = on(v),
                0x003b => echo.kind = v.round().max(0.0) as u8,
                0x003c => echo.delay_ms = (v * 1000.0).round().clamp(100.0, 2000.0) as u16,
                0x003d => echo.feedback = v.round().clamp(0.0, 100.0) as u8,
                0x003e => echo.high_cut = v.round().clamp(0.0, 5.0) as u8,
                0x003f => echo.volume_db = v,
                0x0040 => echo.width = v.clamp(0.0, 1.0) * 100.0,
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{f32_value, Key};

    fn key(property: u16, block: u16, channel: usize) -> Key {
        let element = (block << 12) | ((channel as u16) << 4);
        let mut k = [0u8; 4];
        k[0..2].copy_from_slice(&property.to_le_bytes());
        k[2..4].copy_from_slice(&element.to_le_bytes());
        k
    }

    fn cell_key(dest: u8, src: u8, field: u8, playback: bool) -> Key {
        [field, dest, src, 0x40 | if playback { 1 } else { 0 } | 0x80]
    }

    #[test]
    fn straight_playback_projects_to_pair_volumes() {
        let mut records = vec![
            // Playback pair 0 linked, at 0 dB pan 0 into pair 0 blocks (dest 2, 3).
            (key(0x0000, 1, 0), f32_value(1.0)),
            (cell_key(2, 0, 0, true), f32_value(0.0)),
            (cell_key(3, 0, 0, true), f32_value(0.0)),
            (cell_key(2, 0, 1, true), f32_value(0.0)),
            (cell_key(3, 0, 1, true), f32_value(0.0)),
            // Input 0 mute, name "VOX".
            (key(0x0002, 0, 0), f32_value(1.0)),
            (key(0x0001, 0, 0), *b"VOX\0"),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let pb = &scene.playbacks[0];
        // Display pair 0 is internal pair 1 on the UCX.
        assert!((pb.volumes[1] - 1.0).abs() < 1e-6, "pair volume {:?}", pb.volumes);
        assert!(scene.inputs[0].mute);
        assert_eq!(scene.inputs[0].name, "VOX");
        records.clear();
    }

    #[test]
    fn linked_playback_pan_splits_the_pair_volumes() {
        // Linked playback pair 0 at 0 dB into display pair 0 (dest
        // bytes 2/3, internal pair 1), pan -50: the pair level splits
        // by the balance law, it does not mirror.
        let records = vec![
            (key(0x0000, 1, 0), f32_value(1.0)),
            (key(0x0000, 2, 0), f32_value(1.0)),
            (cell_key(2, 0, 0, true), f32_value(0.0)),
            (cell_key(3, 0, 0, true), f32_value(0.0)),
            (cell_key(2, 0, 1, true), f32_value(-0.5)),
            (cell_key(3, 0, 1, true), f32_value(-0.5)),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert!((scene.playbacks[0].volumes[1] - 1.0).abs() < 1e-6, "{:?}", scene.playbacks[0].volumes);
        assert!((scene.playbacks[1].volumes[1] - 0.5).abs() < 1e-6, "{:?}", scene.playbacks[1].volumes);
        assert_eq!(scene.playbacks[0].pans[1], -50);
        assert_eq!(scene.playbacks[1].pans[1], -50);
        // Internal pair 1's UCX DSP block is 0.
        assert_eq!(scene.playbacks[0].balance[0], -50);
        assert_eq!(scene.playbacks[1].balance[0], -50);
    }

    #[test]
    fn silent_cell_pan_still_projects_balance() {
        let records = vec![
            (key(0x0000, 1, 0), f32_value(1.0)),
            (key(0x0000, 2, 0), f32_value(1.0)),
            (cell_key(2, 0, 0, true), f32_value(-300.0)),
            (cell_key(2, 0, 1, true), f32_value(-0.5)),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.playbacks[0].volumes[1], 0.0);
        assert_eq!(scene.playbacks[0].balance[0], -50);
        assert_eq!(scene.playbacks[1].balance[0], -50);
    }

    #[test]
    fn display_output_records_land_on_internal_channels() {
        // UCX display pair 0 (AN1/2) is internal pair 1: display order
        // [1, 2, 3, 0, ..]. Served records are display-addressed.
        let records = vec![
            (key(0x0002, 2, 0), f32_value(1.0)),
            (key(0x0000, 2, 0), f32_value(1.0)),
            crate::payload::fader_record(0, 0, 0.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert!(scene.outputs[2].mute, "internal AN1 must carry the display pair 0 mute");
        assert!((scene.outputs[2].volume - 1.0).abs() < 1e-6, "internal AN1 volume {:?}", scene.outputs[2].volume);
        assert_eq!(scene.settings.output_link.get(1), Some(&true), "internal pair 1 link");
        assert!(!scene.outputs[0].mute, "internal Phones pair must stay untouched");
    }

    #[test]
    fn dsp_version_word_record_stamps_settings() {
        let (key, _) = crate::payload::block5_record(0x0002, [0u8; 4]);
        let records = vec![(key, f32_value(f32::from_bits(26)))];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.settings.dsp_software_version, 26);
    }

    #[test]
    fn stale_odd_link_record_does_not_unlink_a_joined_pair() {
        // The served blob carries a link record on the even channel
        // only for a joined pair. A cumulative client map can still
        // hold the odd channel's pre-join link record (0.0). It must
        // not win over the even channel's join record (1.0).
        // Display pair 3 (Phones) is internal pair 0.
        let records = vec![
            (key(0x0000, 2, 6), f32_value(1.0)),
            (key(0x0000, 2, 7), f32_value(0.0)),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.settings.output_link.get(0), Some(&true));
    }

    #[test]
    fn a_split_source_fills_the_slot_the_strip_reads() {
        // AN1/2 split, AN1 send into PH 7/8 (display pair 3) at -20 dB.
        // The strip reads volumes[3] for a linked destination, so the
        // per-channel send must land there, not only in matrix_overrides.
        let cell = crate::payload::cell_level_record(6, 0, false, -20.0);
        let split = (key(0x0000, 0, 0), f32_value(0.0));
        // Display pair 3 is internal pair 0 on the UCX.
        let scene = records_to_scene("Fireface UCX", &[cell, split]);
        assert!(
            (scene.inputs[0].volumes[0] - 0.1).abs() < 1e-3,
            "AN1 -> PH must reach the internal slot, got {:?}",
            scene.inputs[0].volumes
        );
        // The partner channel keeps its own send; it is not mirrored.
        assert_eq!(scene.inputs[1].volumes[0], 0.0);
        // A linked pair keeps the pair-level slot exactly as before.
        let linkedscene = records_to_scene(
            "Fireface UCX",
            &[cell, (key(0x0000, 0, 0), f32_value(1.0))],
        );
        assert!((linkedscene.inputs[0].volumes[0] - 0.1).abs() < 1e-3);
    }

    #[test]
    fn a_silent_split_destination_cell_keeps_an_explicit_override() {
        // AN6 (input 5, split from AN5) into PH 7/8 (display pair 3,
        // split): dest block 6 audible at -16.3 dB, dest block 7
        // silent. The silent cell must record a gain-0 override so
        // readers cannot derive it from the pair slot, which the
        // audible block fills.
        let records = vec![
            (key(0x0000, 0, 4), f32_value(0.0)),
            (key(0x0000, 2, 6), f32_value(0.0)),
            crate::payload::cell_level_record(6, 5, false, -16.2948),
            crate::payload::cell_level_record(7, 5, false, -300.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let cell = |block: usize| {
            scene
                .matrix_overrides
                .iter()
                .find(|c| c.source == 5 && c.block == block)
                .map(|c| c.gain)
        };
        let audible = cell(6).expect("audible dest-8 cell override");
        assert!((audible - 10f32.powf(-16.2948 / 20.0)).abs() < 1e-3, "{audible}");
        assert_eq!(cell(7), Some(0.0), "silent dest-9 cell must be an explicit gain-0 override");
    }

    // Client-model audit (2026-12-22): source link state times
    // destination link state times audible/silent, at the projection
    // layer. Display pair 0 is internal pair 1 on the UCX; its blocks
    // are destination blocks 0 and 1.

    #[test]
    fn audit_linked_source_linked_dest_silent_reads_zero_slot() {
        let records = vec![
            (key(0x0000, 0, 0), f32_value(1.0)),
            (key(0x0000, 2, 0), f32_value(1.0)),
            crate::payload::cell_level_record(0, 0, false, -300.0),
            crate::payload::cell_level_record(1, 0, false, -300.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.inputs[0].volumes[1], 0.0);
        assert_eq!(scene.inputs[1].volumes[1], 0.0);
    }

    #[test]
    fn audit_linked_source_split_dest_keeps_every_member_cell() {
        let amp6 = 10f32.powf(-6.0 / 20.0);
        let mut records = vec![
            (key(0x0000, 0, 0), f32_value(1.0)),
            (key(0x0000, 2, 0), f32_value(0.0)),
        ];
        for src in [0u8, 1u8] {
            records.push(crate::payload::cell_level_record(0, src, false, -6.0));
            records.push(crate::payload::cell_level_record(1, src, false, -300.0));
        }
        records.push(crate::payload::cell_record(0, 0, false, 1, -1.0));
        records.push(crate::payload::cell_record(1, 0, false, 1, 1.0));
        let scene = records_to_scene("Fireface UCX", &records);
        let gain = |src: usize, block: usize| {
            scene
                .matrix_overrides
                .iter()
                .find(|c| c.source == src && c.block == block)
                .map(|c| c.gain)
        };
        assert_eq!(gain(0, 0), Some(amp6));
        assert_eq!(gain(1, 0), Some(amp6));
        assert_eq!(gain(0, 1), Some(0.0), "silent member cell keeps its override");
        assert_eq!(gain(1, 1), Some(0.0));
        // Per-block pans ride in balance at the display block index.
        assert_eq!(scene.inputs[0].balance[0], -100);
        assert_eq!(scene.inputs[0].balance[1], 100);
    }

    #[test]
    fn audit_mono_source_linked_dest_slot_ignores_the_silent_folded_row() {
        let records = vec![
            (key(0x0000, 0, 2), f32_value(0.0)),
            (key(0x0000, 2, 0), f32_value(1.0)),
            crate::payload::cell_level_record(0, 2, false, -10.0),
            crate::payload::cell_level_record(1, 2, false, -300.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let want = 10f32.powf(-10.0 / 20.0);
        assert!((scene.inputs[2].volumes[1] - want).abs() < 1e-4, "{:?}", scene.inputs[2].volumes);
        let folded = scene
            .matrix_overrides
            .iter()
            .find(|c| c.source == 2 && c.block == 1)
            .map(|c| c.gain);
        assert_eq!(folded, Some(0.0));
    }

    #[test]
    fn audit_mono_playback_split_dest_silent_cell_keeps_its_override() {
        let records = vec![
            (key(0x0000, 2, 0), f32_value(0.0)),
            crate::payload::cell_level_record(0, 0, true, -12.0),
            crate::payload::cell_level_record(1, 0, true, -300.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let gain = |block: usize| {
            scene
                .matrix_overrides
                .iter()
                .find(|c| c.source == 18 && c.block == block)
                .map(|c| c.gain)
        };
        assert_eq!(gain(0), Some(10f32.powf(-12.0 / 20.0)));
        assert_eq!(gain(1), Some(0.0));
    }

    #[test]
    fn audit_mono_source_split_dest_pan_is_per_block() {
        let records = vec![
            (key(0x0000, 0, 0), f32_value(0.0)),
            (key(0x0000, 2, 0), f32_value(0.0)),
            crate::payload::cell_level_record(0, 0, false, -6.0),
            crate::payload::cell_level_record(1, 0, false, -6.0),
            crate::payload::cell_record(0, 0, false, 1, 0.0),
            crate::payload::cell_record(1, 0, false, 1, -0.5),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.inputs[0].balance[0], 0);
        assert_eq!(scene.inputs[0].balance[1], -50);
    }

    #[test]
    fn a_linked_output_fader_stands_for_both_sides() {
        // PH 7/8 is display pair 3 = internal pair 0. The served fader
        // record exists on the even display channel only; the strip shows
        // max(left, right), so both sides must carry the served value.
        let link = (crate::payload::channel_record(2, 6, 0x0000, 1.0).0, f32_value(1.0));
        let fader = (crate::payload::fader_record(6, 0, -30.0).0, f32_value(-30.0));
        let scene = records_to_scene("Fireface UCX", &[link, fader]);
        let want = 10f32.powf(-30.0 / 20.0);
        assert!((scene.outputs[0].volume - want).abs() < 1e-4, "{:?}", scene.outputs[0].volume);
        assert!((scene.outputs[1].volume - want).abs() < 1e-4, "{:?}", scene.outputs[1].volume);
        // A stale odd record in the cumulative map (a provisional
        // local write the server never echoes for a linked pair)
        // must not overwrite the mirrored side.
        let stale_odd = crate::payload::fader_record(7, 0, -23.32);
        let scene = records_to_scene("Fireface UCX", &[link, fader, stale_odd]);
        assert!((scene.outputs[0].volume - want).abs() < 1e-4, "{:?}", scene.outputs[0].volume);
        assert!((scene.outputs[1].volume - want).abs() < 1e-4, "{:?}", scene.outputs[1].volume);
        // A split pair keeps the served side only.
        let split = (crate::payload::channel_record(2, 6, 0x0000, 0.0).0, f32_value(0.0));
        let split_scene = records_to_scene("Fireface UCX", &[split, fader]);
        assert!((split_scene.outputs[0].volume - want).abs() < 1e-4);
    }

    #[test]
    fn a_mono_odd_source_slot_is_its_parity_row_level() {
        // AN4 (input 3) split from AN3, sending into display pair 0
        // (internal pair 1) at a linked destination: the even row
        // holds the folded pair value (-168 dB, silent), the odd
        // parity row holds the send (-14 dB). The strip slot is the
        // pair level, taken from the parity row.
        let records = vec![
            (key(0x0000, 0, 2), f32_value(0.0)),
            crate::payload::channel_record(2, 0, 0x0000, 1.0),
            crate::payload::cell_level_record(0, 3, false, -168.0),
            crate::payload::cell_level_record(1, 3, false, -14.0),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let want = 10f32.powf(-14.0 / 20.0);
        assert!(
            (scene.inputs[3].volumes[1] - want).abs() < 1e-4,
            "AN4 slot must read the parity row, got {:?}",
            scene.inputs[3].volumes
        );
    }

    #[test]
    fn main_bus_cells_project_to_main_sends() {
        // Destination 0 cells: input 0 at -6 dB pan +0.5, playback 1
        // (source byte 1, kind source bit set) at 0 dB. A fader
        // record at destination byte 0 must not be read as a cell.
        let records = vec![
            (cell_key(0, 0, 0, false), f32_value(-6.0)),
            (cell_key(0, 0, 1, false), f32_value(0.5)),
            (cell_key(0, 1, 0, true), f32_value(0.0)),
            (crate::payload::fader_record(0, 0, -20.0)),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        let in0 = scene
            .main_sends
            .iter()
            .find(|s| s.source == 0)
            .expect("input 0 main send");
        assert!((in0.gain - 0.5011872).abs() < 1e-6, "{in0:?}");
        assert_eq!(in0.pan, 50);
        let pb1 = scene
            .main_sends
            .iter()
            .find(|s| s.source == 19)
            .expect("playback 1 main send");
        assert!((pb1.gain - 1.0).abs() < 1e-6);
        // The fader record still lands on output pair 1 (display 0).
        assert!((scene.outputs[2].volume - 0.1).abs() < 1e-4);
    }

    #[test]
    fn block3_monitor_fields_project() {
        let records = vec![
            (key(0x0011, 3, 0), f32_value(4.0)),
            (key(0x001a, 3, 0), f32_value(1.0)),
            (key(0x001b, 3, 0), f32_value(-12.0)),
        ];
        let scene = records_to_scene("Fireface UCX", &records);
        // Wire value 4 is a base display channel: pair 2 on the wire,
        // internal pair 3 on the UCX.
        assert_eq!(scene.settings.main_out, Some(3));
        assert!(scene.settings.dim);
        assert_eq!(scene.settings.dim_amount_db, -12.0);
    }

    #[test]
    fn empty_records_keep_main_assigned_to_the_factory_pair() {
        // The placeholder before the first handshake carries no
        // assignment record; Main Out still holds the factory pair
        // (display channel 6 = AN 1/2, internal pair 0 on the UCX).
        let scene = records_to_scene("Fireface UCX", &[]);
        assert_eq!(scene.settings.main_out, Some(0));
    }

    #[test]
    fn negative_main_assignment_keeps_the_factory_pair() {
        // Main Out always holds a pair: a -1 assignment value is
        // ignored, as on the serving side.
        let records = vec![(key(0x0011, 3, 0), f32_value(-1.0))];
        let scene = records_to_scene("Fireface UCX", &records);
        assert_eq!(scene.settings.main_out, Some(0));
    }
}
