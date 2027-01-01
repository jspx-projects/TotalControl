//! Typed core model (`Scene`) → served records.
//!
//! The inverse of [`crate::project`], for scene apply as a TC client:
//! a GUI-internal scene (undo stacks, factory builders, workspace
//! scenes) becomes a complete record set the server loads as state.

use totalcontrol_core::channel::{EqBandType, InputEq};
use totalcontrol_core::{Dynamics, Echo, InputChannel, OutputChannel, PlaybackChannel, Reverb, Scene};

use crate::payload::{block3_record, cell_record, channel_record, fader_record, main_cell_record};
use crate::record::Record;

fn db_of(value: f32) -> f32 {
    if value <= 0.0 {
        -300.0
    } else {
        (20.0 * value.log10()).clamp(-65.0, 6.0)
    }
}

fn on(v: bool) -> f32 {
    if v { 1.0 } else { 0.0 }
}

fn name_records(out: &mut Vec<Record>, block: u8, index: usize, name: &str) {
    let mut bytes = [0u8; 16];
    for (i, b) in name.bytes().take(16).enumerate() {
        bytes[i] = b;
    }
    for chunk in 0..4 {
        let mut value = [0u8; 4];
        value.copy_from_slice(&bytes[chunk * 4..chunk * 4 + 4]);
        out.push(channel_record(block, index as u8, 0x0001 + ((chunk as u16) << 8), f32::from_le_bytes(value)));
    }
}

fn eq_records(out: &mut Vec<Record>, block: u8, idx: usize, eq: &InputEq) {
    out.push(channel_record(block, idx as u8, 0x0016, on(eq.enabled)));
    out.push(channel_record(block, idx as u8, 0x0015, on(eq.low_cut_enabled)));
    out.push(channel_record(block, idx as u8, 0x0018, eq.low_cut_freq_hz as f32));
    out.push(channel_record(block, idx as u8, 0x0017, (eq.low_cut_slope_db_oct / 6).saturating_sub(1) as f32));
    let freqs = [0x0019u16, 0x001c, 0x001f];
    let qs = [0x001au16, 0x001d, 0x0020];
    let gains = [0x001bu16, 0x001e, 0x0021];
    for (i, band) in eq.bands.iter().enumerate() {
        out.push(channel_record(block, idx as u8, freqs[i], band.freq_hz as f32));
        out.push(channel_record(block, idx as u8, qs[i], band.q));
        out.push(channel_record(block, idx as u8, gains[i], band.gain_db));
    }
    out.push(channel_record(block, idx as u8, 0x0022, if matches!(eq.bands[0].band_type, EqBandType::LowShelf) { 1.0 } else { 0.0 }));
    out.push(channel_record(block, idx as u8, 0x0023, match eq.bands[2].band_type {
        EqBandType::HighShelf => 1.0,
        EqBandType::LowPass => 2.0,
        _ => 0.0,
    }));
}

fn dynamics_records(out: &mut Vec<Record>, block: u8, idx: usize, d: &Dynamics) {
    out.push(channel_record(block, idx as u8, 0x0025, on(d.on)));
    out.push(channel_record(block, idx as u8, 0x0024, on(d.auto_level)));
    out.push(channel_record(block, idx as u8, 0x0029, d.gain_db));
    out.push(channel_record(block, idx as u8, 0x002a, d.attack_ms as f32));
    out.push(channel_record(block, idx as u8, 0x002b, d.release_ms as f32));
    out.push(channel_record(block, idx as u8, 0x002c, d.comp_threshold_db));
    out.push(channel_record(block, idx as u8, 0x002d, d.comp_ratio));
    out.push(channel_record(block, idx as u8, 0x002e, d.exp_threshold_db));
    out.push(channel_record(block, idx as u8, 0x002f, d.exp_ratio));
    out.push(channel_record(block, idx as u8, 0x0026, d.auto_max_gain_db));
    out.push(channel_record(block, idx as u8, 0x0027, d.auto_headroom_db));
    out.push(channel_record(block, idx as u8, 0x0028, d.auto_rise_s));
}

