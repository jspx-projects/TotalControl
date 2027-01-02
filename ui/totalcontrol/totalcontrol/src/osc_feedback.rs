//! Classic OSC 1.96 feedback builders, ported from the GUI's
//! `notify_rme_*` family onto a projected scene.  Page resends are
//! whole-page (the GUI sends per-change hints; the wire result for a
//! polling client is the same state).

use rosc::{OscMessage, OscPacket, OscType};

use totalcontrol_core::channel::EqBandType;
use totalcontrol_core::{ChannelId, Scene};

use crate::osc_rme::{gain_to_fader, hz_freq, pan_norm, Bus, RmeState};

pub struct FbCtx<'a> {
    pub scene: &'a Scene,
    pub rme: &'a RmeState,
    /// Whether the unit speaks the current (15-name) reverb
    /// generation; `/3/reverbType` carries the wire index.
    pub reverb_fifteen: bool,
    pub talkback_on: bool,
    pub meters_in: &'a [f32],
    pub meters_pb: &'a [f32],
    pub meters_out: &'a [f32],
    /// The served main-hidden channels. Classic OSC has one
    /// listener, not four slot pages, so no slot bit filters
    /// here: a main-hidden channel's feedback is skipped and
    /// the remaining channels keep their wire numbering (a gap
    /// where the hidden channel stood).
    pub hidden: &'a [ChannelId],
    pub out: Vec<OscPacket>,
}

impl<'a> FbCtx<'a> {
    pub fn value(&mut self, addr: String, value: f32) {
        self.out.push(OscPacket::Message(OscMessage {
            addr,
            args: vec![OscType::Float(value)],
        }));
    }
    pub fn string(&mut self, addr: String, value: String) {
        self.out.push(OscPacket::Message(OscMessage {
            addr,
            args: vec![OscType::String(value)],
        }));
    }
    pub fn boolean(&mut self, addr: String, on: bool) {
        self.value(addr, if on { 1.0 } else { 0.0 });
    }
    pub fn send(&mut self, addr: String, args: Vec<OscType>) {
        self.out.push(OscPacket::Message(OscMessage { addr, args }));
    }
    /// Whether `cid` is main-hidden. A pair representative's hide
    /// covers its odd sibling, matching the served hide law.
    pub fn is_hidden(&self, cid: ChannelId) -> bool {
        if self.hidden.contains(&cid) {
            return true;
        }
        match cid {
            ChannelId::Input(i) if i % 2 == 1 => {
                self.hidden.contains(&ChannelId::Input(i - 1))
            }
            ChannelId::Playback(i) if i % 2 == 1 => {
                self.hidden.contains(&ChannelId::Playback(i - 1))
            }
            ChannelId::Output(i) if i % 2 == 1 => {
                self.hidden.contains(&ChannelId::Output(i - 1))
            }
            _ => false,
        }
    }
}

fn trim_factor(db: f32) -> f32 {
    10f32.powf(db.clamp(-65.0, 0.0) / 20.0)
}

fn muted(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.mute),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.mute),
        ChannelId::Output(i) => scene.outputs.get(i).is_some_and(|c| c.mute),
    }
}

fn soloed(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.solo),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.solo),
        ChannelId::Output(i) => scene.outputs.get(i).is_some_and(|c| c.solo),
    }
}

/// Classic solo value source. The solo stem is shared: under
/// PFL mode the classic sender reads the Pfl cell (field
/// `0x0a`) for input and playback instead of Solo. The output
/// bus keeps Solo; its source under PFL mode is not decoded.
fn solo_or_pfl(scene: &Scene, cid: ChannelId) -> bool {
    if scene.settings.pfl_mode {
        match cid {
            ChannelId::Input(i) => return scene.inputs.get(i).is_some_and(|c| c.pfl),
            ChannelId::Playback(i) => return scene.playbacks.get(i).is_some_and(|c| c.pfl),
            ChannelId::Output(_) => {}
        }
    }
    soloed(scene, cid)
}

fn pair_linked(scene: &Scene, cid: ChannelId) -> bool {
    let pair = match cid {
        ChannelId::Input(i) => return scene.settings.input_pair_link.get(i / 2).copied().unwrap_or(true),
        ChannelId::Playback(i) => return scene.playbacks.get(i).is_some_and(|c| !c.split),
        ChannelId::Output(i) => return scene.settings.output_link.get(i / 2).copied().unwrap_or(true),
    };
    let _ = pair;
    false
}

fn scene_name(scene: &Scene, cid: ChannelId) -> String {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).map(|c| c.name.clone()),
        ChannelId::Playback(i) => scene.playbacks.get(i).map(|c| c.name.clone()),
        ChannelId::Output(i) => scene.outputs.get(i).map(|c| c.name.clone()),
    }
    .unwrap_or_default()
}

fn rme_db_string(gain: f32) -> String {
    if gain <= 0.0 {
        "-oo".into()
    } else {
        format!("{:.1} dB", 20.0 * gain.log10())
    }
}

fn rme_pan_string(pan: i8) -> String {
    match pan {
        0 => "C".into(),
        p if p < 0 => format!("L{:02}", -p),
        p => format!("R{:02}", p),
    }
}

fn gain_db(idx: usize, raw: u32) -> f32 {
    if idx < 2 {
        raw as f32
    } else {
        raw as f32 * 0.5
    }
}