fn input_records(out: &mut Vec<Record>, c: &InputChannel) {
    let i = c.id;
    name_records(out, 0, i, &c.name);
    out.push(channel_record(0, i as u8, 0x0002, on(c.mute)));
    out.push(channel_record(0, i as u8, 0x0003, c.rev_return_db));
    if let Some(level) = c.level {
        out.push(channel_record(0, i as u8, 0x0004, level.code() as f32));
    }
    if let Some(gain) = c.gain {
        out.push(channel_record(0, i as u8, 0x0005, gain as f32));
    }
    out.push(channel_record(0, i as u8, 0x0007, on(if i % 2 == 1 { c.phase_r } else { c.phase })));
    out.push(channel_record(0, i as u8, 0x0008, on(c.ms_proc)));
    out.push(channel_record(0, i as u8, 0x0009, c.width));
    out.push(channel_record(0, i as u8, 0x000a, on(c.pfl)));
    out.push(channel_record(0, i as u8, 0x000b, if c.fx_send_db <= -65.0 { -300.0 } else { c.fx_send_db }));
    out.push(channel_record(0, i as u8, 0x000d, on(c.phantom)));
    out.push(channel_record(0, i as u8, 0x000e, on(c.instrument)));
    out.push(channel_record(0, i as u8, 0x000f, on(c.record)));
    out.push(channel_record(0, i as u8, 0x0010, on(c.autoset)));
    out.push(channel_record(0, i as u8, 0x0011, c.talkback_select));
    out.push(channel_record(0, i as u8, 0x0014, on(c.pad)));
    if let Some(eq) = &c.eq {
        eq_records(out, 0, i, eq);
    }
    if let Some(d) = &c.dynamics {
        dynamics_records(out, 0, i, d);
    }
}

fn playback_records(out: &mut Vec<Record>, c: &PlaybackChannel) {
    let i = c.id;
    name_records(out, 1, i, &c.name);
    out.push(channel_record(1, i as u8, 0x0000, on(!c.split)));
    out.push(channel_record(1, i as u8, 0x0002, on(c.mute)));
    out.push(channel_record(1, i as u8, 0x0003, c.rev_return_db));
    out.push(channel_record(1, i as u8, 0x0005, c.gain_value));
    out.push(channel_record(1, i as u8, 0x0007, on(c.phase)));
    out.push(channel_record(1, i as u8, 0x0008, on(c.ms_proc)));
    out.push(channel_record(1, i as u8, 0x0009, c.width));
    out.push(channel_record(1, i as u8, 0x000a, on(c.pfl)));
    out.push(channel_record(1, i as u8, 0x000b, if c.fx_send_db <= -65.0 { -300.0 } else { c.fx_send_db }));
    out.push(channel_record(1, i as u8, 0x000f, on(c.record)));
    out.push(channel_record(1, i as u8, 0x0011, c.talkback_select as f32));
}

fn output_records(out: &mut Vec<Record>, order: &crate::addressing::DisplayOrder, c: &OutputChannel) {
    // Wire records address outputs by display channel.
    let i = order.display_channel(c.id);
    name_records(out, 2, i, &c.name);
    out.push(channel_record(2, i as u8, 0x0002, on(c.mute)));
    out.push(channel_record(2, i as u8, 0x0003, c.fx_return_db));
    out.push(channel_record(2, i as u8, 0x0004, c.strip_level));
    out.push(channel_record(2, i as u8, 0x0005, c.gain_value));
    out.push(channel_record(2, i as u8, 0x0007, on(if c.id % 2 == 1 { c.phase_r } else { c.phase_l })));
    out.push(channel_record(2, i as u8, 0x0008, on(c.ms_proc)));
    out.push(channel_record(2, i as u8, 0x0009, c.width));
    out.push(channel_record(2, i as u8, 0x000a, on(c.cue)));
    out.push(channel_record(2, i as u8, 0x000c, on(c.loopback)));
    out.push(channel_record(2, i as u8, 0x000f, on(c.record)));
    out.push(channel_record(2, i as u8, 0x0011, c.talkback_select as f32));
    out.push(channel_record(2, i as u8, 0x0012, on(c.no_trim)));
    out.push(fader_record(i as u8, 0, db_of(c.volume)));
    out.push(fader_record(i as u8, 1, c.balance as f32 / 100.0));
    if let Some(eq) = &c.eq {
        eq_records(out, 2, i, eq);
    }
    if let Some(d) = &c.dynamics {
        dynamics_records(out, 2, i, d);
    }
    if let Some(room) = &c.roomeq {
        out.push(channel_record(2, i as u8, 0x0035, on(room.enabled)));
        out.push(channel_record(2, i as u8, 0x0036, c.delay_ms.max(0.0)));
        for (j, band) in room.bands.iter().enumerate() {
            let base = 0x0037u16 + (j as u16) * 3;
            out.push(channel_record(2, i as u8, base, band.freq_hz as f32));
            out.push(channel_record(2, i as u8, base + 1, band.q));
            out.push(channel_record(2, i as u8, base + 2, band.gain_db));
        }
        for (band, prop) in [(0usize, 0x0052u16), (7, 0x0053), (8, 0x0054)] {
            if let Some(code) = room.bands[band].type_code {
                out.push(channel_record(2, i as u8, prop, code as f32));
            }
        }
    }
}