fn gain_norm(ctx: &FbCtx, idx: usize, raw: u32) -> f32 {
    let max = ctx
        .scene
        .inputs
        .get(idx)
        .and_then(|c| c.gain_max)
        .unwrap_or(if idx < 2 { 65 } else { ctx.rme.gain_max_34 });
    (raw as f32 / max.max(1) as f32).clamp(0.0, 1.0)
}

fn channel_volume(ctx: &FbCtx, cid: ChannelId) -> (f32, usize) {
    match cid {
        ChannelId::Output(i) => {
            (ctx.scene.outputs.get(i).map(|o| o.volume).unwrap_or(0.0), i)
        }
        ChannelId::Input(i) => {
            let c = ctx.scene.inputs.get(i);
            (
                c.and_then(|c| c.volumes.get(ctx.rme.submix)).copied().unwrap_or(0.0)
                    * trim_factor(c.map(|c| c.trim).unwrap_or(0.0)),
                ctx.rme.submix,
            )
        }
        ChannelId::Playback(i) => {
            let c = ctx.scene.playbacks.get(i);
            (
                c.and_then(|c| c.volumes.get(ctx.rme.submix)).copied().unwrap_or(0.0)
                    * trim_factor(c.map(|c| c.trim).unwrap_or(0.0)),
                ctx.rme.submix,
            )
        }
    }
}

/// Pan of one source into one output pair, from a projected scene.
/// At a split destination pair the classic session submix word
/// carries the pair's even channel (TMFX decode: the classic
/// session holds one channel word and no side field), so the send
/// reads the even block's own balpan leaf: the projection stores
/// split-destination leaves in `balance` at display block indices.
pub(crate) fn scene_channel_pan(scene: &Scene, cid: ChannelId, out: usize) -> i8 {
    let split_leaf = |balance: &[i8]| -> Option<i8> {
        if scene.settings.output_link.get(out).copied() == Some(false) {
            let block =
                totalcontrol_link::addressing::DisplayOrder::for_model(&scene.model)
                    .display_pair(out)
                    * 2;
            balance.get(block).copied()
        } else {
            None
        }
    };
    match cid {
        ChannelId::Input(i) => scene
            .inputs
            .get(i)
            .and_then(|c| split_leaf(&c.balance).or_else(|| c.pans.get(out).copied()))
            .unwrap_or(0),
        ChannelId::Playback(i) => scene
            .playbacks
            .get(i)
            .and_then(|c| split_leaf(&c.balance).or_else(|| c.pans.get(out).copied()))
            .unwrap_or(0),
        ChannelId::Output(i) => scene.outputs.get(i).map(|c| c.balance).unwrap_or(0),
    }
}

fn channel_pan(ctx: &FbCtx, cid: ChannelId) -> i8 {
    let (_, out) = channel_volume(ctx, cid);
    scene_channel_pan(ctx.scene, cid, out)
}

fn page1_meter(ctx: &FbCtx, idx: usize) -> f32 {
    let arr = match ctx.rme.bus {
        Bus::Input => ctx.meters_in,
        Bus::Playback => ctx.meters_pb,
        Bus::Output => ctx.meters_out,
    };
    arr.get(idx).copied().unwrap_or(0.0)
}

fn selected_meter(ctx: &FbCtx) -> f32 {
    page1_meter(ctx, ctx.rme.channel)
}

pub fn page1(ctx: &mut FbCtx) {
    let end = (ctx.rme.bank + ctx.rme.bank_size.max(1)).min(crate::osc_rme::CHANNELS);
    for idx in ctx.rme.bank..end {
        let n = idx - ctx.rme.bank + 1;
        let cid = match ctx.rme.bus {
            Bus::Input => ChannelId::Input(idx),
            Bus::Playback => ChannelId::Playback(idx),
            Bus::Output => ChannelId::Output(idx),
        };
        if ctx.is_hidden(cid) {
            continue;
        }
        page1_channel(ctx, cid, n);
    }
    if let Some(pair) = ctx.scene.settings.main_out {
        if let Some(volume) = ctx.scene.outputs.get(pair * 2).map(|ch| ch.volume) {
            ctx.value("/1/mastervolume".into(), gain_to_fader(volume));
            ctx.string("/1/mastervolumeVal".into(), rme_db_string(volume));
        }
    }
    if let Some(name) = ctx.scene.outputs.get(ctx.rme.submix * 2).map(|out| out.name.clone()) {
        ctx.string("/1/labelSubmix".into(), name);
    }
    let s = &ctx.scene.settings;
    ctx.boolean("/1/mainDim".into(), s.dim);
    ctx.boolean("/1/mainRecall".into(), false);
    ctx.boolean("/1/mainSpeakerB".into(), s.speaker_b);
    ctx.boolean("/1/speakerBLinked".into(), s.speaker_b_linked);
    ctx.boolean("/1/mainMuteFx".into(), s.mute_fx);
    ctx.boolean("/1/mainMono".into(), s.mono);
    ctx.boolean("/1/mainExtIn".into(), s.external_input);
    ctx.boolean("/1/mainTalkback".into(), ctx.talkback_on);
    ctx.boolean("/1/globalMute".into(), any_muted(ctx.scene));
    ctx.boolean("/1/globalSolo".into(), any_soloed(ctx.scene));
    ctx.boolean("/1/trim".into(), false);
}

pub fn page2(ctx: &mut FbCtx) {
    let idx = ctx.rme.channel;
    let cid = match ctx.rme.bus {
        Bus::Input => ChannelId::Input(idx),
        Bus::Playback => ChannelId::Playback(idx),
        Bus::Output => ChannelId::Output(idx),
    };
    if !ctx.is_hidden(cid) {
        page2_channel(ctx, cid);
        let value = selected_meter(ctx);
        ctx.value("/2/levelLeft".into(), value);
        ctx.value("/2/levelRight".into(), value);
    }
    if let Some(out) = ctx.scene.outputs.get(ctx.rme.submix * 2) {
        ctx.string("/2/labelSubmix".into(), out.name.clone());
    }
}

pub fn meters(ctx: &mut FbCtx) {
    let end = (ctx.rme.bank + ctx.rme.bank_size.max(1)).min(crate::osc_rme::CHANNELS);
    for idx in ctx.rme.bank..end {
        let n = idx - ctx.rme.bank + 1;
        let cid = match ctx.rme.bus {
            Bus::Input => ChannelId::Input(idx),
            Bus::Playback => ChannelId::Playback(idx),
            Bus::Output => ChannelId::Output(idx),
        };
        if ctx.is_hidden(cid) {
            continue;
        }
        let value = page1_meter(ctx, idx);
        ctx.value(format!("/1/level{n}Left"), value);
        ctx.value(format!("/1/level{n}Right"), value);
    }
    let selected_cid = match ctx.rme.bus {
        Bus::Input => ChannelId::Input(ctx.rme.channel),
        Bus::Playback => ChannelId::Playback(ctx.rme.channel),
        Bus::Output => ChannelId::Output(ctx.rme.channel),
    };
    if !ctx.is_hidden(selected_cid) {
        let selected = selected_meter(ctx);
        ctx.value("/2/levelLeft".into(), selected);
        ctx.value("/2/levelRight".into(), selected);
    }
}

fn any_muted(scene: &Scene) -> bool {
    scene.inputs.iter().any(|c| c.mute)
        || scene.playbacks.iter().any(|c| c.mute)
        || scene.outputs.iter().any(|c| c.mute)
}

fn any_soloed(scene: &Scene) -> bool {
    scene.inputs.iter().any(|c| c.solo)
        || scene.playbacks.iter().any(|c| c.solo)
        || scene.outputs.iter().any(|c| c.solo)
}

pub fn page3(
    ctx: &mut FbCtx,
    groups: &[(bool, bool, bool); 4],
    active_snapshot: u8,
) {
    let r = ctx.scene.settings.reverb.clone().unwrap_or_default();
    ctx.boolean("/3/reverbEnable".into(), r.on);
    ctx.value(
        "/3/reverbType".into(),
        totalcontrol_core::presets::algorithm_leaf_to_wire_gen(r.kind, ctx.reverb_fifteen) as f32,
    );
    ctx.value("/3/reverbPredelay".into(), r.pre_delay_ms as f32 / 999.0);
    ctx.value("/3/reverbLowcut".into(), hz_freq(r.low_cut_hz as f32, 20.0, 500.0));
    ctx.value("/3/reverbHighcut".into(), hz_freq(r.high_cut_hz as f32, 5000.0, 20_000.0));
    ctx.value("/3/reverbRoomscale".into(), ((r.room_scale - 0.5) / 2.5).clamp(0.0, 1.0));
    ctx.value("/3/reverbAttack".into(), ((r.attack_ms as f32 - 5.0) / 395.0).clamp(0.0, 1.0));
    ctx.value("/3/reverbHold".into(), ((r.hold_ms as f32 - 5.0) / 395.0).clamp(0.0, 1.0));
    ctx.value("/3/reverbRelease".into(), ((r.release_ms as f32 - 5.0) / 495.0).clamp(0.0, 1.0));
    ctx.value("/3/reverbTime".into(), ((r.reverb_time_ds as f32 - 1.0) / 49.0).clamp(0.0, 1.0));
    ctx.value("/3/reverbHighdamp".into(), hz_freq(r.high_damp_hz as f32, 1000.0, 20_000.0));
    ctx.value("/3/reverbSmooth".into(), r.smoothness as f32 / 100.0);
    ctx.value("/3/reverbWidth".into(), r.width as f32 / 100.0);
    ctx.value("/3/reverbVolume".into(), ((r.volume_db + 65.0) / 65.0).clamp(0.0, 1.0));
    let e = ctx.scene.settings.echo.clone().unwrap_or_default();
    ctx.boolean("/3/echoEnable".into(), e.on);
    ctx.value("/3/echoType".into(), e.kind as f32 / 2.0);
    ctx.value("/3/echoDelaytime".into(), e.delay_ms as f32 / 2000.0);
    ctx.value("/3/echoFeedback".into(), e.feedback as f32 / 100.0);
    ctx.value("/3/echoWidth".into(), e.width as f32 / 100.0);
    ctx.value("/3/echoVolume".into(), ((e.volume_db + 65.0) / 65.0).clamp(0.0, 1.0));
    ctx.boolean("/3/globalMute".into(), any_muted(ctx.scene));
    ctx.boolean("/3/globalSolo".into(), any_soloed(ctx.scene));
    for n in 1..=8u8 {
        ctx.boolean(format!("/3/snapshots/{}/1", 9 - n), active_snapshot == n);
    }
    for (idx, (mute_linked, solo_linked, fader_linked)) in groups.iter().enumerate() {
        ctx.boolean(format!("/3/muteGroups/{}/1", 4 - idx), *mute_linked);
        ctx.boolean(format!("/3/soloGroups/{}/1", 4 - idx), *solo_linked);
        ctx.boolean(format!("/3/faderGroups/{}/1", 4 - idx), *fader_linked);
    }
}