/// Channel-global solo flag of one internal source channel (18+ = playback).
fn solo_of(scene: &Scene, src: usize, playback: bool) -> bool {
    if playback {
        scene.playbacks.get(src.wrapping_sub(18)).is_some_and(|c| c.solo)
    } else {
        scene.inputs.get(src).is_some_and(|c| c.solo)
    }
}

fn cell_records(out: &mut Vec<Record>, scene: &Scene) {
    let dest_pairs = scene.outputs.len().div_ceil(2).max(1);
    // Source pairs: (base mono, playback, volumes slice, pans slice, balance slice, linked)
    struct Src<'a> {
        base: usize,
        playback: bool,
        volumes: &'a [f32],
        pans: &'a [i8],
        balance: &'a [i8],
        linked: bool,
    }
    let mut sources: Vec<Src> = Vec::new();
    for pair in 0..scene.inputs.len() / 2 {
        let c = &scene.inputs[pair * 2];
        sources.push(Src {
            base: pair * 2,
            playback: false,
            volumes: &c.volumes,
            pans: &c.pans,
            balance: &c.balance,
            linked: scene.settings.input_pair_link.get(pair).copied().unwrap_or(false),
        });
    }
    for pair in 0..scene.playbacks.len() / 2 {
        let c = &scene.playbacks[pair * 2];
        sources.push(Src {
            base: pair * 2 + 18,
            playback: true,
            volumes: &c.volumes,
            pans: &c.pans,
            balance: &c.balance,
            linked: !c.split,
        });
    }
    let has_override = |src: usize, block: usize| {
        scene.matrix_overrides.iter().any(|o| o.source == src && o.block == block)
    };
    let order = crate::addressing::DisplayOrder::for_model(&scene.model);
    for s in &sources {
        for dest_pair in 0..dest_pairs {
            let vol = s.volumes.get(dest_pair).copied().unwrap_or(0.0);
            let pan = s.pans.get(dest_pair).copied().unwrap_or(0) as f32 / 100.0;
            // The model stores the send per internal pair; the wire
            // addresses the display destination block.
            for side in 0..2 {
                let block = order.dest_block(dest_pair, side);
                let srcs: &[usize] = if s.linked { &[s.base] } else { &[s.base, s.base + 1] };
                for &src in srcs {
                    if has_override(src, block) {
                        continue; // emitted below from matrix_overrides
                    }
                    let rec_src = if s.playback { src - 18 } else { src };
                    if s.linked {
                        out.push(cell_record(block as u8, rec_src as u8, s.playback, 0, db_of(vol)));
                        out.push(cell_record(block as u8, rec_src as u8, s.playback, 1, pan));
                    } else {
                        out.push(cell_record(block as u8, rec_src as u8, s.playback, 0, -300.0));
                    }
                    if solo_of(scene, src, s.playback) {
                        out.push(cell_record(block as u8, rec_src as u8, s.playback, 2, 64.0));
                    }
                }
            }
        }
    }
    // Dest-0 Main sends ride on destination block 0.
    for ms in &scene.main_sends {
        let playback = ms.source >= 18;
        let src = if playback { ms.source - 18 } else { ms.source };
        out.push(main_cell_record(src as u8, playback, 0, db_of(ms.gain)));
        out.push(main_cell_record(src as u8, playback, 1, ms.pan as f32 / 100.0));
    }
    for o in &scene.matrix_overrides {
        // `o.block` is a display destination block in a projected scene.
        let playback = o.source >= 18;
        let src = if playback { o.source - 18 } else { o.source };
        out.push(cell_record(o.block as u8, src as u8, playback, 0, db_of(o.gain)));
        let solo = if playback {
            scene.playbacks.get(src).is_some_and(|c| c.solo)
        } else {
            scene.inputs.get(src).is_some_and(|c| c.solo)
        };
        if solo {
            out.push(cell_record(o.block as u8, src as u8, playback, 2, 64.0));
        }
        // Balance rides on the pair's strip when the source pair is linked.
        let pair = src / 2;
        let balance = if playback {
            scene.playbacks.get(pair * 2).and_then(|c| c.balance.get(o.block)).copied()
        } else {
            scene.inputs.get(pair * 2).and_then(|c| c.balance.get(o.block)).copied()
        };
        if let Some(b) = balance {
            out.push(cell_record(o.block as u8, src as u8, playback, 1, b as f32 / 100.0));
        }
    }
}