pub fn page(ctx: &mut FbCtx, page: u8, groups: &[(bool, bool, bool); 4], active_snapshot: u8) {
    match page {
        1 => page1(ctx),
        2 => page2(ctx),
        3 => page3(ctx, groups, active_snapshot),
        4 => page4(ctx),
        _ => {}
    }
}

/// Classic page 4: the selected output's RoomEQ block.  Ranges
/// are the strip-template ranges (delay 0..42.5 ms, band gain
/// -20..20 dB, band frequency 20..20000 Hz log, band Q 0.4..9.9,
/// band type codes 0..3).  The volume correction reads the
/// -24..+3 dB calibration range on an output carrying a RoomEQ
/// block and the plain 0..65 channel-gain range elsewhere.  An
/// output with no RoomEQ block sends zero defaults, as the
/// host getter does.
pub fn page4(ctx: &mut FbCtx) {
    use crate::osc_rme::{page4_display_output, range_lin01};

    let idx = page4_display_output(ctx.rme);
    let out = ctx.scene.outputs.get(idx).cloned();
    let room = out
        .as_ref()
        .and_then(|o| o.roomeq)
        .unwrap_or_default();
    let calibration = out.as_ref().is_some_and(|o| o.roomeq.is_some());

    ctx.boolean("/4/leftChannel".into(), ctx.rme.left_active);
    ctx.boolean("/4/rightChannel".into(), ctx.rme.right_active);
    let delay = out.as_ref().map(|o| o.delay_ms).unwrap_or(0.0);
    ctx.value("/4/reqDelay".into(), range_lin01(delay, 0.0, 42.5));
    ctx.string("/4/reqDelayVal".into(), format!("{:.2} ms", delay));
    let gain_value = out.as_ref().map(|o| o.gain_value).unwrap_or(0.0);
    let (corr, corr_val) = if calibration {
        (
            range_lin01(gain_value, -24.0, 3.0),
            format!("{gain_value:.1} dB"),
        )
    } else {
        (range_lin01(gain_value, 0.0, 65.0), format!("{gain_value:.1} dB"))
    };
    ctx.value("/4/reqVolumeCorr".into(), corr);
    ctx.string("/4/reqVolumeCorrVal".into(), corr_val);
    ctx.boolean("/4/reqEnable".into(), room.enabled);
    for (band_no, band_idx) in [(1usize, 0usize), (8, 7), (9, 8)] {
        let code = room.bands[band_idx].type_code.unwrap_or(0).clamp(0, 3);
        ctx.value(
            format!("/4/reqType{band_no}"),
            code as f32 / 3.0,
        );
        ctx.string(
            format!("/4/reqType{band_no}Val"),
            room_eq_type_name(band_idx, code).into(),
        );
    }
    for (i, band) in room.bands.iter().enumerate() {
        let n = i + 1;
        ctx.value(
            format!("/4/reqGain{n}"),
            range_lin01(band.gain_db, -20.0, 20.0),
        );
        ctx.string(format!("/4/reqGain{n}Val"), format!("{:.1} dB", band.gain_db));
        ctx.value(
            format!("/4/reqFreq{n}"),
            hz_freq(band.freq_hz as f32, 20.0, 20_000.0),
        );
        ctx.string(format!("/4/reqFreq{n}Val"), format!("{} Hz", band.freq_hz));
        ctx.value(format!("/4/reqQ{n}"), range_lin01(band.q, 0.4, 9.9));
        ctx.string(format!("/4/reqQ{n}Val"), format!("{:.1}", band.q));
    }
    ctx.string(
        "/4/trackname".into(),
        out.as_ref().map(|o| o.name.clone()).unwrap_or_default(),
    );
}

fn room_eq_type_name(band: usize, code: i32) -> &'static str {
    let names: [&str; 4] = match band {
        0 => ["Bell", "Shelf", "High Pass", "Low Pass"],
        _ => ["Bell", "Shelf", "Low Pass", "High Pass"],
    };
    names[code.clamp(0, 3) as usize]
}

/// Whether `cid` is the odd channel of a linked pair. The
/// proven classic differences for such a channel are narrow
/// (TOTALCONTROL-OSC-SPEC section 13.3): no page-1 mic gain on
/// its own slot, and no page-2 left phase or autoset; the
/// right-side descriptors (`phaseRight`, `gainRight`) reach
/// the odd partner. Every other classic property still sends.
/// The GUI classic builder follows this same law.
fn linked_odd_suppressed(scene: &Scene, cid: ChannelId) -> bool {
    let index = match cid {
        ChannelId::Input(i) | ChannelId::Playback(i) | ChannelId::Output(i) => i,
    };
    index % 2 == 1 && pair_linked(scene, cid)
}

fn page1_channel(ctx: &mut FbCtx, cid: ChannelId, n: usize) {
    let odd_linked = linked_odd_suppressed(ctx.scene, cid);
    let (gain, _) = channel_volume(ctx, cid);
    let pan = channel_pan(ctx, cid);
    let muted = muted(ctx.scene, cid);
    let soloed = solo_or_pfl(ctx.scene, cid);
    let fader = crate::osc_rme::gain_to_fader(gain);
    ctx.value(format!("/1/volume{n}"), fader);
    ctx.string(format!("/1/volume{n}Val"), rme_db_string(gain));
    ctx.value(format!("/1/pan{n}"), crate::osc_rme::pan_norm(pan));
    ctx.boolean(format!("/1/mute/1/{n}"), muted);
    ctx.boolean(format!("/1/solo/1/{n}"), soloed);
    ctx.boolean(format!("/1/select/1/{n}"), false);
    match cid {
        ChannelId::Input(i) => {
            if let Some(ch) = ctx.scene.inputs.get(i).cloned() {
                // The odd channel of a linked pair: its mic
                // gain does not send on its own bank slot.
                if !odd_linked {
                    if let Some(raw) = ch.gain {
                        let norm = gain_norm(ctx, i, raw);
                        let db = gain_db(i, raw);
                        ctx.value(format!("/1/micgain{n}"), norm);
                        ctx.string(format!("/1/micgain{n}Val"), format!("{db:.1} dB"));
                    }
                }
                ctx.boolean(format!("/1/phantom/1/{n}"), ch.phantom);
            }
        }
        ChannelId::Output(i) => {
            if let Some(ch) = ctx.scene.outputs.get(i).cloned() {
                ctx.boolean(format!("/1/cue/1/{n}"), ch.cue);
            }
        }
        ChannelId::Playback(_) => {}
    }
    let name = scene_name(ctx.scene, cid);
    ctx.string(format!("/1/trackname{n}"), name);
}

fn rme_channel_phase(ctx: &FbCtx, cid: ChannelId, right: bool) -> Option<bool> {
    match cid {
        ChannelId::Input(i) => {
            ctx
                .scene
                .inputs
                .get(if right { i ^ 1 } else { i })
                .map(|c| c.phase)
        }
        ChannelId::Output(i) => {
            ctx
                .scene
                .outputs
                .get(i)
                .map(|c| if right { c.phase_r } else { c.phase_l })
        }
        ChannelId::Playback(_) => None,
    }
}

fn rme_channel_low_cut(ctx: &FbCtx, cid: ChannelId) -> Option<bool> {
    match cid {
        ChannelId::Input(i) => ctx
            .scene
            .inputs
            .get(i)
            .and_then(|c| c.eq)
            .map(|e| e.low_cut_enabled),
        ChannelId::Output(i) => ctx
            .scene
            .outputs
            .get(i)
            .and_then(|c| c.eq)
            .map(|e| e.low_cut_enabled),
        ChannelId::Playback(_) => None,
    }
}

fn rme_channel_eq(
    ctx: &FbCtx,
    cid: ChannelId,
) -> Option<totalcontrol_core::channel::InputEq> {
    match cid {
        ChannelId::Input(i) => ctx.scene.inputs.get(i).and_then(|c| c.eq),
        ChannelId::Output(i) => ctx.scene.outputs.get(i).and_then(|c| c.eq),
        ChannelId::Playback(_) => None,
    }
}

fn rme_eq_type_value(band: usize, ty: EqBandType) -> f32 {
    match (band, ty) {
        (0, EqBandType::LowShelf) => 1.0,
        (0, _) => 0.0,
        (2, EqBandType::HighShelf) => 0.5,
        (2, EqBandType::LowPass) => 1.0,
        (2, _) => 0.0,
        _ => 0.0,
    }
}

fn rme_eq_type_name(band: usize, ty: EqBandType) -> String {
    match (band, ty) {
        (0, EqBandType::LowShelf) => "Low Shelf".into(),
        (2, EqBandType::HighShelf) => "High Shelf".into(),
        (2, EqBandType::LowPass) => "Low Pass".into(),
        _ => "Bell".into(),
    }
}