fn block3_records(out: &mut Vec<Record>, order: &crate::addressing::DisplayOrder, scene: &Scene) {
    let s = &scene.settings;
    // Assignment values are internal pairs in typed settings.
    // The wire carries base display channels.
    let opt = |v: Option<usize>| {
        v.map(|pair| order.assignment_wire(Some(pair)))
            .unwrap_or(-1.0)
    };
    out.push(block3_record(0x0010, on(s.speaker_b_linked)));
    out.push(block3_record(0x0011, opt(s.main_out)));
    out.push(block3_record(0x0012, opt(s.main_b_out)));
    out.push(block3_record(0x0013, opt(s.phones_out)));
    out.push(block3_record(0x0014, opt(s.phones_2_out)));
    out.push(block3_record(0x0015, opt(s.phones_3_out)));
    out.push(block3_record(0x0016, opt(s.phones_4_out)));
    out.push(block3_record(0x0017, on(s.speaker_b)));
    let cued = scene
        .outputs
        .iter()
        .find(|o| o.cue)
        .map(|o| order.display_channel(o.id) as f32)
        .unwrap_or(-1.0);
    out.push(block3_record(0x0018, cued));
    // The wire carries the slot code (0 = Main Out, 1..4 = Phones
    // slots), derived from the assignments, not the pair index.
    let cue_code = s.cue_target_pair.and_then(|p| {
        if s.main_out == Some(p) {
            Some(0)
        } else if s.phones_out == Some(p) {
            Some(1)
        } else if s.phones_2_out == Some(p) {
            Some(2)
        } else if s.phones_3_out == Some(p) {
            Some(3)
        } else if s.phones_4_out == Some(p) {
            Some(4)
        } else {
            None
        }
    });
    out.push(block3_record(0x0019, cue_code.map(|c| c as f32).unwrap_or(0.0)));
    out.push(block3_record(0x001a, on(s.dim)));
    out.push(block3_record(0x001b, s.dim_amount_db));
    out.push(block3_record(0x001f, s.recall_db));
    out.push(block3_record(0x0020, on(s.mute_fx)));
    out.push(block3_record(0x0022, on(s.mono)));
    out.push(block3_record(0x0023, on(s.pfl_mode)));
    out.push(block3_record(0x0041, on(s.pfl_exclusive)));
    out.push(block3_record(
        0x0025,
        s.external_input_channel.map(|c| c as f32).unwrap_or(-1.0),
    ));
    out.push(block3_record(0x0026, s.external_input_gain_db));
    out.push(block3_record(0x0024, on(s.external_input)));
    out.push(block3_record(
        0x0028,
        s.talk_channel.map(|c| c as f32).unwrap_or(-1.0),
    ));
    out.push(block3_record(0x0027, 0.0)); // talkback engage is transient
    out.push(block3_record(
        0x0029,
        s.listen_channel.map(|c| c as f32).unwrap_or(-1.0),
    ));
    out.push(block3_record(0x002a, s.talkback_dim_db));
    out.push(block3_record(0x002b, s.listenback_dim_db));
    if let Some(rev) = &s.reverb {
        reverb_records(out, rev);
    }
    if let Some(echo) = &s.echo {
        echo_records(out, echo);
    }
}

fn reverb_records(out: &mut Vec<Record>, rev: &Reverb) {
    out.push(block3_record(0x002c, on(rev.on)));
    out.push(block3_record(0x002d, rev.kind as f32));
    out.push(block3_record(0x002e, rev.pre_delay_ms as f32));
    out.push(block3_record(0x002f, rev.low_cut_hz as f32));
    out.push(block3_record(0x0030, rev.high_cut_hz as f32));
    out.push(block3_record(0x0031, rev.attack_ms as f32));
    out.push(block3_record(0x0032, rev.hold_ms as f32));
    out.push(block3_record(0x0033, rev.release_ms as f32));
    out.push(block3_record(0x0034, rev.room_scale));
    out.push(block3_record(0x0035, rev.reverb_time_ds as f32 / 10.0));
    out.push(block3_record(0x0036, rev.high_damp_hz as f32));
    out.push(block3_record(0x0037, rev.smoothness as f32));
    out.push(block3_record(0x0038, rev.volume_db));
    out.push(block3_record(0x0039, rev.width / 100.0));
}

fn echo_records(out: &mut Vec<Record>, echo: &Echo) {
    out.push(block3_record(0x003a, on(echo.on)));
    out.push(block3_record(0x003b, echo.kind as f32));
    out.push(block3_record(0x003c, echo.delay_ms as f32 / 1000.0));
    out.push(block3_record(0x003d, echo.feedback as f32));
    out.push(block3_record(0x003e, echo.high_cut as f32));
    out.push(block3_record(0x003f, echo.volume_db));
    out.push(block3_record(0x0040, echo.width / 100.0));
}

/// Emit the complete record set for one typed scene.
pub fn scene_to_records(scene: &Scene) -> Vec<Record> {
    let order = crate::addressing::DisplayOrder::for_model(&scene.model);
    let mut out = Vec::new();
    for (pair, c) in scene.inputs.iter().enumerate() {
        if pair % 2 == 0 {
            let linked = scene.settings.input_pair_link.get(pair / 2).copied().unwrap_or(false);
            out.push(channel_record(0, c.id as u8, 0x0000, on(linked)));
        }
        input_records(&mut out, c);
    }
    for c in &scene.playbacks {
        playback_records(&mut out, c);
    }
    for (pair, c) in scene.outputs.iter().enumerate() {
        if pair % 2 == 0 {
            let linked = scene.settings.output_link.get(pair / 2).copied().unwrap_or(false);
            out.push(channel_record(
                2,
                order.display_channel(c.id) as u8,
                0x0000,
                on(linked),
            ));
        }
        output_records(&mut out, &order, c);
    }
    cell_records(&mut out, scene);
    block3_records(&mut out, &order, scene);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::records_to_scene;

    #[test]
    fn unproject_then_project_round_trips_straight_playback() {
        let mut scene = records_to_scene("Fireface UCX", &[]);
        scene.matrix_overrides.retain(|o| !(o.source == 18 && o.block < 2));
        scene.playbacks[0].volumes[0] = 0.5;
        scene.inputs[0].mute = true;
        scene.inputs[0].name = "VOX".into();
        let records = scene_to_records(&scene);
        let back = records_to_scene("Fireface UCX", &records);
        assert!((back.playbacks[0].volumes[0] - 0.5).abs() < 1e-3);
        assert!(back.inputs[0].mute);
        assert_eq!(back.inputs[0].name, "VOX");
    }

    #[test]
    fn unproject_then_project_round_trips_solo_main_and_pfl_mode() {
        let mut scene = records_to_scene("Fireface UCX", &[]);
        scene.inputs[0].trim = -6.0;
        scene.inputs[0].solo = true;
        scene.settings.pfl_mode = true;
        scene.settings.pfl_exclusive = true;
        scene.main_sends.push(totalcontrol_core::scene::MainSend {
            source: 0,
            gain: 0.5,
            pan: -25,
        });
        let records = scene_to_records(&scene);
        let back = records_to_scene("Fireface UCX", &records);
        // Trim has no wire property: it never travels in records
        // (it rides the TC status plane), so a record round trip
        // carries the default zero.
        assert_eq!(back.inputs[0].trim, 0.0);
        assert!(back.inputs[0].solo);
        assert!(back.settings.pfl_mode);
        assert!(back.settings.pfl_exclusive);
        let ms = back
            .main_sends
            .iter()
            .find(|m| m.source == 0)
            .expect("main send round-trips");
        assert!((ms.gain - 0.5).abs() < 1e-3);
        assert_eq!(ms.pan, -25);
    }
}