fn page2_channel(ctx: &mut FbCtx, cid: ChannelId) {
    let (gain, _) = channel_volume(ctx, cid);
    let pan = channel_pan(ctx, cid);
    let muted = muted(ctx.scene, cid);
    let soloed = solo_or_pfl(ctx.scene, cid);
    let phase = rme_channel_phase(ctx, cid, false);
    let phase_right = rme_channel_phase(ctx, cid, true);
    let linked = pair_linked(ctx.scene, cid);
    // The odd channel of a linked pair: its left phase and
    // autoset stay silent (the right-side phaseRight still
    // sends); every other property sends as usual.
    let odd_linked = linked_odd_suppressed(ctx.scene, cid);

    ctx.value("/2/volume".into(), crate::osc_rme::gain_to_fader(gain));
    ctx.string("/2/volumeVal".into(), rme_db_string(gain));
    ctx.value("/2/pan".into(), crate::osc_rme::pan_norm(pan));
    ctx.string("/2/panVal".into(), rme_pan_string(pan));
    ctx.boolean("/2/mute".into(), muted);
    ctx.boolean("/2/solo".into(), soloed);
    if !odd_linked {
        if let Some(phase) = phase {
            ctx.boolean("/2/phase".into(), phase);
        }
    }
    if let Some(phase_right) = phase_right {
        ctx.boolean("/2/phaseRight".into(), phase_right);
    }
    ctx.boolean("/2/stereo".into(), linked);

    let input = match cid {
        ChannelId::Input(i) => ctx.scene.inputs.get(i).cloned(),
        _ => None,
    };
    if let Some(ch) = input {
        if let Some(raw) = ch.gain {
            let norm = gain_norm(ctx, ch.id, raw);
            let db = gain_db(ch.id, raw);
            ctx.value("/2/gain".into(), norm);
            ctx.string("/2/gainVal".into(), format!("{db:.1} dB"));
        }
        if let Some(raw) = ch.gain_right {
            let norm = gain_norm(ctx, ch.id, raw);
            let db = gain_db(ch.id, raw);
            ctx.value("/2/gainRight".into(), norm);
            ctx.string("/2/gainRightVal".into(), format!("{db:.1} dB"));
        }
        ctx.boolean("/2/phantom".into(), ch.phantom);
        ctx.boolean("/2/instrument".into(), ch.instrument);
        ctx.boolean("/2/pad".into(), ch.pad);
        if !odd_linked {
            ctx.boolean("/2/autoset".into(), ch.autoset);
        }
        let level = ch
            .level
            .or_else(|| totalcontrol_core::channel::InputLevel::from_code(ch.ref_level));
        if let Some(level) = level {
            ctx.send(
                "/2/refLevel".into(),
                vec![OscType::Int(level.code() as i32)],
            );
        }
        ctx.boolean("/2/msProc".into(), ch.ms_proc);
        ctx.value("/2/width".into(), ch.width.clamp(0.0, 1.0));
        let send = (1.0 + ch.fx_send_db / 65.0).clamp(0.0, 1.0);
        ctx.value("/2/reverbSend".into(), send);
    }

    if let Some(ch) = match cid {
        ChannelId::Playback(i) => ctx.scene.playbacks.get(i).cloned(),
        _ => None,
    } {
        ctx.boolean("/2/msProc".into(), ch.ms_proc);
        ctx.value("/2/width".into(), ch.width.clamp(0.0, 1.0));
        let send = (1.0 + ch.fx_send_db / 65.0).clamp(0.0, 1.0);
        ctx.value("/2/reverbSend".into(), send);
    }

    if let Some(ch) = match cid {
        ChannelId::Output(i) => ctx.scene.outputs.get(i).cloned(),
        _ => None,
    } {
        let ret = (1.0 + ch.fx_return_db / 65.0).clamp(0.0, 1.0);
        ctx.value("/2/reverbReturn".into(), ret);
        ctx.boolean("/2/cue".into(), ch.cue);
        ctx.boolean("/2/talkbackSel".into(), ch.talkback);
        ctx.boolean("/2/noTrim".into(), ch.no_trim);
        ctx.boolean("/2/loopback".into(), ch.loopback);
        ctx.value("/2/crossFeed".into(), ch.crossfeed as f32 / 5.0);
    }

    let low_cut = rme_channel_low_cut(ctx, cid);
    if let Some(on) = low_cut {
        ctx.boolean("/2/lowcutEnable".into(), on);
    }
    let eq = rme_channel_eq(ctx, cid);
    if let Some(eq) = eq {
        ctx.boolean("/2/lowcutEnable".into(), eq.low_cut_enabled);
        ctx.value(
            "/2/lowcutFreq".into(),
            crate::osc_rme::hz_freq(eq.low_cut_freq_hz as f32, 20.0, 500.0),
        );
        ctx.string(
            "/2/lowcutFreqVal".into(),
            format!("{} Hz", eq.low_cut_freq_hz),
        );
        let grade = ((eq.low_cut_slope_db_oct.saturating_sub(6)) as f32 / 18.0).clamp(0.0, 1.0);
        ctx.value("/2/lowcutGrade".into(), grade);
        ctx.string(
            "/2/lowcutGradeVal".into(),
            format!("{} dB/oct", eq.low_cut_slope_db_oct),
        );
        ctx.boolean("/2/eqEnable".into(), eq.enabled);
        for (band, b) in eq.bands.iter().enumerate() {
            ctx.value(
                format!("/2/eqType{}", band + 1),
                rme_eq_type_value(band, b.band_type),
            );
            ctx.string(
                format!("/2/eqType{}Val", band + 1),
                rme_eq_type_name(band, b.band_type),
            );
            ctx.value(
                format!("/2/eqGain{}", band + 1),
                crate::osc_rme::range_lin01(b.gain_db, -20.0, 20.0),
            );
            ctx.string(
                format!("/2/eqGain{}Val", band + 1),
                format!("{:.1} dB", b.gain_db),
            );
            ctx.value(
                format!("/2/eqFreq{}", band + 1),
                crate::osc_rme::hz_freq(b.freq_hz as f32, 20.0, 20_000.0),
            );
            ctx.string(
                format!("/2/eqFreq{}Val", band + 1),
                format!("{} Hz", b.freq_hz),
            );
            let q = crate::osc_rme::range_lin01(b.q, 0.7, 5.0);
            ctx.value(format!("/2/eqQ{}", band + 1), q);
            ctx.string(
                format!("/2/eqQ{}Val", band + 1),
                format!("{:.1}", b.q),
            );
        }
    }

    let dynamics = match cid {
        ChannelId::Input(i) => ctx.scene.inputs.get(i).and_then(|c| c.dynamics),
        ChannelId::Output(i) => ctx.scene.outputs.get(i).and_then(|c| c.dynamics),
        ChannelId::Playback(_) => None,
    };
    if let Some(d) = dynamics {
        ctx.boolean("/2/compexpEnable".into(), d.on);
        ctx.value("/2/compexpGain".into(), (d.gain_db + 30.0) / 60.0);
        ctx.value("/2/compexpAttack".into(), d.attack_ms as f32 / 200.0);
        ctx.value(
            "/2/compexpRelease".into(),
            ((d.release_ms as f32 - 100.0) / 899.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/compTrsh".into(),
            ((d.comp_threshold_db + 60.0) / 60.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/compRatio".into(),
            ((d.comp_ratio - 1.0) / 9.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/expTrsh".into(),
            ((d.exp_threshold_db + 99.0) / 69.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/expRatio".into(),
            ((d.exp_ratio - 1.0) / 9.0).clamp(0.0, 1.0),
        );
        ctx.boolean("/2/alevEnable".into(), d.auto_level);
        ctx.value(
            "/2/alevMaxgain".into(),
            (d.auto_max_gain_db / 18.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/alevHeadroom".into(),
            ((d.auto_headroom_db - 3.0) / 9.0).clamp(0.0, 1.0),
        );
        ctx.value(
            "/2/alevRisetime".into(),
            ((d.auto_rise_s - 0.1) / 9.8).clamp(0.0, 1.0),
        );
    }
    let name = scene_name(ctx.scene, cid);
    ctx.string("/2/trackname".into(), name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_string_is_centre_or_zero_padded() {
        assert_eq!(rme_pan_string(0), "C");
        assert_eq!(rme_pan_string(-1), "L01");
        assert_eq!(rme_pan_string(-100), "L100");
        assert_eq!(rme_pan_string(1), "R01");
        assert_eq!(rme_pan_string(100), "R100");
    }

    fn ctx_out(scene: &Scene, rme: &RmeState) -> Vec<(String, OscType)> {
        let mut ctx = FbCtx {
            scene,
            rme,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page2_channel(&mut ctx, ChannelId::Input(rme.channel));
        ctx.out
            .iter()
            .filter_map(|p| match p {
                OscPacket::Message(m) => m.args.first().map(|a| (m.addr.clone(), a.clone())),
                _ => None,
            })
            .collect()
    }

    fn ctx_page1(scene: &Scene, rme: &RmeState, cid: ChannelId, n: usize) -> Vec<String> {
        let mut ctx = FbCtx {
            scene,
            rme,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page1_channel(&mut ctx, cid, n);
        ctx.out
            .iter()
            .filter_map(|p| match p {
                OscPacket::Message(m) => Some(m.addr.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn page1_suppresses_only_micgain_on_the_linked_odd_channel() {
        // Input 1 is the odd side of a linked pair: mic gain
        // alone stays silent on its own slot; volume, phantom
        // and trackname still send (the narrow classic law,
        // TOTALCONTROL-OSC-SPEC section 13.3).
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.inputs[1].gain = Some(10);
        let rme = RmeState::default();
        let addrs = ctx_page1(&scene, &rme, ChannelId::Input(1), 2);
        assert!(!addrs.iter().any(|a| a == "/1/micgain2"), "{addrs:?}");
        assert!(addrs.iter().any(|a| a == "/1/volume2"), "{addrs:?}");
        assert!(addrs.iter().any(|a| a == "/1/trackname2"), "{addrs:?}");
        assert!(addrs.iter().any(|a| a == "/1/phantom/1/2"), "{addrs:?}");
        // The even side sends the full set.
        let addrs = ctx_page1(&scene, &rme, ChannelId::Input(0), 1);
        assert!(addrs.iter().any(|a| a == "/1/volume1"), "{addrs:?}");
        assert!(addrs.iter().any(|a| a == "/1/trackname1"), "{addrs:?}");
    }

    #[test]
    fn page2_suppresses_left_properties_on_the_linked_odd_channel() {
        // Input 1 is the odd side of a linked pair: left phase
        // and autoset stay silent; the right-side gain still
        // sends from the pair entry.
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.inputs[1].gain = Some(10);
        let rme = RmeState {
            channel: 1,
            gain_max_34: 24,
            ..RmeState::default()
        };
        let out = ctx_out(&scene, &rme);
        let has = |addr: &str| out.iter().any(|(a, _)| a == addr);
        assert!(has("/2/gain"), "{out:?}");
        assert!(!has("/2/phase"), "{out:?}");
        assert!(!has("/2/autoset"), "{out:?}");
        assert!(has("/2/volume"), "{out:?}");
        assert!(has("/2/phantom"), "{out:?}");
        assert!(has("/2/stereo"), "{out:?}");
        assert!(has("/2/trackname"), "{out:?}");
    }

    #[test]
    fn solo_stem_carries_pfl_under_pfl_mode_on_input() {
        // Under PFL mode the classic solo stem reads the Pfl
        // cell on input/playback; with PFL mode off it reads
        // Solo.
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.inputs[0].pfl = true;
        scene.inputs[0].solo = false;
        let rme = RmeState::default();
        let solo_value = |scene: &Scene| {
            let out = ctx_out(scene, &rme);
            out.iter()
                .find(|(a, _)| a == "/2/solo")
                .map(|(_, v)| v.clone())
        };
        assert_eq!(solo_value(&scene), Some(OscType::Float(0.0)));
        scene.settings.pfl_mode = true;
        assert_eq!(solo_value(&scene), Some(OscType::Float(1.0)));
    }

    #[test]
    fn page1_sends_main_ext_in() {
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.settings.external_input = true;
        let rme = RmeState::default();
        let mut ctx = FbCtx {
            scene: &scene,
            rme: &rme,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page1(&mut ctx);
        let found = ctx.out.iter().any(|p| match p {
            OscPacket::Message(m) => {
                m.addr == "/1/mainExtIn" && m.args.first() == Some(&OscType::Float(1.0))
            }
            _ => false,
        });
        assert!(found, "mainExtIn feedback sent");
    }

    #[test]
    fn page2_sends_crossfeed_normalized_by_five() {
        // Classic descriptor scale 7 over the 0..5 crossfeed
        // range: wire value is code / 5.
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.outputs[0].crossfeed = 5;
        let rme = RmeState::default();
        let mut ctx = FbCtx {
            scene: &scene,
            rme: &rme,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page2_channel(&mut ctx, ChannelId::Output(0));
        let found = ctx.out.iter().any(|p| match p {
            OscPacket::Message(m) => {
                m.addr == "/2/crossFeed" && m.args.first() == Some(&OscType::Float(1.0))
            }
            _ => false,
        });
        assert!(found, "crossFeed feedback sent");
    }

    #[test]
    fn page4_sends_room_eq_over_template_ranges() {
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        let out = &mut scene.outputs[0];
        out.name = "Main".into();
        out.delay_ms = 21.25;
        out.gain_value = -24.0;
        out.roomeq = Some(totalcontrol_core::channel::RoomEq {
            enabled: true,
            bands: [
                totalcontrol_core::channel::RoomEqBand {
                    gain_db: 20.0,
                    freq_hz: 20000,
                    q: 9.9,
                    type_code: Some(2),
                },
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
                totalcontrol_core::channel::RoomEqBand::default(),
            ],
        });
        let rme = RmeState::default();
        let mut ctx = FbCtx {
            scene: &scene,
            rme: &rme,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page4(&mut ctx);
        let get = |addr: &str| {
            ctx.out.iter().find_map(|p| match p {
                OscPacket::Message(m) if m.addr == addr => m.args.first().cloned(),
                _ => None,
            })
        };
        assert_eq!(get("/4/reqEnable"), Some(OscType::Float(1.0)));
        assert_eq!(get("/4/reqDelay"), Some(OscType::Float(0.5)));
        assert!(matches!(get("/4/reqDelayVal"), Some(OscType::String(s)) if s == "21.25 ms"));
        // Calibration range: -24 dB is the bottom.
        assert_eq!(get("/4/reqVolumeCorr"), Some(OscType::Float(0.0)));
        assert_eq!(get("/4/reqGain1"), Some(OscType::Float(1.0)));
        assert_eq!(get("/4/reqFreq1"), Some(OscType::Float(1.0)));
        assert_eq!(get("/4/reqQ1"), Some(OscType::Float(1.0)));
        assert!(matches!(get("/4/reqType1Val"), Some(OscType::String(s)) if s == "High Pass"));
        assert!(matches!(get("/4/trackname"), Some(OscType::String(s)) if s == "Main"));
        assert_eq!(get("/4/leftChannel"), Some(OscType::Float(1.0)));
        // Right-only shows the odd partner.
        let rme_right = RmeState {
            right_active: true,
            left_active: false,
            ..RmeState::default()
        };
        let mut ctx = FbCtx {
            scene: &scene,
            rme: &rme_right,
            reverb_fifteen: true,
            talkback_on: false,
            meters_in: &[],
            meters_pb: &[],
            meters_out: &[],
            hidden: &[],
            out: Vec::new(),
        };
        page4(&mut ctx);
        let gain1 = ctx.out.iter().find_map(|p| match p {
            OscPacket::Message(m) if m.addr == "/4/reqGain1" => m.args.first().cloned(),
            _ => None,
        });
        // Output 1 carries no RoomEQ block: zero defaults.
        assert_eq!(gain1, Some(OscType::Float(0.5)));
    }

    #[test]
    fn gain_right_serves_the_right_value_at_the_pairs_scale() {
        // Pair starting at input 2 (IN 3/4): raw steps are half-dB, so
        // raw 30 on the right preamp serves 15.0 dB, not the left
        // channel's 90 dB norm or its raw value.
        let mut scene =
            totalcontrol_link::project::records_to_scene("Fireface UCX", &[]);
        scene.inputs[2].gain = Some(20);
        scene.inputs[2].gain_right = Some(30);
        let rme = RmeState {
            channel: 2,
            gain_max_34: 24,
            ..RmeState::default()
        };
        let out = ctx_out(&scene, &rme);
        let gain_right = out
            .iter()
            .find(|(addr, _)| addr == "/2/gainRightVal")
            .expect("/2/gainRightVal sent");
        assert!(matches!(&gain_right.1, OscType::String(s) if s == "15.0 dB"));
        let gain = out
            .iter()
            .find(|(addr, _)| addr == "/2/gainVal")
            .expect("/2/gainVal sent");
        assert!(matches!(&gain.1, OscType::String(s) if s == "10.0 dB"));
    }
}

