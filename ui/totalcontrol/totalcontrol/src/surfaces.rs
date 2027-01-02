//! OSC and MIDI surface hosting in TCS (slice 6, H19).
//!
//! One manager thread owns the OSC worker lifecycle and the MIDI
//! controller instances.  Workers translate their input to records
//! and actions through the same apply path as every other client
//! (origin-tagged in the change journal), and feedback is built
//! from the projected scene plus the backend meter words.
//! Configuration comes from the TCS settings `osc`, `midi`, and
//! `arc` pages; the manager polls the shared settings document and
//! respawns workers when it changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use totalcontrol_core::channel::{EqBandType, InputEq, RoomEq};
use totalcontrol_core::profile::ProfileId;
use totalcontrol_core::{ChannelId, Dynamics, Echo, Reverb, Scene};
use totalcontrol_link::payload::{block3_record, cell_record, channel_record, fader_record};
use totalcontrol_link::Recorder;

use crate::backend::Backend;
use crate::controllers::engine::{DispatchCtx, FeedbackCtx, InstanceState};
use crate::host_settings::{ControllerSettings, ControllerValue, is_device_key};
use crate::link::{broadcast, EngineShared, Writers};
use crate::meter;
use crate::osc::{OscConfig, OscDialect, OscHandle};
use crate::osc_global::{Bus as GBus, ChannelControl, ControlRoomControl, EqControl, FxControl, GlobalCommand, LowCutControl, MixControl, SendControl};
use crate::osc_rme::{Bus as RBus, RmeState};
use crate::remote_session::{OriginTag, RemoteSessions};
use crate::surface_msg::{self, SurfaceState};
use crate::tcs_settings::Settings as TcsSettings;

type SharedBackend = Arc<Mutex<Box<dyn Backend>>>;
type SharedRemote = Arc<Mutex<RemoteSessions>>;

#[derive(Clone, PartialEq)]
struct OscCfg {
    enabled: bool,
    dialect: OscDialect,
    recv_port: u16,
    send_port: u16,
    send_host: IpAddr,
    show_log: bool,
}

#[derive(Clone, PartialEq)]
struct ArcCfg {
    enabled: bool,
    device_key: String,
    options: BTreeMap<String, ControllerValue>,
}

fn extra<'a>(settings: &'a TcsSettings, key: &str) -> serde_json::Value {
    settings.extra.get(key).cloned().unwrap_or(serde_json::Value::Null)
}

fn read_osc_cfg(settings: &TcsSettings) -> OscCfg {
    OscCfg {
        enabled: extra(settings, "osc_enabled").as_bool().unwrap_or(false),
        dialect: if extra(settings, "osc_mode").as_str() == Some("global") {
            OscDialect::Global
        } else {
            OscDialect::Classic
        },
        recv_port: extra(settings, "osc_recv_port").as_u64().unwrap_or(7001) as u16,
        send_port: extra(settings, "osc_send_port").as_u64().unwrap_or(9001) as u16,
        send_host: extra(settings, "osc_send_host")
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        show_log: extra(settings, "osc_show_log").as_bool().unwrap_or(false),
    }
}

fn read_midi_cfg(settings: &TcsSettings) -> ControllerSettings {
    extra(settings, "midi")
        .as_object()
        .map(|_| {
            serde_json::from_value::<ControllerSettings>(extra(settings, "midi"))
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

/// The served unit's stored ARC assignments as an executor
/// configuration, for the host-USB ARC USB surface.  Falls back to
/// the offline assignments (empty unit key) while no unit's own
/// assignments exist, mirroring the settings page values.
fn arc_served_unit_key(backend: &SharedBackend) -> String {
    let guard = backend.lock().unwrap();
    guard
        .audio_snapshot()
        .map(|snap| {
            let model = snap.get("model").and_then(|v| v.as_str()).unwrap_or("");
            let serial = snap.get("serial").and_then(|v| v.as_str());
            totalcontrol_core::workspace::unit_key(model, serial)
        })
        .unwrap_or_default()
}

fn read_arc_assignments(
    settings: &TcsSettings,
    unit_key: &str,
) -> totalcontrol_core::program_keys::ProgramKeysConfig {
    let stored = settings
        .extra
        .get("arc_by_unit")
        .and_then(|by_unit| by_unit.get(&unit_key).or_else(|| by_unit.get("")))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    totalcontrol_core::menu::arc_assignments_from_values(&stored)
}

fn read_arc_cfg(settings: &TcsSettings) -> ArcCfg {
    let arc = extra(settings, "arc");
    let options = arc
        .get("options")
        .and_then(|v| serde_json::from_value::<BTreeMap<String, ControllerValue>>(v.clone()).ok())
        .unwrap_or_default();
    ArcCfg {
        enabled: arc.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
        device_key: arc.get("device_key").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        options,
    }
}

/// Project the served state to the typed model plus meter words and
/// the state sequence, under one backend lock. The last element is
/// the served unit's firmware version word (`None` wraps the lock
/// guard's default backend), read for the Global capability mask.
fn project_scene(
    backend: &SharedBackend,
) -> (Scene, [u32; meter::SLOTS], u64, String, Option<u32>) {
    let guard = backend.lock().unwrap();
    let version = guard.firmware_version();
    let blob = guard.blob();
    let records = totalcontrol_link::record::decode_records(&blob);
    let mut seq = 0u64;
    for (k, v) in &records {
        if *k == totalcontrol_link::record::SEQUENCE_KEY {
            seq = totalcontrol_link::record::value_f32(v) as u64;
        }
    }
    let model = guard
        .audio_snapshot()
        .and_then(|s| s.get("model").and_then(|v| v.as_str()).map(str::to_string))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "Fireface UCX".into());
    let scene = totalcontrol_link::project::records_to_scene(&model, &records);
    let mut guard = guard;
    let words = guard.meters();
    drop(guard);
    (scene, words, seq, model, version)
}

fn meter_levels(scene: &Scene, words: &[u32; meter::SLOTS]) -> ([f32; 18], [f32; 18], [f32; 18]) {
    let lin = |w: u32| -> f32 {
        let db = meter::rms_db(w);
        if db <= -200.0 {
            0.0
        } else {
            10f32.powf(db / 20.0)
        }
    };
    let trimf = |db: f32| 10f32.powf(db.clamp(-65.0, 0.0) / 20.0);
    let mut inp = [0.0f32; 18];
    let mut pb = [0.0f32; 18];
    let mut out = [0.0f32; 18];
    for i in 0..18 {
        inp[i] = lin(words[i]) * trimf(scene.inputs.get(i).map(|c| c.trim).unwrap_or(0.0));
        pb[i] = lin(words[20 + i])
            * trimf(scene.playbacks.get(i).map(|c| c.trim).unwrap_or(0.0));
        out[i] = lin(words[40 + i]);
    }
    (inp, pb, out)
}

fn apply_records(
    backend: &SharedBackend,
    remote: &SharedRemote,
    tag: OriginTag,
    records: Vec<totalcontrol_link::record::Record>,
) {
    if records.is_empty() {
        return;
    }
    let (changed, direct) = {
        let mut guard = backend.lock().unwrap();
        guard.journal_begin_windowed();
        let direct: Vec<_> = records.iter().map(|(k, _)| guard.resolve(*k)).collect();
        (guard.apply_client(&records), direct)
    };
    remote.lock().unwrap().record_apply_tagged(&changed, tag, &direct);
}

fn apply_recorder_actions(
    backend: &SharedBackend,
    remote: &SharedRemote,
    tag: OriginTag,
    engine: &EngineShared,
    actions: Vec<totalcontrol_link::RecorderAction>,
) {
    for action in actions {
        match action {
            totalcontrol_link::RecorderAction::AudioSetting(change) => {
                let mut guard = backend.lock().unwrap();
                let before: std::collections::BTreeMap<
                    totalcontrol_link::record::Key,
                    totalcontrol_link::record::Value,
                > = totalcontrol_link::record::decode_records(&guard.blob())
                    .into_iter()
                    .collect();
                if guard.apply_audio(&change).is_ok() {
                    let after: std::collections::BTreeMap<
                        totalcontrol_link::record::Key,
                        totalcontrol_link::record::Value,
                    > = totalcontrol_link::record::decode_records(&guard.blob())
                        .into_iter()
                        .collect();
                    let changed: Vec<totalcontrol_link::record::Record> = after
                        .iter()
                        .filter(|(k, v)| before.get(*k) != Some(*v))
                        .map(|(k, v)| (*k, *v))
                        .collect();
                    drop(guard);
                    remote.lock().unwrap().record_apply_tagged(&changed, tag, &[]);
                }
            }
            totalcontrol_link::RecorderAction::RecallAmount { db } => {
                // Bind in a short scope so the backend guard drops
                // before remote.lock(): an if-let scrutinee guard
                // would hold backend across the remote lock.
                let result = {
                    backend.lock().unwrap().set_recall_amount(db)
                };
                if let Ok(changed) = result {
                    remote.lock().unwrap().record_apply_tagged(&changed, tag, &[]);
                }
            }
            totalcontrol_link::RecorderAction::Trim { block, index, db } => {
                let result = {
                    backend.lock().unwrap().set_trim_value(block, index, db)
                };
                if let Ok(changed) = result {
                    remote.lock().unwrap().record_apply_tagged(&changed, tag, &[]);
                }
            }
            totalcontrol_link::RecorderAction::Scene(scene) => {
                let records = totalcontrol_link::unproject::scene_to_records(&scene);
                let blob = totalcontrol_link::record::encode_records(&records);
                let result = {
                    backend.lock().unwrap().load_live_state(&blob)
                };
                if let Ok(changed) = result {
                    remote.lock().unwrap().record_apply_tagged(&changed, tag, &[]);
                }
            }
            totalcontrol_link::RecorderAction::ResetCode(code) => {
                let request = totalcontrol_link::ActionRequest {
                    request_id: 0,
                    name: "reset_mix".into(),
                    params: serde_json::json!({ "code": code }),
                };
                let _ = crate::link::dispatch_action(
                    &request,
                    backend,
                    remote,
                    tag,
                    engine,
                    &no_switch(),
                );
            }
        }
    }
}

/// Surfaces never switch the served unit. That operation belongs to
/// TC clients and the settings socket.
fn no_switch() -> crate::settings::SwitchFn {
    std::sync::Arc::new(|_, _| Err("unit switch is not available on this surface".into()))
}

fn apply_translated(
    backend: &SharedBackend,
    remote: &SharedRemote,
    tag: OriginTag,
    engine: &EngineShared,
    scene: &Scene,
    model: &str,
    messages: Vec<crate::surface_msg::Message>,
    surf: &mut SurfaceState,
    submix: usize,
) {
    if messages.is_empty() {
        return;
    }
    let mut rec = Recorder::new(model);
    let mut actions: Vec<(String, serde_json::Value)> = Vec::new();
    for msg in &messages {
        actions.extend(crate::surface_msg::translate(msg, scene, &mut rec, surf, submix));
    }
    let records = std::mem::take(&mut rec.records);
    apply_records(backend, remote, tag, records);
    let rec_actions = std::mem::take(&mut rec.actions);
    apply_recorder_actions(backend, remote, tag, engine, rec_actions);
    for (name, params) in actions {
        let request = totalcontrol_link::ActionRequest { request_id: 0, name, params };
        let _ = crate::link::dispatch_action(
            &request,
            backend,
            remote,
            tag,
            engine,
            &no_switch(),
        );
    }
}

// ---------------------------------------------------------------------
// Global OSC inbound translation (direct to records).

fn gbus_block(bus: GBus) -> u8 {
    match bus {
        GBus::Input => 0,
        GBus::Playback => 1,
        GBus::Output => 2,
    }
}

fn global_channel_records(
    bus: GBus,
    channel: usize,
    control: &ChannelControl,
    scene: &Scene,
    submix: usize,
    rec: &mut Recorder,
) {
    let block = gbus_block(bus);
    let ch = channel as u8;
    let rec1 = |rec: &mut Recorder, prop: u16, v: f32| {
        rec.records.push(channel_record(block, ch, prop, v));
    };
    match control {
        ChannelControl::Mute(on) => rec1(rec, 0x0002, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Stereo(on) => rec1(rec, 0x0000, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Record(on) => rec1(rec, 0x000f, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Name(name) => {
            let mut buf = [0u8; 16];
            for (i, b) in name.bytes().take(16).enumerate() {
                buf[i] = b;
            }
            for chunk in 0..4 {
                let mut v = [0u8; 4];
                v.copy_from_slice(&buf[chunk * 4..chunk * 4 + 4]);
                rec.records.push(channel_record(
                    block,
                    ch,
                    0x0001 + ((chunk as u16) << 8),
                    f32::from_le_bytes(v),
                ));
            }
        }
        ChannelControl::PlayChannel(_) | ChannelControl::Color(_) => {}
        ChannelControl::MsProc(on) => rec1(rec, 0x0008, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Phase(on) => rec1(rec, 0x0007, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Width(w) => rec1(rec, 0x0009, *w),
        ChannelControl::Pfl(on) => rec1(rec, 0x000a, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Gain(db) => {
            let step = if channel < 2 { db.round() } else { (db * 2.0).round() };
            rec1(rec, 0x0005, step);
        }
        ChannelControl::RefLevel(code) => rec1(rec, 0x0004, *code as f32),
        ChannelControl::Phantom(on) => rec1(rec, 0x000d, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Instrument(on) => rec1(rec, 0x000e, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Pad(on) => rec1(rec, 0x0014, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Autoset(on) => rec1(rec, 0x0010, if *on { 1.0 } else { 0.0 }),
        ChannelControl::Volume(db) => match bus {
            GBus::Output => rec.records.push(fader_record(ch, 0, *db)),
            _ => rec
                .records
                .push(cell_record(submix as u8, ch, bus == GBus::Playback, 0, *db)),
        },
        ChannelControl::VolumeLin(lin) => {
            let db = if *lin <= 0.0 { -300.0 } else { 20.0 * lin.log10() };
            match bus {
                GBus::Output => rec.records.push(fader_record(ch, 0, db)),
                _ => rec
                    .records
                    .push(cell_record(submix as u8, ch, bus == GBus::Playback, 0, db)),
            }
        }
        // Global OSC balpan is -1..+1 on the wire (TMFX decode); the
        // cell/fader records carry the same -1..+1 float.
        ChannelControl::Balance(v) => match bus {
            GBus::Output => rec.records.push(fader_record(ch, 1, *v)),
            _ => rec.records.push(cell_record(
                submix as u8,
                ch,
                bus == GBus::Playback,
                1,
                *v,
            )),
        },
        ChannelControl::FxSend(db) => {
            rec1(rec, 0x000b, if *db <= -65.0 { -300.0 } else { *db })
        }
        ChannelControl::FxReturn(db) => rec1(rec, 0x0003, *db),
        ChannelControl::Crossfeed(_) | ChannelControl::Delay(_) => {}
        ChannelControl::Loopback(on) => rec1(rec, 0x000c, if *on { 1.0 } else { 0.0 }),
        ChannelControl::TalkbackSel(on) => {
            let v = if *on {
                scene.settings.talk_channel.map(|c| c as f32).unwrap_or(0.0)
            } else {
                -1.0
            };
            rec1(rec, 0x0011, v);
        }
        ChannelControl::LowCut(lc) => match lc {
            LowCutControl::Enable(on) => rec1(rec, 0x0015, if *on { 1.0 } else { 0.0 }),
            LowCutControl::Freq(hz) => rec1(rec, 0x0018, *hz),
            LowCutControl::Slope(v) => {
                let idx = if *v >= 6.0 { (*v / 6.0 - 1.0).round() } else { *v };
                rec1(rec, 0x0017, idx);
            }
            LowCutControl::LoadPreset => {}
        },
        ChannelControl::Eq(eq) => eq_records(rec, block, ch, eq),
        ChannelControl::Dynamics(d) => dyn_records(rec, block, ch, d),
        ChannelControl::AutoLevel(a) => match a {
            crate::osc_global::AutoLevelControl::Enable(on) => {
                rec1(rec, 0x0024, if *on { 1.0 } else { 0.0 })
            }
            crate::osc_global::AutoLevelControl::MaxGain(v) => rec1(rec, 0x0026, *v),
            crate::osc_global::AutoLevelControl::Headroom(v) => rec1(rec, 0x0027, *v),
            crate::osc_global::AutoLevelControl::RiseTime(v) => rec1(rec, 0x0028, *v),
            crate::osc_global::AutoLevelControl::LoadPreset => {}
        },
        ChannelControl::RoomEq(eq) => {
            if bus == GBus::Output {
                roomeq_records(rec, ch, eq);
            }
        }
    }
}

/// Global RoomEQ inbound: the output-block properties reuse the
/// output-DSP field numbers (`0x35` enable, bands `0x37..=0x51`
/// as freq/Q/gain triples, types `0x52`/`0x53`/`0x54` on bands
/// 1, 8 and 9), in model units.  Wire band numbers are 1..9.
fn roomeq_records(rec: &mut Recorder, ch: u8, eq: &EqControl) {
    let push = |rec: &mut Recorder, prop: u16, v: f32| {
        rec.records.push(channel_record(2, ch, prop, v));
    };
    match eq {
        EqControl::Enable(on) => push(rec, 0x0035, if *on { 1.0 } else { 0.0 }),
        EqControl::BandGain { band, db } => {
            let i = band.saturating_sub(1).min(8) as u16;
            push(rec, 0x0039 + i * 3, *db);
        }
        EqControl::BandFreq { band, hz } => {
            let i = band.saturating_sub(1).min(8) as u16;
            push(rec, 0x0037 + i * 3, *hz);
        }
        EqControl::BandQ { band, q } => {
            let i = band.saturating_sub(1).min(8) as u16;
            push(rec, 0x0038 + i * 3, *q);
        }
        EqControl::BandType { band, kind } => {
            let p = match band {
                1 => Some(0x0052),
                8 => Some(0x0053),
                9 => Some(0x0054),
                _ => None,
            };
            if let Some(p) = p {
                push(rec, p, *kind as f32);
            }
        }
        EqControl::LoadPreset => {}
    }
}

fn eq_records(rec: &mut Recorder, block: u8, ch: u8, eq: &EqControl) {
    match eq {
        EqControl::Enable(on) => {
            rec.records.push(channel_record(block, ch, 0x0016, if *on { 1.0 } else { 0.0 }))
        }
        // Wire band numbers are 1..3; the property arrays are 0-based.
        EqControl::BandGain { band, db } => {
            let p = [0x001bu16, 0x001e, 0x0021][band.saturating_sub(1).min(2)];
            rec.records.push(channel_record(block, ch, p, *db));
        }
        EqControl::BandFreq { band, hz } => {
            let p = [0x0019u16, 0x001c, 0x001f][band.saturating_sub(1).min(2)];
            rec.records.push(channel_record(block, ch, p, *hz));
        }
        EqControl::BandQ { band, q } => {
            let p = [0x001au16, 0x001d, 0x0020][band.saturating_sub(1).min(2)];
            rec.records.push(channel_record(block, ch, p, *q));
        }
        EqControl::BandType { band, kind } => {
            // Band 2 is always Bell and has no type property.  Band 1
            // owns 0x0022, band 3 owns 0x0023.
            let p = match band {
                1 => Some(0x0022),
                3 => Some(0x0023),
                _ => None,
            };
            if let Some(p) = p {
                rec.records.push(channel_record(block, ch, p, *kind as f32));
            }
        }
        EqControl::LoadPreset => {}
    }
}

fn dyn_records(rec: &mut Recorder, block: u8, ch: u8, d: &crate::osc_global::DynamicsControl) {
    use crate::osc_global::DynamicsControl as D;
    let push = |rec: &mut Recorder, p: u16, v: f32| {
        rec.records.push(channel_record(block, ch, p, v));
    };
    match d {
        D::Enable(on) => push(rec, 0x0025, if *on { 1.0 } else { 0.0 }),
        D::Gain(v) => push(rec, 0x0029, *v),
        D::Attack(v) => push(rec, 0x002a, *v),
        D::Release(v) => push(rec, 0x002b, *v),
        D::CompThreshold(v) => push(rec, 0x002c, *v),
        D::CompRatio(v) => push(rec, 0x002d, *v),
        D::ExpThreshold(v) => push(rec, 0x002e, *v),
        D::ExpRatio(v) => push(rec, 0x002f, *v),
        D::LoadPreset => {}
    }
}

fn translate_global(
    cmd: &GlobalCommand,
    scene: &Scene,
    rec: &mut Recorder,
    actions: &mut Vec<(String, serde_json::Value)>,
    submix: &mut usize,
    last_snapshot_slot: &mut usize,
) {
    match cmd {
        GlobalCommand::Channel { bus, channel, control } => {
            global_channel_records(*bus, *channel, control, scene, *submix, rec)
        }
        GlobalCommand::Mix { source, channel, submix: dest, control } => {
            // The wire submix is one zero-based output channel, side
            // included (TMFX decode: token dest = dst + 2).  A display
            // channel is its own physical destination block.
            *submix = *dest;
            let block = *dest as u8;
            let pb = *source == GBus::Playback;
            match control {
                MixControl::Fader(db) => {
                    rec.records.push(cell_record(block, *channel as u8, pb, 0, *db))
                }
                MixControl::FaderLin(lin) => {
                    let db = if *lin <= 0.0 { -300.0 } else { 20.0 * lin.log10() };
                    rec.records.push(cell_record(block, *channel as u8, pb, 0, db));
                }
                MixControl::Balance(v) => {
                    rec.records.push(cell_record(block, *channel as u8, pb, 1, *v))
                }
                MixControl::Solo(on) => {
                    rec.records.push(cell_record(
                        block,
                        *channel as u8,
                        pb,
                        2,
                        if *on { 64.0 } else { 0.0 },
                    ));
                    // An even-channel write still solos the whole linked
                    // pair; an odd-channel write addresses its own split
                    // cell only.
                    if block % 2 == 0 {
                        rec.records.push(cell_record(
                            block + 1,
                            *channel as u8,
                            pb,
                            2,
                            if *on { 64.0 } else { 0.0 },
                        ));
                    }
                }
                MixControl::GroupFlags(_) => {}
            }
        }
        GlobalCommand::ControlRoom(cr) => match cr {
            ControlRoomControl::MainOut(pair) => {
                rec.records.push(block3_record(0x0011, (*pair * 2) as f32))
            }
            ControlRoomControl::MainOutB(pair) => {
                rec.records.push(block3_record(0x0012, (*pair * 2) as f32))
            }
            ControlRoomControl::Phones { slot, channel } => {
                rec.records.push(block3_record(0x0013 + *slot as u16, *channel as f32))
            }
            ControlRoomControl::MainMono(on) => {
                rec.records.push(block3_record(0x0022, if *on { 1.0 } else { 0.0 }))
            }
            ControlRoomControl::DimReduction(db) => rec.records.push(block3_record(0x001b, *db)),
            ControlRoomControl::Dim(on) => {
                rec.records.push(block3_record(0x001a, if *on { 1.0 } else { 0.0 }));
                rec.records.push(block3_record(0x001b, scene.settings.dim_amount_db));
            }
            ControlRoomControl::RecallVolume(db) => rec.records.push(block3_record(0x001f, *db)),
            // Recall sets the configured recall level (and turns Dim off
            // inside the device op); it is not a Dim-off restore.
            ControlRoomControl::Recall => {
                rec.records.push(block3_record(0x001f, scene.settings.recall_db))
            }
            ControlRoomControl::TalkChannel(ch) => {
                rec.records.push(block3_record(0x0028, *ch as f32))
            }
            ControlRoomControl::Talkback(on) => {
                rec.records.push(block3_record(0x0027, if *on { 1.0 } else { 0.0 }))
            }
            ControlRoomControl::CueChannel(target) => {
                // Activate through the block-3 cue record (0x0018 via the
                // Recorder), not the per-output PFL leaf alone: the leaf
                // only stores the flag server-side and never engages cue.
                use totalcontrol_core::RmeDevice as _;
                match target {
                    Some(channel) => {
                        if let Some(out) = scene.outputs.get(*channel) {
                            let _ = rec.set_cue(out.id, true);
                        }
                    }
                    None => {
                        if let Some(out) = scene.outputs.iter().find(|o| o.cue) {
                            let _ = rec.set_cue(out.id, false);
                        }
                    }
                }
            }
            ControlRoomControl::ExternalIn(on) => {
                rec.records.push(block3_record(0x0024, if *on { 1.0 } else { 0.0 }))
            }
            // The wire carries a channel number; the record and the
            // device carry the source pair.
            ControlRoomControl::ExtInChannel(ch) => {
                rec.records.push(block3_record(0x0025, (ch / 2) as f32))
            }
            ControlRoomControl::ExtInGain(db) => rec.records.push(block3_record(0x0026, *db)),
            ControlRoomControl::LinkAB(on) => {
                rec.records.push(block3_record(0x0010, if *on { 1.0 } else { 0.0 }))
            }
            ControlRoomControl::SpeakerB(on) => {
                rec.records.push(block3_record(0x0017, if *on { 1.0 } else { 0.0 }))
            }
            ControlRoomControl::MuteFx(on) => {
                rec.records.push(block3_record(0x0020, if *on { 1.0 } else { 0.0 }))
            }
        },
        GlobalCommand::Reverb(fx) => fx_records(rec, false, fx),
        GlobalCommand::Echo(fx) => fx_records(rec, true, fx),
        GlobalCommand::MuteGroup { group, on } => actions.push((
            "group_link".into(),
            serde_json::json!({ "kind": "mute", "slot": group - 1, "on": on }),
        )),
        GlobalCommand::SoloGroup { group, on } => actions.push((
            "group_link".into(),
            serde_json::json!({ "kind": "solo", "slot": group - 1, "on": on }),
        )),
        GlobalCommand::FaderGroup { group, on } => actions.push((
            "group_link".into(),
            serde_json::json!({ "kind": "fader", "slot": group - 1, "on": on }),
        )),
        GlobalCommand::GlobalMute(on) => {
            // The Mute Global master is block-3 flag 0x0001.  The backend
            // suspends or re-applies the automatic mute set; a per-channel
            // fan-out here would bypass the master and never sync its flag.
            rec.records.push(block3_record(0x0001, if *on { 1.0 } else { 0.0 }))
        }
        GlobalCommand::GlobalSolo(on) => {
            rec.records.push(block3_record(0x0002, if *on { 1.0 } else { 0.0 }))
        }
        GlobalCommand::Undo => actions.push(("undo".into(), serde_json::json!({}))),
        GlobalCommand::Redo => actions.push(("redo".into(), serde_json::json!({}))),
        GlobalCommand::SnapshotLoad { number, .. } => {
            *last_snapshot_slot = number.saturating_sub(1);
            actions.push((
                "snapshot_recall".into(),
                serde_json::json!({ "slot": number.saturating_sub(1) }),
            ));
        }
        GlobalCommand::SnapshotSave => actions.push((
            "snapshot_store".into(),
            serde_json::json!({ "slot": *last_snapshot_slot }),
        )),
        GlobalCommand::LayoutLoad(n) => actions.push((
            "layout_recall".into(),
            serde_json::json!({ "slot": n.saturating_sub(1) }),
        )),
        // /sendsubmix selects the session submix: channel volume and
        // balpan on the input/playback buses address that submix.
        GlobalCommand::Send(SendControl::SendSubmix { submix: dest, .. }) => {
            *submix = *dest;
        }
        GlobalCommand::Durec(_)
        | GlobalCommand::ShowWindow(_)
        | GlobalCommand::Send(_)
        | GlobalCommand::Level { .. }
        | GlobalCommand::Status(_) => {}
    }
}

fn fx_records(rec: &mut Recorder, echo: bool, fx: &FxControl) {
    let base: u16 = if echo { 0x003a } else { 0x002c };
    let p = |rec: &mut Recorder, off: u16, v: f32| rec.records.push(block3_record(base + off, v));
    match fx {
        FxControl::Enable(on) => p(rec, 0, if *on { 1.0 } else { 0.0 }),
        FxControl::Type(v) => p(rec, 1, *v as f32),
        FxControl::Predelay(v) => p(rec, 2, *v),
        FxControl::LowCut(v) => p(rec, 3, *v),
        FxControl::HighCut(v) => p(rec, 4, *v),
        FxControl::RoomScale(v) => p(rec, 8, *v),
        FxControl::Attack(v) => p(rec, 5, *v),
        FxControl::Hold(v) => p(rec, 6, *v),
        FxControl::Release(v) => p(rec, 7, *v),
        FxControl::Time(v) => p(rec, 9, *v),
        FxControl::HighDamp(v) => p(rec, 10, *v),
        FxControl::Smooth(v) => p(rec, 11, *v),
        FxControl::Volume(v) => p(rec, 12, *v),
        FxControl::Width(v) => p(rec, 13, *v),
        FxControl::Delay(v) => p(rec, 2, *v),
        FxControl::Feedback(v) => p(rec, 3, *v),
        FxControl::LoadPreset => {}
    }
}

// ---------------------------------------------------------------------
// Global OSC feedback builders.

fn db_of_lin(lin: f32) -> f32 {
    if lin <= 0.0 {
        -300.0
    } else {
        20.0 * lin.log10()
    }
}

fn global_state_commands(
    scene: &Scene,
    model: &str,
    version: Option<u32>,
    group_flags: &[(bool, bool, bool); 4],
) -> Vec<GlobalCommand> {
    let mut cmds = Vec::new();
    let linked_in = |pair: usize| scene.settings.input_pair_link.get(pair).copied().unwrap_or(true);
    let linked_out = |pair: usize| scene.settings.output_link.get(pair).copied().unwrap_or(true);
    // The served profile, resolved by canonical model name
    // (the `model` string is a display name), with the slug
    // lookup as fallback. `None` leaves every capability bit
    // clear, so only the ungated fields send.
    let profile = totalcontrol_core::profiles::by_model_name(model)
        .map(|p| p.id)
        .or_else(|| ProfileId::from_label(model));
    let mask = |group: u8, channel: usize| -> u32 {
        profile
            .map(|p| p.capability_mask(group, channel, version))
            .unwrap_or(0)
    };
    // The devtype gate for record and playchan: the host gate
    // sets its extended-mask bit only on these products, for
    // input and output groups (never playback).
    let devtype_gated_fields = matches!(
        profile.map(|p| p.tmfx_product()),
        Some(0x04 | 0x1c | 0x1f | 0x25 | 0x28)
    );
    for (i, c) in scene.inputs.iter().enumerate() {
        let bus = GBus::Input;
        let odd_linked = i % 2 == 1 && linked_in(i / 2);
        let mut push = |control: ChannelControl| cmds.push(GlobalCommand::Channel { bus, channel: i, control });
        if !odd_linked {
            push(ChannelControl::Mute(c.mute));
            push(ChannelControl::Stereo(linked_in(i / 2)));
            push(ChannelControl::Name(c.name.clone()));
            if devtype_gated_fields {
                push(ChannelControl::Record(c.record));
            }
            let in_mask = mask(0, i);
            if in_mask & (1 << 3) != 0 {
                push(ChannelControl::Phantom(c.phantom));
            }
            if in_mask & (1 << 4) != 0 {
                push(ChannelControl::Instrument(c.instrument));
            }
            if in_mask & (1 << 5) != 0 {
                push(ChannelControl::Pad(c.pad));
            }
        }
        if let Some(gain) = c.gain {
            let db = if i < 2 { gain as f32 } else { gain as f32 * 0.5 };
            push(ChannelControl::Gain(db));
        }
        // Autoset and playchan are exempt from linked-odd
        // suppression. Autoset carries capability bit 21 (not
        // the record/playchan devtype set); playchan carries
        // the devtype gate on input and output.
        if mask(0, i) & (1 << 21) != 0 {
            push(ChannelControl::Autoset(c.autoset));
        }
        if devtype_gated_fields {
            push(ChannelControl::PlayChannel(c.play_channel.max(0) as usize));
        }
        if !odd_linked {
            if let Some(level) = c.level {
                push(ChannelControl::RefLevel(level.code() as usize));
            }
        }
        push(ChannelControl::Phase(c.phase));
        if !odd_linked {
            push(ChannelControl::Width(c.width));
            push(ChannelControl::MsProc(c.ms_proc));
            // The pfl field is sent only while PFL replaces Solo
            // (Live Mode) is on, on input and playback channels.
            if scene.settings.pfl_mode {
                push(ChannelControl::Pfl(c.pfl));
            }
            if mask(0, i) & (1 << 7) != 0 {
                push(ChannelControl::FxSend(c.fx_send_db));
            }
        }
        if !odd_linked {
            if let Some(eq) = &c.eq {
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Enable(eq.low_cut_enabled)) });
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Freq(eq.low_cut_freq_hz as f32)) });
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Slope((eq.low_cut_slope_db_oct / 6).saturating_sub(1) as f32)) });
                eq_commands(&mut cmds, bus, i, eq);
            }
            if let Some(d) = &c.dynamics {
                dyn_commands(&mut cmds, bus, i, d);
            }
        }
    }
    for (i, c) in scene.playbacks.iter().enumerate() {
        let bus = GBus::Playback;
        let odd_linked = i % 2 == 1
            && scene.playbacks.get(i - 1).is_some_and(|partner| !partner.split);
        let mut push = |control: ChannelControl| cmds.push(GlobalCommand::Channel { bus, channel: i, control });
        if !odd_linked {
            push(ChannelControl::Mute(c.mute));
            push(ChannelControl::Stereo(!c.split));
            push(ChannelControl::Name(c.name.clone()));
            push(ChannelControl::Width(c.width));
            push(ChannelControl::MsProc(c.ms_proc));
            // The pfl field is sent only while PFL replaces Solo
            // (Live Mode) is on, on input and playback channels.
            if scene.settings.pfl_mode {
                push(ChannelControl::Pfl(c.pfl));
            }
            // Playback fxsend carries the playback mask's bit 7:
            // the listed products keep `0x80`, all others never.
            if mask(1, i) & (1 << 7) != 0 {
                push(ChannelControl::FxSend(c.fx_send_db));
            }
        }
        push(ChannelControl::Phase(c.phase));
    }
    for (i, c) in scene.outputs.iter().enumerate() {
        let bus = GBus::Output;
        let odd_linked = i % 2 == 1 && linked_out(i / 2);
        let mut push = |control: ChannelControl| cmds.push(GlobalCommand::Channel { bus, channel: i, control });
        if !odd_linked {
            push(ChannelControl::Mute(c.mute));
            push(ChannelControl::Stereo(linked_out(i / 2)));
            push(ChannelControl::Name(c.name.clone()));
            if devtype_gated_fields {
                push(ChannelControl::Record(c.record));
            }
            push(ChannelControl::Volume(db_of_lin(c.volume)));
            push(ChannelControl::VolumeLin(c.volume));
            // Wire balpan is -1..+1 (TMFX decode); the model balance is i8.
            push(ChannelControl::Balance(c.balance as f32 / 100.0));
            let out_mask = mask(2, i);
            const REFLEVEL_BITS: u32 =
                (1 << 6) | (1 << 16) | (1 << 17) | (1 << 20) | (1 << 22) | (1 << 26);
            if out_mask & REFLEVEL_BITS != 0 {
                push(ChannelControl::RefLevel(c.ref_level as usize));
            }
            if out_mask & (1 << 18) != 0 {
                push(ChannelControl::FxReturn(c.fx_return_db));
            }
            if out_mask & (1 << 19) != 0 {
                push(ChannelControl::Loopback(c.loopback));
            }
            push(ChannelControl::TalkbackSel(c.talkback));
        }
        push(ChannelControl::Phase(c.phase_l));
        // Playchan and output gain are exempt from linked-odd
        // suppression. Playchan carries the record devtype
        // gate; output gain carries capability bit 28.
        if devtype_gated_fields {
            push(ChannelControl::PlayChannel(c.play_channel.max(0) as usize));
        }
        if mask(2, i) & (1 << 28) != 0 {
            push(ChannelControl::Gain(c.gain_value));
        }
        if !odd_linked {
            if let Some(eq) = &c.eq {
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Enable(eq.low_cut_enabled)) });
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Freq(eq.low_cut_freq_hz as f32)) });
                cmds.push(GlobalCommand::Channel { bus, channel: i, control: ChannelControl::LowCut(LowCutControl::Slope((eq.low_cut_slope_db_oct / 6).saturating_sub(1) as f32)) });
                eq_commands(&mut cmds, bus, i, eq);
            }
            if let Some(d) = &c.dynamics {
                dyn_commands(&mut cmds, bus, i, d);
            }
        }
        if let Some(room) = &c.roomeq {
            roomeq_commands(&mut cmds, i, room, odd_linked);
        }
    }
    // Mix sends per addressed cell (TMFX decode of the Global OSC
    // drain): one send per destination channel, the odd destination
    // channel only when its pair is split, the odd source channel
    // only when its pair is split.  The wire submix is the zero-based
    // display output channel.  At a split destination the level is
    // the cell override and the balpan is the block's own leaf (the
    // projection stores split leaves in `balance` at display blocks);
    // at a linked destination the pair volume and pair pan stand for
    // the even channel.
    let order = totalcontrol_link::addressing::DisplayOrder::for_model(model);
    let dest_pairs = scene.outputs.len().div_ceil(2).max(1);
    let mut mix_sends = |source: GBus,
                         src_i: usize,
                         src_split: bool,
                         volumes: &[f32],
                         pans: &[i8],
                         balance: &[i8],
                         cmds: &mut Vec<GlobalCommand>| {
        if src_i % 2 == 1 && !src_split {
            return;
        }
        for dest in 0..dest_pairs {
            let dest_split = scene
                .settings
                .output_link
                .get(dest)
                .copied()
                .unwrap_or(true)
                == false;
            for side in 0..2usize {
                if side == 1 && !dest_split {
                    continue;
                }
                let block = order.display_pair(dest) * 2 + side;
                let vol = if dest_split {
                    let src18 = if source == GBus::Playback {
                        src_i + 18
                    } else {
                        src_i
                    };
                    scene
                        .matrix_overrides
                        .iter()
                        .rev()
                        .find(|o| o.source == src18 && o.block == block)
                        .map(|o| o.gain)
                        .unwrap_or_else(|| volumes.get(dest).copied().unwrap_or(0.0))
                } else {
                    volumes.get(dest).copied().unwrap_or(0.0)
                };
                let pan = if dest_split {
                    balance
                        .get(block)
                        .copied()
                        .unwrap_or_else(|| pans.get(dest).copied().unwrap_or(0))
                } else {
                    pans.get(dest).copied().unwrap_or(0)
                };
                cmds.push(GlobalCommand::Mix {
                    source,
                    channel: src_i,
                    submix: block,
                    control: MixControl::Fader(db_of_lin(vol)),
                });
                cmds.push(GlobalCommand::Mix {
                    source,
                    channel: src_i,
                    submix: block,
                    control: MixControl::Balance(pan as f32 / 100.0),
                });
            }
        }
    };
    for (src_i, c) in scene.inputs.iter().enumerate() {
        let src_split = !linked_in(src_i / 2);
        let (volumes, pans, balance) = (c.volumes.clone(), c.pans.clone(), c.balance.clone());
        mix_sends(GBus::Input, src_i, src_split, &volumes, &pans, &balance, &mut cmds);
    }
    for (src_i, c) in scene.playbacks.iter().enumerate() {
        let src_split = c.split;
        let (volumes, pans, balance) = (c.volumes.clone(), c.pans.clone(), c.balance.clone());
        mix_sends(
            GBus::Playback,
            src_i,
            src_split,
            &volumes,
            &pans,
            &balance,
            &mut cmds,
        );
    }
    let s = &scene.settings;
    let mut cr = |control: ControlRoomControl| cmds.push(GlobalCommand::ControlRoom(control));
    if let Some(p) = s.main_out {
        cr(ControlRoomControl::MainOut(p));
    }
    if let Some(p) = s.main_b_out {
        cr(ControlRoomControl::MainOutB(p));
    }
    for (slot, pair) in [s.phones_out, s.phones_2_out, s.phones_3_out, s.phones_4_out]
        .into_iter()
        .enumerate()
    {
        if let Some(p) = pair {
            cr(ControlRoomControl::Phones { slot, channel: p });
        }
    }
    cr(ControlRoomControl::MainMono(s.mono));
    cr(ControlRoomControl::DimReduction(s.dim_amount_db));
    cr(ControlRoomControl::Dim(s.dim));
    cr(ControlRoomControl::RecallVolume(s.recall_db));
    cr(ControlRoomControl::TalkChannel(s.talk_channel.unwrap_or(0)));
    cr(ControlRoomControl::Talkback(s.talkback_active));
    cr(ControlRoomControl::ExternalIn(s.external_input));
    if let Some(ch) = s.external_input_channel {
        cr(ControlRoomControl::ExtInChannel(ch));
    }
    cr(ControlRoomControl::ExtInGain(s.external_input_gain_db));
    cr(ControlRoomControl::LinkAB(s.speaker_b_linked));
    cr(ControlRoomControl::SpeakerB(s.speaker_b));
    cr(ControlRoomControl::MuteFx(s.mute_fx));
    let cued = scene.outputs.iter().find(|o| o.cue).map(|o| o.id);
    cr(ControlRoomControl::CueChannel(cued));
    if let Some(r) = &s.reverb {
        fx_commands(&mut cmds, true, Some(r), None);
    }
    if let Some(e) = &s.echo {
        fx_commands(&mut cmds, false, None, Some(e));
    }
    for n in 1..=4usize {
        let (m, so, f) = group_flags[n - 1];
        cmds.push(GlobalCommand::MuteGroup { group: n, on: m });
        cmds.push(GlobalCommand::SoloGroup { group: n, on: so });
        cmds.push(GlobalCommand::FaderGroup { group: n, on: f });
    }
    cmds.push(GlobalCommand::Status(crate::osc_global::StatusControl::Device(model.to_string())));
    cmds.push(GlobalCommand::Status(crate::osc_global::StatusControl::Connection(true)));
    cmds.push(GlobalCommand::Status(crate::osc_global::StatusControl::Dsp(0.0)));
    cmds
}

fn eq_commands(cmds: &mut Vec<GlobalCommand>, bus: GBus, channel: usize, eq: &InputEq) {
    let mut push = |control: EqControl| {
        cmds.push(GlobalCommand::Channel { bus, channel, control: ChannelControl::Eq(control) })
    };
    push(EqControl::Enable(eq.enabled));
    for (i, band) in eq.bands.iter().enumerate() {
        // Wire band numbers are 1..3.
        let band_no = i + 1;
        push(EqControl::BandGain { band: band_no, db: band.gain_db });
        push(EqControl::BandFreq { band: band_no, hz: band.freq_hz as f32 });
        push(EqControl::BandQ { band: band_no, q: band.q });
        // Only bands 1 and 3 have a type field; band 2 is always Bell.
        if i != 1 {
            let kind = match (i, band.band_type) {
                (0, EqBandType::LowShelf) => 1,
                (2, EqBandType::HighShelf) => 1,
                (2, EqBandType::LowPass) => 2,
                _ => 0,
            };
            push(EqControl::BandType { band: band_no, kind });
        }
    }
}

fn roomeq_commands(cmds: &mut Vec<GlobalCommand>, channel: usize, room: &RoomEq, odd_linked: bool) {
    let mut push = |control: EqControl| {
        cmds.push(GlobalCommand::Channel {
            bus: GBus::Output,
            channel,
            control: ChannelControl::RoomEq(control),
        })
    };
    if !odd_linked {
        push(EqControl::Enable(room.enabled));
    }
    for (i, band) in room.bands.iter().enumerate() {
        let band_no = i + 1;
        push(EqControl::BandGain { band: band_no, db: band.gain_db });
        push(EqControl::BandFreq { band: band_no, hz: band.freq_hz as f32 });
        push(EqControl::BandQ { band: band_no, q: band.q });
        if matches!(i, 0 | 7 | 8) {
            let kind = band.type_code.unwrap_or(0).clamp(0, 3) as usize;
            push(EqControl::BandType { band: band_no, kind });
        }
    }
}

fn dyn_commands(cmds: &mut Vec<GlobalCommand>, bus: GBus, channel: usize, d: &Dynamics) {
    let mut push = |control: crate::osc_global::DynamicsControl| {
        cmds.push(GlobalCommand::Channel { bus, channel, control: ChannelControl::Dynamics(control) })
    };
    use crate::osc_global::DynamicsControl as D;
    push(D::Enable(d.on));
    push(D::Gain(d.gain_db));
    push(D::Attack(d.attack_ms as f32));
    push(D::Release(d.release_ms as f32));
    push(D::CompThreshold(d.comp_threshold_db));
    push(D::CompRatio(d.comp_ratio));
    push(D::ExpThreshold(d.exp_threshold_db));
    push(D::ExpRatio(d.exp_ratio));
    let mut push_a = |control: crate::osc_global::AutoLevelControl| {
        cmds.push(GlobalCommand::Channel { bus, channel, control: ChannelControl::AutoLevel(control) })
    };
    use crate::osc_global::AutoLevelControl as A;
    push_a(A::Enable(d.auto_level));
    push_a(A::MaxGain(d.auto_max_gain_db));
    push_a(A::Headroom(d.auto_headroom_db));
    push_a(A::RiseTime(d.auto_rise_s));
}

fn fx_commands(
    cmds: &mut Vec<GlobalCommand>,
    reverb: bool,
    r: Option<&Reverb>,
    e: Option<&Echo>,
) {
    if let Some(r) = r {
        let mut push = |control: FxControl| cmds.push(GlobalCommand::Reverb(control));
        push(FxControl::Enable(r.on));
        push(FxControl::Type(r.kind as usize));
        push(FxControl::Predelay(r.pre_delay_ms as f32));
        push(FxControl::LowCut(r.low_cut_hz as f32));
        push(FxControl::HighCut(r.high_cut_hz as f32));
        push(FxControl::RoomScale(r.room_scale));
        push(FxControl::Attack(r.attack_ms as f32));
        push(FxControl::Hold(r.hold_ms as f32));
        push(FxControl::Release(r.release_ms as f32));
        push(FxControl::Time(r.reverb_time_ds as f32 / 10.0));
        push(FxControl::HighDamp(r.high_damp_hz as f32));
        push(FxControl::Smooth(r.smoothness as f32));
        push(FxControl::Volume(r.volume_db));
        push(FxControl::Width(r.width));
    }
    if let Some(e) = e {
        let mut push = |control: FxControl| cmds.push(GlobalCommand::Echo(control));
        push(FxControl::Enable(e.on));
        push(FxControl::Type(e.kind as usize));
        push(FxControl::Delay(e.delay_ms as f32));
        push(FxControl::Feedback(e.feedback as f32));
        push(FxControl::HighCut(e.high_cut as f32));
        push(FxControl::Volume(e.volume_db));
        push(FxControl::Width(e.width));
    }
    let _ = reverb;
}

// ---------------------------------------------------------------------
// MIDI controller instances.

struct MidiInst {
    stop: Arc<AtomicBool>,
    log: Arc<crate::osc::LogRing>,
    hash: String,
}

fn scene_counts(scene: &Scene) -> [usize; 3] {
    [
        scene.inputs.len().min(crate::osc_rme::CHANNELS),
        scene.playbacks.len().min(crate::osc_rme::CHANNELS),
        scene.outputs.len().min(crate::osc_rme::CHANNELS),
    ]
}

fn pair_linked_scene(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.settings.input_pair_link.get(i / 2).copied().unwrap_or(true),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| !c.split),
        ChannelId::Output(i) => scene.settings.output_link.get(i / 2).copied().unwrap_or(true),
    }
}

/// The snapshot slot whose key lights on the surface: the current
/// slot while the mixer still matches it. Currency is selected and
/// not dirty — once any edit diverges from the slot, no key lights
/// (CONTROLLER-SPEC §4 `action_state`).
fn snapshot_current_of(backend: &SharedBackend) -> Option<u8> {
    let guard = backend.lock().unwrap();
    crate::controllers::engine::snapshot_currency(
        guard.active_snapshot(),
        guard.snapshot_dirty(),
    )
}

/// One visibility snapshot under one backend lock: the TCS-state
/// masks by (block, channel) — empty while no GUI has published,
/// which reads as all-visible — and the served main-hidden set.
fn visibility_snapshot(
    backend: &SharedBackend,
) -> (BTreeMap<(u8, usize), u16>, HashSet<ChannelId>) {
    let guard = backend.lock().unwrap();
    let masks = guard
        .channel_visibility()
        .unwrap_or_default()
        .into_iter()
        .map(|(block, channel, mask)| ((block, channel), mask))
        .collect();
    let hidden = guard.main_hidden_channels().into_iter().collect();
    (masks, hidden)
}

/// Publish this instance's current surface window for the status
/// plane, or clear it. A window counts only for a surface-shaped
/// definition that is online with an output port open: without
/// MIDI Out the instance runs without feedback and its block is
/// not marked remote (§9). Shape-remote instances (ARC synthetic)
/// never publish.
fn publish_surface_window(
    backend: &SharedBackend,
    key: &str,
    is_surface: bool,
    online: bool,
    output_open: bool,
    window: Option<crate::mackie::Window>,
) {
    let members = if is_surface && online && output_open {
        window.map(|w| w.iter().flatten().copied().collect::<Vec<ChannelId>>())
    } else {
        None
    };
    if let Ok(mut guard) = backend.lock() {
        guard.set_surface_window(key, members);
    }
}

/// The visibility-mask bit of the slot page behind a desired
/// instance key (`slot{n}`); the ARC synthetic key (`<device>#arc`)
/// has no slot page and filters by the main hide only.
fn slot_bit_for_key(key: &str) -> Option<u8> {
    let slot: usize = key.strip_prefix("slot")?.parse().ok()?;
    Some(totalcontrol_core::controllers::strip_filter::slot_bit(slot))
}

/// The strip list of one row through the shared core filter
/// (`controllers::strip_filter`): linked pairs collapse, the
/// served main hide removes channels from every list, and the
/// TCS-state mask bit of `slot_bit` removes them from this
/// instance's list.
fn row_strips(
    scene: &Scene,
    bus: RBus,
    stereo_to_mono: bool,
    masks: &BTreeMap<(u8, usize), u16>,
    hidden: &HashSet<ChannelId>,
    slot_bit: Option<u8>,
) -> Vec<ChannelId> {
    let count = match bus {
        RBus::Input => scene.inputs.len(),
        RBus::Playback => scene.playbacks.len(),
        RBus::Output => scene.outputs.len(),
    }
    .min(crate::osc_rme::CHANNELS);
    let pair_linked = |cid: ChannelId| pair_linked_scene(scene, cid);
    let main_hidden = |cid: ChannelId| hidden.contains(&cid);
    let slot_visible = |cid: ChannelId| match slot_bit {
        Some(bit) => totalcontrol_core::controllers::strip_filter::visible_to_bit(
            totalcontrol_core::controllers::strip_filter::visibility_mask_for(
                masks,
                cid,
                pair_linked(cid),
            ),
            bit,
        ),
        None => true,
    };
    totalcontrol_core::controllers::strip_filter::row_strips(
        count,
        |idx| match bus {
            RBus::Input => ChannelId::Input(idx),
            RBus::Playback => ChannelId::Playback(idx),
            RBus::Output => ChannelId::Output(idx),
        },
        &pair_linked,
        &main_hidden,
        &slot_visible,
        stereo_to_mono,
    )
}

fn window_for(
    scene: &Scene,
    nav: &crate::mackie::MackieNav,
    stereo_to_mono: bool,
    masks: &BTreeMap<(u8, usize), u16>,
    hidden: &HashSet<ChannelId>,
    slot_bit: Option<u8>,
) -> crate::mackie::Window {
    let strips = row_strips(scene, nav.bus, stereo_to_mono, masks, hidden, slot_bit);
    // A bank past the filtered end (a channel was just hidden)
    // shows the last window instead of an empty one.
    let bank = if strips.is_empty() {
        0
    } else {
        nav.bank.min(strips.len() - 1)
    };
    std::array::from_fn(|i| strips.get(bank + i).copied())
}

fn channel_level_scene(scene: &Scene, cid: ChannelId, out: usize) -> f32 {
    match cid {
        ChannelId::Input(i) => scene
            .inputs
            .get(i)
            .and_then(|c| c.volumes.get(out))
            .copied()
            .unwrap_or(0.0),
        ChannelId::Playback(i) => scene
            .playbacks
            .get(i)
            .and_then(|c| c.volumes.get(out))
            .copied()
            .unwrap_or(0.0),
        ChannelId::Output(i) => scene.outputs.get(i).map(|c| c.volume).unwrap_or(0.0),
    }
}

fn channel_trim_scene(scene: &Scene, cid: ChannelId) -> f32 {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).map(|c| c.trim).unwrap_or(0.0),
        ChannelId::Playback(i) => scene.playbacks.get(i).map(|c| c.trim).unwrap_or(0.0),
        ChannelId::Output(_) => 0.0,
    }
}

fn build_feedback_ctx<'a>(
    scene: &'a Scene,
    nav: &crate::mackie::MackieNav,
    values: &'a BTreeMap<String, ControllerValue>,
    stereo_to_mono: bool,
    meters: &[f32],
    talkback_on: bool,
    arc_pc: Option<&'a totalcontrol_core::program_keys::ProgramKeysConfig>,
    masks: &BTreeMap<(u8, usize), u16>,
    hidden: &HashSet<ChannelId>,
    slot_bit: Option<u8>,
    snapshot_current: Option<u8>,
) -> FeedbackCtx<'a> {
    use crate::mackie::StripFeedback;
    let window = window_for(scene, nav, stereo_to_mono, masks, hidden, slot_bit);
    let mut strips: [StripFeedback; crate::mackie::STRIPS] =
        std::array::from_fn(|_| StripFeedback::default());
    for (i, cid) in window.iter().enumerate() {
        let Some(cid) = *cid else { continue };
        let out = match cid {
            ChannelId::Output(idx) => idx,
            _ => nav.submix,
        };
        let gain = channel_level_scene(scene, cid, out);
        let trim_mode = nav.trim && !matches!(cid, ChannelId::Output(_));
        let fader = if trim_mode {
            crate::osc_rme::fader_norm(channel_trim_scene(scene, cid))
        } else {
            crate::osc_rme::gain_to_fader(gain)
        };
        let value = if trim_mode {
            format!("{:.1} dB", channel_trim_scene(scene, cid))
        } else if gain <= 0.0 {
            "-oo".into()
        } else {
            format!("{:.1} dB", 20.0 * gain.log10())
        };
        let (mute, solo, name) = match cid {
            ChannelId::Input(idx) => scene
                .inputs
                .get(idx)
                .map(|c| (c.mute, c.solo, c.name.clone()))
                .unwrap_or_default(),
            ChannelId::Playback(idx) => scene
                .playbacks
                .get(idx)
                .map(|c| (c.mute, c.solo, c.name.clone()))
                .unwrap_or_default(),
            ChannelId::Output(idx) => scene
                .outputs
                .get(idx)
                .map(|c| (c.mute, c.solo, c.name.clone()))
                .unwrap_or_default(),
        };
        let pan = crate::osc_feedback::scene_channel_pan(scene, cid, out);
        strips[i] = StripFeedback {
            fader,
            mute,
            solo,
            select: false,
            rec: matches!(cid, ChannelId::Output(idx) if idx / 2 == nav.submix),
            pan,
            name,
            value,
        };
    }
    let main_pair = scene.settings.main_out;
    let master_fader = main_pair
        .map(|pair| {
            crate::osc_rme::gain_to_fader(channel_level_scene(
                scene,
                ChannelId::Output(pair * 2),
                pair * 2,
            ))
        })
        .unwrap_or(0.0);
    let master_mute = main_pair
        .map(|pair| scene.outputs.get(pair * 2).is_some_and(|c| c.mute))
        .unwrap_or(false);
    let master_solo = main_pair
        .map(|pair| scene.outputs.get(pair * 2).is_some_and(|c| c.solo))
        .unwrap_or(false);
    let rude_solo = scene.inputs.iter().any(|c| c.solo)
        || scene.playbacks.iter().any(|c| c.solo)
        || scene.outputs.iter().any(|c| c.solo);
    let first_channel = window
        .iter()
        .flatten()
        .next()
        .map(|cid| match cid {
            ChannelId::Input(i) | ChannelId::Playback(i) | ChannelId::Output(i) => i + 1,
        })
        .unwrap_or(1);
    let mut levels = [-100.0f32; crate::mackie::STRIPS];
    let mut over = [false; crate::mackie::STRIPS];
    for (i, cid) in window.iter().enumerate() {
        if let Some(cid) = cid {
            let idx = match cid {
                ChannelId::Input(x) | ChannelId::Playback(x) | ChannelId::Output(x) => *x,
            };
            let bank = match cid {
                ChannelId::Input(_) => 0,
                ChannelId::Playback(_) => 20,
                ChannelId::Output(_) => 40,
            };
            let _ = (idx, bank, meters);
            levels[i] = -100.0;
            over[i] = false;
        }
    }
    FeedbackCtx {
        strips,
        master_fader,
        main: crate::controllers::engine::MainFlags {
            dim: scene.settings.dim,
            talkback: talkback_on,
            mono: scene.settings.mono,
            speaker_b: scene.settings.speaker_b,
            mute: master_mute,
            solo: master_solo,
            rude_solo,
        },
        trim: nav.trim,
        external_input: scene.settings.external_input,
        levels,
        over,
        row_name: match nav.bus {
            RBus::Input => "In",
            RBus::Playback => "Play",
            RBus::Output => "Out",
        },
        first_channel,
        snapshot_current,
        values,
        arc_pc,
    }
}

#[cfg(feature = "alsa")]
fn midi_instance_loop(
    key: String,
    protocol: String,
    port_in: Option<crate::mackie::MidiPort>,
    port_out: Option<crate::mackie::MidiPort>,
    values: BTreeMap<String, ControllerValue>,
    assignments: BTreeMap<String, String>,
    arc_config: Option<totalcontrol_core::program_keys::ProgramKeysConfig>,
    backend: SharedBackend,
    remote: SharedRemote,
    engine: Arc<EngineShared>,
    stop: Arc<AtomicBool>,
    log: Arc<crate::osc::LogRing>,
) {
    use std::io::{Read, Write};
    use alsa::rawmidi::Rawmidi;
    use alsa::Direction;

    let definitions = crate::controllers::load::load_all();
    let Some(loaded) = definitions.iter().find(|d| d.id() == protocol) else {
        log::warn!("MIDI instance {key}: protocol {protocol} not found");
        return;
    };
    let Some(map) = loaded.map.clone() else {
        log::warn!("MIDI instance {key}: protocol {protocol} unavailable: {:?}", loaded.error);
        return;
    };
    let open = |port: Option<crate::mackie::MidiPort>, dir: Direction| {
        port.and_then(|p| match Rawmidi::new(&p.hw_name(), dir, true) {
            Ok(r) => Some(r),
            Err(e) => {
                log::warn!("MIDI {key}: cannot open {} ({e})", p.hw_name());
                None
            }
        })
    };
    let input = open(port_in, Direction::Capture);
    let mut output = open(port_out, Direction::Playback);
    if input.is_none() && output.is_none() {
        log::warn!("MIDI instance {key}: no port could be opened");
        return;
    }
    let (byte_tx, byte_rx) = mpsc::channel::<Vec<u8>>();
    if let Some(mut input) = input {
        let bt = byte_tx.clone();
        let stop_r = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut io = input.io();
            let mut buf = [0u8; 256];
            while !stop_r.load(Ordering::Relaxed) {
                match io.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if bt.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });
    }
    let stereo_to_mono = map.behaviour_on(&values, "stereo_to_mono");
    let slot_bit = slot_bit_for_key(&key);
    // The ARC USB session runs only here (the synthetic instance);
    // the poll drives its selector and timeouts at ~10 ms cadence.
    let is_arc = map.id == "rme_arc_usb";
    let mut last_arc_poll = std::time::Instant::now() - Duration::from_millis(10);
    let mut state = InstanceState::default();
    let mut last_snapshot_current = snapshot_current_of(&backend);
    let mut surf = SurfaceState::default();
    let mut last_meter = std::time::Instant::now();
    let send_bytes = |output: &mut Option<Rawmidi>, bytes: &[u8], log: &crate::osc::LogRing| {
        if bytes.is_empty() {
            return;
        }
        let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
        log.push(format!("OUT {hex}", hex = hex.join(" ")));
        if let Some(out) = output.as_mut() {
            let _ = out.io().write_all(bytes);
        }
    };
    while !stop.load(Ordering::Relaxed) {
        let chunk = match byte_rx.recv_timeout(Duration::from_millis(10)) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => Vec::new(),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if is_arc && state.arc_session.is_started() {
                    send_bytes(
                        &mut output,
                        &crate::controllers::engine::arc_close_bytes(),
                        &log,
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                publish_surface_window(&backend, &key, false, false, false, None);
                return;
            }
        };
        if is_arc && last_arc_poll.elapsed() >= Duration::from_millis(10) {
            last_arc_poll = std::time::Instant::now();
            let sys_ex_only = arc_config.as_ref().is_some_and(|c| c.sys_ex_only);
            match state.arc_session.poll(sys_ex_only) {
                crate::controllers::engine::ArcAction::Open(bytes)
                | crate::controllers::engine::ArcAction::Restart(bytes) => {
                    send_bytes(&mut output, &bytes, &log);
                }
                crate::controllers::engine::ArcAction::None => {}
            }
        }
        let mut messages: Vec<crate::surface_msg::Message> = Vec::new();
        let mut nav_changed = false;
        if !chunk.is_empty() {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            log.push(format!("IN {hex}", hex = hex.join(" ")));
            let (scene, _words, _seq, _model, _version) = project_scene(&backend);
            let (masks, hidden) = visibility_snapshot(&backend);
            let before = state.nav.nav();
            let mut loopback = false;
            for &b in &chunk {
                let Some(ev) = state.nav.parser.feed(b) else { continue };
                if crate::controllers::engine::is_loopback(&map, &ev) {
                    loopback = true;
                    continue;
                }
                if !state.nav.online
                    && !matches!(ev, crate::mackie::MidiEvent::SysEx(_) | crate::mackie::MidiEvent::Realtime(_))
                {
                    state.nav.online = true;
                    state.feedback = Default::default();
                }
                if let crate::mackie::MidiEvent::SysEx(data) = &ev {
                    // Packed ARC reports are input, not handshake:
                    // they fall through to decode below.
                    if !crate::controllers::engine::is_arc_packed_report(&map, data) {
                        match crate::controllers::engine::sysex(&map, &mut state, data) {
                            crate::controllers::engine::SysexOutcome::Reply(bytes) => {
                                send_bytes(&mut output, &bytes, &log);
                            }
                            crate::controllers::engine::SysexOutcome::Online => {
                                state.feedback = Default::default();
                            }
                            crate::controllers::engine::SysexOutcome::Ignored => {}
                        }
                        continue;
                    }
                }
                let window = window_for(&scene, &state.nav, stereo_to_mono, &masks, &hidden, slot_bit);
                let out_strips = row_strips(&scene, RBus::Output, stereo_to_mono, &masks, &hidden, slot_bit);
                let bank = state.nav.bank;
                let bank = if out_strips.is_empty() {
                    0
                } else {
                    bank.min(out_strips.len() - 1)
                };
                let out_window = std::array::from_fn(|i| out_strips.get(bank + i).copied());
                let counts = scene_counts(&scene);
                let strip_counts = [
                    row_strips(&scene, RBus::Input, stereo_to_mono, &masks, &hidden, slot_bit).len(),
                    row_strips(&scene, RBus::Playback, stereo_to_mono, &masks, &hidden, slot_bit).len(),
                    row_strips(&scene, RBus::Output, stereo_to_mono, &masks, &hidden, slot_bit).len(),
                ];
                let ctx = DispatchCtx {
                    window,
                    out_window,
                    counts,
                    strip_counts,
                    submix_count: (scene.outputs.len() / 2).max(1),
                    values: &values,
                    assignments: &assignments,
                    external_input: scene.settings.external_input,
                    selected_pair: Some(state.nav.submix),
                    arc_pc: arc_config.as_ref().filter(|_| map.id == "rme_arc_usb"),
                    arc_device_online: backend.lock().unwrap().audio_snapshot().is_some(),
                };
                let events = crate::controllers::engine::decode(&map, &mut state, &ev);
                for cev in &events {
                    messages.extend(
                        crate::controllers::engine::dispatch(&map, &mut state, &ctx, cev)
                            .into_iter()
                            .map(crate::surface_msg::Message::from),
                    );
                }
            }
            if loopback {
                log::warn!("MIDI instance {key}: loopback detected, stopping");
                log.push("Loopback detected — instance stopped".into());
                if is_arc && state.arc_session.is_started() {
                    send_bytes(
                        &mut output,
                        &crate::controllers::engine::arc_close_bytes(),
                        &log,
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                publish_surface_window(&backend, &key, false, false, false, None);
                return;
            }
            nav_changed = state.nav.nav() != before;
            if !messages.is_empty() {
                let (scene2, _w, _s, model, _version) = project_scene(&backend);
                apply_translated(
                    &backend, &remote, OriginTag::Midi, &engine, &scene2, &model,
                    messages, &mut surf, state.nav.submix,
                );
            }
        }
        // VPOT detents flush once per poll as one pan write of the
        // extreme candidate per strip.
        if state.vpot_cache.iter().any(|&c| c != 0) {
            let (scene, _w, _s, model, _version) = project_scene(&backend);
            let (masks, hidden) = visibility_snapshot(&backend);
            let window = window_for(&scene, &state.nav, stereo_to_mono, &masks, &hidden, slot_bit);
            let msgs: Vec<crate::surface_msg::Message> =
                crate::controllers::engine::flush_vpot_cache(&mut state, &window)
                    .into_iter()
                    .map(crate::surface_msg::Message::from)
                    .collect();
            if !msgs.is_empty() {
                apply_translated(
                    &backend, &remote, OriginTag::Midi, &engine, &scene, &model,
                    msgs, &mut surf, state.nav.submix,
                );
            }
        }
        // The snapshot LED follows recalls and edits issued outside
        // this instance too: read the currency every tick and let a
        // change trigger the same refresh as a navigation change.
        let snapshot_current = snapshot_current_of(&backend);
        let snapshot_changed = snapshot_current != last_snapshot_current;
        last_snapshot_current = snapshot_current;
        // Feedback refresh on navigation change or new messages.
        // A lingering ARC LED (none-assigned key counter) also ticks
        // the refresh so its 20-tick decay runs at the poll cadence.
        if nav_changed
            || !chunk.is_empty()
            || snapshot_changed
            || (is_arc && state.arc_led_counters.iter().any(|&c| c > 0)) {
            let (scene, words, _seq, _model, _version) = project_scene(&backend);
            let (mi, mp, mo) = meter_levels(&scene, &words);
            let _ = (mi, mp, mo);
            let (masks, hidden) = visibility_snapshot(&backend);
            let ctx = build_feedback_ctx(&scene, &state.nav, &values, stereo_to_mono, &[], surf.talkback_on, arc_config.as_ref().filter(|_| map.id == "rme_arc_usb"), &masks, &hidden, slot_bit, snapshot_current);
            publish_surface_window(
                &backend,
                &key,
                map.shape == totalcontrol_core::controllers::map::Shape::Surface,
                state.nav.online,
                output.is_some(),
                Some(window_for(&scene, &state.nav, stereo_to_mono, &masks, &hidden, slot_bit)),
            );
            let mut out = Vec::new();
            if state.nav.online {
                crate::controllers::engine::refresh(&map, &mut state, &ctx, &mut out);
            }
            send_bytes(&mut output, &out, &log);
        }
        // Meter feedback at ~25 Hz.
        if last_meter.elapsed() >= Duration::from_millis(40) {
            last_meter = std::time::Instant::now();
            if state.nav.online && map.behaviour_on(&values, "send_level_messages") {
                let (scene, words, _seq, _model, _version) = project_scene(&backend);
                let (mi, mp, mo) = meter_levels(&scene, &words);
                let (masks, hidden) = visibility_snapshot(&backend);
                let mut ctx = build_feedback_ctx(
                    &scene, &state.nav, &values, stereo_to_mono, &[], surf.talkback_on,
                    arc_config.as_ref().filter(|_| map.id == "rme_arc_usb"),
                    &masks, &hidden, slot_bit, snapshot_current_of(&backend),
                );
                let window = window_for(&scene, &state.nav, stereo_to_mono, &masks, &hidden, slot_bit);
                publish_surface_window(
                    &backend,
                    &key,
                    map.shape == totalcontrol_core::controllers::map::Shape::Surface,
                    state.nav.online,
                    output.is_some(),
                    Some(window),
                );
                let peak_hold = map.behaviour_on(&values, "peak_hold");
                for (i, cid) in window.iter().enumerate() {
                    let Some(cid) = *cid else { continue };
                    let (level, peak, ovr) = match cid {
                        ChannelId::Input(idx) => (
                            mi.get(idx).copied().unwrap_or(0.0),
                            mi.get(idx).copied().unwrap_or(0.0),
                            mi.get(idx).copied().unwrap_or(0.0) >= 1.0,
                        ),
                        ChannelId::Playback(idx) => (
                            mp.get(idx).copied().unwrap_or(0.0),
                            mp.get(idx).copied().unwrap_or(0.0),
                            mp.get(idx).copied().unwrap_or(0.0) >= 1.0,
                        ),
                        ChannelId::Output(idx) => (
                            mo.get(idx).copied().unwrap_or(0.0),
                            mo.get(idx).copied().unwrap_or(0.0),
                            mo.get(idx).copied().unwrap_or(0.0) >= 1.0,
                        ),
                    };
                    let db = if level <= 0.0 { -100.0 } else { 20.0 * level.log10() };
                    let peak_db = if peak <= 0.0 { -100.0 } else { 20.0 * peak.log10() };
                    ctx.levels[i] = if peak_hold { peak_db } else { db };
                    ctx.over[i] = ovr;
                }
                let mut out = Vec::new();
                crate::controllers::engine::refresh_meters(&map, &mut state, &ctx, &mut out);
                send_bytes(&mut output, &out, &log);
            }
        }
    }
    if is_arc && state.arc_session.is_started() {
        send_bytes(
            &mut output,
            &crate::controllers::engine::arc_close_bytes(),
            &log,
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    publish_surface_window(&backend, &key, false, false, false, None);
}

#[cfg(not(feature = "alsa"))]
fn midi_instance_loop(
    _key: String,
    _protocol: String,
    _port_in: Option<crate::mackie::MidiPort>,
    _port_out: Option<crate::mackie::MidiPort>,
    _values: BTreeMap<String, ControllerValue>,
    _assignments: BTreeMap<String, String>,
    _arc_config: Option<totalcontrol_core::program_keys::ProgramKeysConfig>,
    _backend: SharedBackend,
    _remote: SharedRemote,
    _engine: Arc<EngineShared>,
    _stop: Arc<AtomicBool>,
    _log: Arc<crate::osc::LogRing>,
) {
}

// ---------------------------------------------------------------------
// Manager.

/// Backoff before a failed or dead OSC spawn retries with the same
/// configuration: 21 ticks of the 500 ms retry cadence.
const OSC_RETRY_BACKOFF: Duration = Duration::from_millis(10_500);

/// Whether a spawn for `cfg` is still inside its retry backoff.
fn osc_spawn_blocked(
    retry_after: &Option<(OscCfg, Instant)>,
    cfg: &OscCfg,
    now: Instant,
) -> bool {
    matches!(retry_after, Some((blocked_cfg, at)) if blocked_cfg == cfg && now < *at)
}

struct OscWorker {
    cfg: OscCfg,
    handle: OscHandle,
    rx: mpsc::Receiver<rosc::OscMessage>,
    rme: RmeState,
    surf: SurfaceState,
    last_nav: (RBus, usize, usize, usize, u8, bool, bool),
    last_seq: u64,
    force_feedback: bool,
    global_submix: usize,
    last_snapshot_slot: usize,
    force_global: bool,
}

/// One desired MIDI instance: `(protocol, restart hash, option
/// values, key assignments, input port, output port, ARC executor
/// config)`, keyed by slot (`slot{n}`) or the ARC synthetic key.
type DesiredMidiInst = (
    String,
    String,
    BTreeMap<String, ControllerValue>,
    BTreeMap<String, String>,
    Option<crate::mackie::MidiPort>,
    Option<crate::mackie::MidiPort>,
    Option<totalcontrol_core::program_keys::ProgramKeysConfig>,
);

/// The MIDI instances TCS runs from the current settings
/// (CONTROLLER-SPEC §2.1): the device-domain slots only — TCS opens
/// the served unit's own ports and nothing else; host ports run in
/// the GUI on their host. A slot whose output key names a host port
/// runs input-only here (feedback to a host port is the GUI's job on
/// its own slots). The ARC USB surface keeps its separate synthetic
/// instance from the `arc` settings page.
fn desired_midi_instances(
    midi_cfg: &ControllerSettings,
    arc_cfg: &ArcCfg,
    arc_assignments: &totalcontrol_core::program_keys::ProgramKeysConfig,
    resolve: &dyn Fn(&str) -> Option<crate::mackie::MidiPort>,
) -> HashMap<String, DesiredMidiInst> {
    let mut desired: HashMap<String, DesiredMidiInst> = HashMap::new();
    if midi_cfg.enabled {
        for (slot, choice) in midi_cfg.effective_slots().iter().enumerate() {
            if !choice.in_use || choice.input_key.is_empty() || !choice.device_domain() {
                continue;
            }
            // The ARC definition runs only through the ARC surface
            // configuration below, never as a generic controller
            // protocol.
            if choice.protocol.is_empty() || choice.protocol == "rme_arc_usb" {
                continue;
            }
            let pin = resolve(&choice.input_key);
            let pout = if choice.output_key.is_empty() || !is_device_key(&choice.output_key) {
                None
            } else {
                resolve(&choice.output_key)
            };
            let values = midi_cfg.values_for_slot(slot, &choice.protocol);
            let assignments = midi_cfg.assignments_for_slot(slot, &choice.protocol);
            let hash = format!(
                "slot{slot}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
                choice.protocol, choice.input_key, choice.output_key, pin, pout, values,
                assignments, arc_assignments
            );
            desired.insert(
                format!("slot{slot}"),
                (
                    choice.protocol.clone(),
                    hash,
                    values,
                    assignments,
                    pin,
                    pout,
                    Some(arc_assignments.clone()),
                ),
            );
        }
    }
    if arc_cfg.enabled && !arc_cfg.device_key.is_empty() {
        let key = format!("{}#arc", arc_cfg.device_key);
        let pin = resolve(&arc_cfg.device_key);
        let hash = format!(
            "arc|{}|{:?}|{:?}",
            arc_cfg.device_key, arc_cfg.options, arc_assignments
        );
        desired.insert(
            key,
            (
                "RME_ARC_USB_MIDI".to_string(),
                hash,
                arc_cfg.options.clone(),
                BTreeMap::new(),
                pin.clone(),
                pin,
                Some(arc_assignments.clone()),
            ),
        );
    }
    desired
}

fn resolve_port(key: &str, unit_card: &str) -> Option<crate::mackie::MidiPort> {
    resolve_in_devices(
        key,
        unit_card,
        &crate::controllers::discover::all_devices(),
    )
}

/// Resolve a persistence key against one discovered list, per the
/// CONTROLLER-SPEC §10 counting law: `device:<i>` indexes the unit card's
/// ports only, and `<card_id>:<i>` indexes that card's ports only, each
/// in rawmidi order. A USB card never shifts a unit port's index.
fn resolve_in_devices(
    key: &str,
    unit_card: &str,
    devices: &[crate::controllers::discover::MidiDevice],
) -> Option<crate::mackie::MidiPort> {
    fn nth_on_card(
        devices: &[crate::controllers::discover::MidiDevice],
        card_id: &str,
        idx: usize,
    ) -> Option<crate::mackie::MidiPort> {
        let mut mine: Vec<&crate::controllers::discover::MidiDevice> = devices
            .iter()
            .filter(|d| d.card_id == card_id)
            .collect();
        mine.sort_by_key(|d| d.midi);
        mine.get(idx)
            .map(|d| crate::mackie::MidiPort { card: d.card, device: d.midi })
    }
    if let Some(idx) = key.strip_prefix("device:") {
        let idx: usize = idx.parse().ok()?;
        return nth_on_card(devices, unit_card, idx);
    }
    let (card_id, idx) = key.rsplit_once(':')?;
    let idx: usize = idx.parse().ok()?;
    nth_on_card(devices, card_id, idx)
}

/// Spawn the surface manager thread (OSC + MIDI hosting in TCS).
pub fn spawn(
    backend: SharedBackend,
    remote: SharedRemote,
    settings: Arc<Mutex<TcsSettings>>,
    writers: Writers,
    engine: Arc<EngineShared>,
) {
    std::thread::spawn(move || {
        let mut osc_worker: Option<OscWorker> = None;
        let mut osc_retry_after: Option<(OscCfg, Instant)> = None;
        let mut midi_insts: HashMap<String, MidiInst> = HashMap::new();
        loop {
            let (osc_cfg, midi_cfg, arc_cfg, arc_assignments) = {
                let unit_key = arc_served_unit_key(&backend);
                let assignments = {
                    let s = settings.lock().unwrap();
                    read_arc_assignments(&s, &unit_key)
                };
                let s = settings.lock().unwrap();
                (
                    read_osc_cfg(&s),
                    read_midi_cfg(&s),
                    read_arc_cfg(&s),
                    assignments,
                )
            };
            // --- OSC reconcile ---
            // A dead worker is treated like no worker, under the
            // same retry backoff as a failed spawn.
            if osc_worker.as_ref().map(|w| !w.handle.is_alive()).unwrap_or(false) {
                if let Some(w) = osc_worker.take() {
                    w.handle.stop();
                }
                osc_retry_after = Some((
                    osc_cfg.clone(),
                    Instant::now() + OSC_RETRY_BACKOFF,
                ));
            }
            let want_osc = osc_worker.as_ref().map(|w| &w.cfg);
            if want_osc != Some(&osc_cfg) {
                if let Some(w) = osc_worker.take() {
                    w.handle.stop();
                }
                if osc_cfg.enabled {
                    let (tx, rx) = mpsc::channel();
                    let spawn_blocked = osc_spawn_blocked(
                        &osc_retry_after,
                        &osc_cfg,
                        Instant::now(),
                    );
                    let spawned = if spawn_blocked {
                        None
                    } else {
                        crate::osc::spawn(
                            OscConfig {
                                recv_port: osc_cfg.recv_port,
                                send_port: osc_cfg.send_port,
                                send_host: osc_cfg.send_host,
                                dialect: osc_cfg.dialect,
                            },
                            tx,
                        )
                    };
                    if let Some(handle) = spawned {
                        let mut rme = RmeState::default();
                        let (scene, _w, _s, model, _version) = project_scene(&backend);
                        rme.counts = [
                            scene.inputs.len().min(crate::osc_rme::CHANNELS),
                            scene.playbacks.len().min(crate::osc_rme::CHANNELS),
                            scene.outputs.len().min(crate::osc_rme::CHANNELS),
                        ];
                        rme.submix_count = (scene.outputs.len() / 2).max(1);
                        // Raw half-dB steps for inputs 3/4, from the
                        // served scene; the core profile is the fallback
                        // when the scene carries no max.
                        rme.gain_max_34 = scene
                            .inputs
                            .get(2)
                            .and_then(|input| input.gain_max)
                            .or_else(|| {
                                totalcontrol_core::profiles::by_model_name(&model)
                                    .and_then(|profile| {
                                        // No version word at this layer; a
                                        // gated maximum resolves to its
                                        // at-or-above branch (the scene
                                        // above is the primary source).
                                        profile.preamp_at(2, None).map(|preamp| {
                                            ((preamp.gain_max_at(None) - preamp.gain_min)
                                                / preamp.gain_step)
                                                .round()
                                                as u32
                                        })
                                    })
                            })
                            .unwrap_or(rme.gain_max_34);
                        osc_worker = Some(OscWorker {
                            cfg: osc_cfg.clone(),
                            handle,
                            rx,
                            rme,
                            surf: SurfaceState::default(),
                            last_nav: rme.nav(),
                            last_seq: 0,
                            force_feedback: true,
                            global_submix: 0,
                            last_snapshot_slot: 0,
                            force_global: true,
                        });
                        osc_retry_after = None;
                    } else if !spawn_blocked {
                        osc_retry_after = Some((
                            osc_cfg.clone(),
                            Instant::now() + OSC_RETRY_BACKOFF,
                        ));
                    }
                }
            }
            // --- OSC inbound + feedback ---
            if let Some(w) = osc_worker.as_mut() {
                let mut batch: Vec<rosc::OscMessage> = Vec::new();
                while let Ok(msg) = w.rx.try_recv() {
                    batch.push(msg);
                }
                if !batch.is_empty() {
                    w.force_feedback = true;
                    let (scene, _words, _seq, model, _version) = project_scene(&backend);
                    let mut rec = Recorder::new(&model);
                    let mut actions: Vec<(String, serde_json::Value)> = Vec::new();
                    match w.cfg.dialect {
                        OscDialect::Classic => {
                            let mut messages = Vec::new();
                            for msg in &batch {
                                w.rme.room_eq_volume_corr = scene
                                    .outputs
                                    .get(w.rme.channel)
                                    .is_some_and(|o| o.roomeq.is_some());
                                if let Some(msgs) =
                                    crate::osc_rme::parse(&msg.addr, &msg.args, &mut w.rme)
                                {
                                    messages.extend(
                                        msgs.into_iter()
                                            .map(crate::surface_msg::Message::from),
                                    );
                                }
                            }
                            for m in &messages {
                                actions.extend(crate::surface_msg::translate(
                                    m, &scene, &mut rec, &mut w.surf, w.rme.submix,
                                ));
                            }
                        }
                        OscDialect::Global => {
                            for msg in &batch {
                                match crate::osc_global::parse(&msg.addr, &msg.args) {
                                    Ok(cmd) => {
                                        if matches!(cmd, GlobalCommand::Send(_)) {
                                            w.force_global = true;
                                        }
                                        translate_global(
                                            &cmd,
                                            &scene,
                                            &mut rec,
                                            &mut actions,
                                            &mut w.global_submix,
                                            &mut w.last_snapshot_slot,
                                        );
                                    }
                                    Err(crate::osc_global::DecodeError::Ignored) => {}
                                    Err(e) => log::debug!("OSC global: {} ({e:?})", msg.addr),
                                }
                            }
                        }
                    }
                    let records = std::mem::take(&mut rec.records);
                    apply_records(&backend, &remote, OriginTag::Osc, records);
                    let rec_actions = std::mem::take(&mut rec.actions);
                    apply_recorder_actions(&backend, &remote, OriginTag::Osc, &engine, rec_actions);
                    for (name, params) in actions {
                        let request = totalcontrol_link::ActionRequest {
                            request_id: 0,
                            name,
                            params,
                        };
                        let _ = crate::link::dispatch_action(
                            &request, &backend, &remote, OriginTag::Osc, &engine, &no_switch(),
                        );
                    }
                }
                // Feedback.
                let (scene, words, seq, model, version) = project_scene(&backend);
                let group_flags = backend.lock().unwrap().group_flags();
                // Snapshot currency is selected and not dirty, on
                // this plane too (0 lights no slot).
                let active_snapshot = snapshot_current_of(&backend).unwrap_or(0);
                let reverb_fifteen = backend.lock().unwrap().reverb_fifteen_name();
                match w.cfg.dialect {
                    OscDialect::Classic => {
                        // Main-hidden channels leave classic OSC
                        // feedback (no slot bit: one listener).
                        let (_masks, hidden_set) = visibility_snapshot(&backend);
                        let hidden_list: Vec<ChannelId> = hidden_set.into_iter().collect();
                        let nav = w.rme.nav();
                        let nav_changed = nav != w.last_nav;
                        let seq_changed = seq != w.last_seq;
                        if nav_changed || seq_changed || w.force_feedback {
                            w.force_feedback = false;
                            w.last_nav = nav;
                            w.last_seq = seq;
                            let (mi, mp, mo) = meter_levels(&scene, &words);
                            let mut ctx = crate::osc_feedback::FbCtx {
                                scene: &scene,
                                rme: &w.rme,
                                reverb_fifteen,
                                talkback_on: w.surf.talkback_on,
                                meters_in: &mi,
                                meters_pb: &mp,
                                meters_out: &mo,
                                hidden: &hidden_list,
                                out: Vec::new(),
                            };
                            crate::osc_feedback::page(&mut ctx, w.rme.page, &group_flags, active_snapshot);
                            for pkt in ctx.out {
                                w.handle.send(pkt);
                            }
                        }
                        // Meters while anything moves.
                        let (mi, mp, mo) = meter_levels(&scene, &words);
                        if mi.iter().chain(&mp).chain(&mo).any(|v| *v > 0.001) {
                            let mut ctx = crate::osc_feedback::FbCtx {
                                scene: &scene,
                                rme: &w.rme,
                                reverb_fifteen,
                                talkback_on: w.surf.talkback_on,
                                meters_in: &mi,
                                meters_pb: &mp,
                                meters_out: &mo,
                                hidden: &hidden_list,
                                out: Vec::new(),
                            };
                            crate::osc_feedback::meters(&mut ctx);
                            for pkt in ctx.out {
                                w.handle.send(pkt);
                            }
                        }
                    }
                    OscDialect::Global => {
                        if w.force_global || seq != w.last_seq {
                            w.force_global = false;
                            w.last_seq = seq;
                            for cmd in global_state_commands(&scene, &model, version, &group_flags) {
                                w.handle.send(crate::osc_global::encode(&cmd));
                            }
                        }
                        // Levels each tick.
                        let (mi, mp, mo) = meter_levels(&scene, &words);
                        let send_level = |w: &OscWorker, bus: GBus, ch: usize, lin: f32| {
                            let db = if lin <= 0.0 { -100.0 } else { 20.0 * lin.log10() };
                            w.handle.send(crate::osc_global::encode(&GlobalCommand::Level {
                                bus,
                                channel: ch,
                                level_db: db,
                            }));
                        };
                        for (i, v) in mi.iter().enumerate() {
                            send_level(w, GBus::Input, i, *v);
                        }
                        for (i, v) in mp.iter().enumerate() {
                            send_level(w, GBus::Playback, i, *v);
                        }
                        for (i, v) in mo.iter().enumerate() {
                            send_level(w, GBus::Output, i, *v);
                        }
                    }
                }
                // Debug log forwarding.
                if w.cfg.show_log {
                    for line in w.handle.log.drain() {
                        broadcast(
                            &writers,
                            totalcontrol_link::frame::Frame {
                                kind: totalcontrol_link::frame::KIND_LOG,
                                flags: 0,
                                seq: 0,
                                payload: serde_json::to_vec(&serde_json::json!({
                                    "source": "osc", "line": line
                                }))
                                .unwrap_or_default(),
                            },
                            None,
                        );
                    }
                }
            }
            // --- MIDI reconcile ---
            let unit_card = crate::settings::served_card_id(&backend).unwrap_or_default();
            let desired = desired_midi_instances(&midi_cfg, &arc_cfg, &arc_assignments, &|key| {
                resolve_port(key, &unit_card)
            });
            // Stop removed/changed instances.
            midi_insts.retain(|key, inst| {
                match desired.get(key) {
                    Some((_, hash, _, _, _, _, _)) if *hash == inst.hash => true,
                    _ => {
                        inst.stop.store(true, Ordering::Relaxed);
                        false
                    }
                }
            });
            // Spawn new instances.
            for (key, (protocol, hash, values, assignments, pin, pout, arc_config)) in &desired {
                if midi_insts.contains_key(key) {
                    continue;
                }
                let stop = Arc::new(AtomicBool::new(false));
                let log = Arc::new(crate::osc::LogRing::new());
                let inst = MidiInst {
                    stop: Arc::clone(&stop),
                    log: Arc::clone(&log),
                    hash: hash.clone(),
                };
                midi_insts.insert(key.clone(), inst);
                let backend2 = Arc::clone(&backend);
                let remote2 = Arc::clone(&remote);
                let engine2 = Arc::clone(&engine);
                let key2 = key.clone();
                let protocol2 = protocol.clone();
                let values2 = values.clone();
                let assignments2 = assignments.clone();
                let arc_config2 = arc_config.clone();
                let pin2 = *pin;
                let pout2 = *pout;
                std::thread::spawn(move || {
                    midi_instance_loop(
                        key2, protocol2, pin2, pout2, values2, assignments2, arc_config2,
                        backend2, remote2, engine2, stop, log,
                    );
                });
            }
            // MIDI log forwarding.
            if midi_cfg.show_log || arc_cfg.enabled {
                for inst in midi_insts.values() {
                    for line in inst.log.drain() {
                        broadcast(
                            &writers,
                            totalcontrol_link::frame::Frame {
                                kind: totalcontrol_link::frame::KIND_LOG,
                                flags: 0,
                                seq: 0,
                                payload: serde_json::to_vec(&serde_json::json!({
                                    "source": "midi", "line": line
                                }))
                                .unwrap_or_default(),
                            },
                            None,
                        );
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BlobBackend;
    use rosc::{OscMessage, OscType};
    use std::net::UdpSocket;

    #[test]
    fn osc_spawn_backoff_blocks_only_the_same_config_until_it_expires() {
        let cfg = OscCfg {
            enabled: true,
            dialect: OscDialect::Classic,
            recv_port: 17101,
            send_port: 19101,
            send_host: "127.0.0.1".parse().unwrap(),
            show_log: false,
        };
        let now = Instant::now();
        assert!(!osc_spawn_blocked(&None, &cfg, now));
        let retry_after = Some((cfg.clone(), now + OSC_RETRY_BACKOFF));
        assert!(osc_spawn_blocked(&retry_after, &cfg, now));
        assert!(!osc_spawn_blocked(
            &retry_after,
            &cfg,
            now + OSC_RETRY_BACKOFF
        ));
        let mut changed = cfg.clone();
        changed.recv_port = 17102;
        assert!(!osc_spawn_blocked(&retry_after, &changed, now));
        assert_eq!(OSC_RETRY_BACKOFF, Duration::from_millis(10_500));
    }

    #[test]
    fn resolve_in_devices_counts_the_unit_card_only() {
        use crate::controllers::discover::MidiDevice;
        let dev = |card_id: &str, card: u32, midi: u32, is_usb: bool| MidiDevice {
            card_id: card_id.into(),
            card,
            midi,
            description: "x".into(),
            is_usb,
        };
        // A USB card first in the list must not take `device:0`; the unit
        // card's rawmidi gap (no midi 2) makes its third port `device:2`.
        let devices = vec![
            dev("OtherCard", 5, 0, true),
            dev("FirefaceUCX", 2, 0, true),
            dev("FirefaceUCX", 2, 1, true),
            dev("FirefaceUCX", 2, 3, true),
        ];
        let port = |key: &str| resolve_in_devices(key, "FirefaceUCX", &devices);
        assert_eq!(port("device:0"), Some(crate::mackie::MidiPort { card: 2, device: 0 }));
        assert_eq!(port("device:1"), Some(crate::mackie::MidiPort { card: 2, device: 1 }));
        assert_eq!(port("device:2"), Some(crate::mackie::MidiPort { card: 2, device: 3 }));
        assert_eq!(port("OtherCard:0"), Some(crate::mackie::MidiPort { card: 5, device: 0 }));
        assert_eq!(port("device:3"), None);
        assert_eq!(port("device:x"), None);
    }

    #[test]
    fn desired_midi_instances_run_device_slots_only() {
        use crate::host_settings::SlotChoice;
        let page = |input: &str, output: &str, protocol: &str| SlotChoice {
            in_use: true,
            input_key: input.into(),
            output_key: output.into(),
            protocol: protocol.into(),
        };
        let mut midi_cfg = ControllerSettings { enabled: true, ..Default::default() };
        midi_cfg.slots = vec![
            page("device:0", "device:0", "mackie_control"),
            page("HostCard:0", "HostCard:0", "mackie_control"),
            page("device:1", "HostCard:0", "mackie_control"),
            page("device:2", "device:2", "rme_arc_usb"),
        ];
        midi_cfg
            .values
            .entry(ControllerSettings::slot_scope(0, "mackie_control"))
            .or_default()
            .insert("full_lcd".into(), ControllerValue::Bool(true));
        let arc_cfg = ArcCfg {
            enabled: true,
            device_key: "ArcCard:0".into(),
            options: BTreeMap::new(),
        };
        let resolve = |key: &str| {
            let ord: u32 = key.rsplit(':').next().and_then(|s| s.parse().ok()).unwrap_or(9);
            Some(crate::mackie::MidiPort { card: 1, device: ord })
        };
        let desired = desired_midi_instances(
            &midi_cfg,
            &arc_cfg,
            &totalcontrol_core::program_keys::ProgramKeysConfig::default(),
            &resolve,
        );
        // Slot 0 runs with both ports device-resolved and its
        // slot-scoped values.
        let slot0 = desired.get("slot0").expect("device slot runs in TCS");
        assert_eq!(slot0.4, Some(crate::mackie::MidiPort { card: 1, device: 0 }));
        assert_eq!(slot0.5, Some(crate::mackie::MidiPort { card: 1, device: 0 }));
        assert_eq!(slot0.2.get("full_lcd"), Some(&ControllerValue::Bool(true)));
        // Slot 1 is host-domain: TCS never opens it.
        assert!(!desired.contains_key("slot1"));
        // Slot 2 runs input-only: its output key is a host port.
        let slot2 = desired.get("slot2").expect("device input slot runs in TCS");
        assert_eq!(slot2.4, Some(crate::mackie::MidiPort { card: 1, device: 1 }));
        assert_eq!(slot2.5, None);
        // Slot 3 names the ARC definition: never a generic instance.
        assert!(!desired.contains_key("slot3"));
        // The ARC USB surface keeps its synthetic instance.
        let arc = desired.get("ArcCard:0#arc").expect("ARC synthetic instance");
        assert_eq!(arc.0, "RME_ARC_USB_MIDI");
        assert_eq!(arc.4, arc.5);

        // The master MIDI enable off runs no slots (ARC unchanged).
        let mut off = midi_cfg;
        off.enabled = false;
        let desired = desired_midi_instances(
            &off,
            &arc_cfg,
            &totalcontrol_core::program_keys::ProgramKeysConfig::default(),
            &resolve,
        );
        assert!(!desired.contains_key("slot0"));
        assert!(desired.contains_key("ArcCard:0#arc"));
    }

    #[test]
    fn osc_classic_mute_applies_and_feedback_returns() {
        let backend: SharedBackend = Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        let remote: SharedRemote = Arc::new(Mutex::new(RemoteSessions::new()));
        let settings = Arc::new(Mutex::new(TcsSettings::default()));
        {
            let mut s = settings.lock().unwrap();
            s.extra.insert("osc_enabled".into(), serde_json::json!(true));
            s.extra.insert("osc_mode".into(), serde_json::json!("classic"));
            s.extra.insert("osc_recv_port".into(), serde_json::json!(17101));
            s.extra.insert("osc_send_port".into(), serde_json::json!(19101));
            s.extra.insert("osc_send_host".into(), serde_json::json!("127.0.0.1"));
        }
        let writers: Writers = Arc::new(Mutex::new(Vec::new()));
        let engine = Arc::new(EngineShared::new());
        spawn(
            Arc::clone(&backend),
            Arc::clone(&remote),
            settings,
            writers,
            engine,
        );
        // Feedback listener.
        let ear = UdpSocket::bind("127.0.0.1:19101").unwrap();
        let _ = ear.set_read_timeout(Some(Duration::from_secs(3)));
        std::thread::sleep(Duration::from_millis(400));
        // Send a page-1 mute toggle for bank channel 1.
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let packet = rosc::OscPacket::Message(OscMessage {
            addr: "/1/mute/1/1".into(),
            args: vec![OscType::Float(1.0)],
        });
        let bytes = rosc::encoder::encode(&packet).unwrap();
        let sent = sender.send_to(&bytes, "127.0.0.1:17101").unwrap();
        eprintln!("DBG test sent {sent} bytes enc={}", bytes.len());
        // Backend state changed (mute record present in blob).
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        let mut applied = false;
        let mut last_send = std::time::Instant::now();
        while std::time::Instant::now() < deadline && !applied {
            if last_send.elapsed() > Duration::from_millis(300) {
                let _ = sender.send_to(&bytes, "127.0.0.1:17101");
                last_send = std::time::Instant::now();
            }
            let blob = backend.lock().unwrap().blob();
            let records = totalcontrol_link::record::decode_records(&blob);
            applied = records.iter().any(|(k, v)| {
                *k == totalcontrol_link::payload::channel_record(0, 0, 0x0002, 0.0).0
                    && totalcontrol_link::record::value_f32(v) == 1.0
            });
            if !applied {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        assert!(applied, "classic OSC mute applied to backend");
        // Feedback packet arrives at the listening socket.
        let mut buf = [0u8; 4096];
        let (n, _from) = ear.recv_from(&mut buf).expect("feedback packet");
        assert!(n > 8);
    }

    #[test]
    fn mackie_fader_dispatch_translates_to_records() {
        let definitions = crate::controllers::load::load_all();
        let loaded = definitions
            .iter()
            .find(|d| d.id().to_lowercase().contains("mackie"))
            .expect("mackie definition");
        let map = loaded.map.clone().expect("mackie map");
        let (scene, _words, _seq, model) = {
            let backend: SharedBackend =
                Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
            let (s, w, q, m, _version) = project_scene(&backend);
            (s, w, q, m)
        };
        let _ = &scene;
        let mut state = InstanceState::default();
        let values: BTreeMap<String, ControllerValue> = BTreeMap::new();
        let assignments: BTreeMap<String, String> = BTreeMap::new();
        let mut window = crate::mackie::Window::default();
        window[0] = Some(ChannelId::Input(0));
        state.nav.online = true;
        let mut messages = Vec::new();
        // Pitch-bend strip 0 (Mackie fader report).
        for b in [0xE0u8, 0x00, 0x40] {
            let Some(ev) = state.nav.parser.feed(b) else { continue };
            let counts = scene_counts(&scene);
            let ctx = DispatchCtx {
                window,
                out_window: window,
                counts,
                strip_counts: counts,
                submix_count: 9,
                values: &values,
                assignments: &assignments,
                external_input: false,
                selected_pair: Some(0),
                arc_pc: None,
                arc_device_online: true,
            };
            for cev in crate::controllers::engine::decode(&map, &mut state, &ev) {
                messages.extend(
                    crate::controllers::engine::dispatch(&map, &mut state, &ctx, &cev)
                        .into_iter()
                        .map(crate::surface_msg::Message::from),
                );
            }
        }
        assert!(!messages.is_empty(), "mackie fader produced messages");
        let mut rec = Recorder::new(&model);
        let mut surf = SurfaceState::default();
        for m in &messages {
            crate::surface_msg::translate(m, &scene, &mut rec, &mut surf, 0);
        }
        assert!(!rec.records.is_empty(), "messages translated to records");
    }

    fn split_pan_scene() -> Scene {
        let backend: SharedBackend = Arc::new(Mutex::new(Box::new(BlobBackend::empty())));
        let (mut scene, _, _, _, _) = project_scene(&backend);
        // Internal pair 0 (Phones on the UCX, display pair 3, display
        // blocks 6/7) is split; input pair 0 stays linked.
        if scene.settings.output_link.len() <= 0 {
            scene.settings.output_link.resize(9, true);
        }
        scene.settings.output_link[0] = false;
        if scene.settings.input_pair_link.len() <= 0 {
            scene.settings.input_pair_link.resize(9, true);
        }
        scene.settings.input_pair_link[0] = true;
        // Input 0's split leaves at the two display blocks.
        let c = &mut scene.inputs[0];
        if c.balance.len() <= 7 {
            c.balance.resize(8, 0);
        }
        c.balance[6] = -40;
        c.balance[7] = 25;
        if c.pans.len() <= 0 {
            c.pans.resize(9, 0);
        }
        c.pans[0] = 10;
        scene
    }

    #[test]
    fn classic_pan_reads_the_even_block_leaf_at_a_split_destination() {
        let scene = split_pan_scene();
        let pan = crate::osc_feedback::scene_channel_pan(
            &scene,
            ChannelId::Input(0),
            0,
        );
        assert_eq!(pan, -40);
    }

    #[test]
    fn classic_pan_reads_the_pair_pan_at_a_linked_destination() {
        let mut scene = split_pan_scene();
        scene.settings.output_link[0] = true;
        let pan = crate::osc_feedback::scene_channel_pan(
            &scene,
            ChannelId::Input(0),
            0,
        );
        assert_eq!(pan, 10);
    }

    #[test]
    fn global_mix_feedback_gates_odd_channels_by_split_pairs() {
        let scene = split_pan_scene();
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &[(false, false, false); 4]);
        let mix: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                GlobalCommand::Mix { channel, submix, control, .. } => {
                    Some((*channel, *submix, control))
                }
                _ => None,
            })
            .collect();
        // Split destination internal pair 0 is display pair 3: blocks
        // 6 and 7 both carry a send for the even source channel 0.
        assert!(mix.iter().any(|(ch, sub, _)| *ch == 0 && *sub == 6));
        assert!(mix.iter().any(|(ch, sub, _)| *ch == 0 && *sub == 7));
        // The odd source channel of a linked pair never appears.
        assert!(!mix.iter().any(|(ch, _, _)| *ch == 1));
        // The balpan at the odd block is that block's own leaf.
        assert!(mix.iter().any(|(ch, sub, ctl)| {
            *ch == 0
                && *sub == 7
                && matches!(ctl, MixControl::Balance(v) if (*v - 0.25).abs() < 0.001)
        }));
        // A linked destination pair sends its even channel only:
        // internal pair 1 is display pair 0, submix 0.
        assert!(mix.iter().any(|(ch, sub, _)| *ch == 0 && *sub == 0));
        assert!(!mix.iter().any(|(ch, sub, _)| *ch == 0 && *sub == 1));
    }

    #[test]
    fn global_strip_feedback_gates_linked_odd_width_record_and_room_eq() {
        let mut scene = split_pan_scene();
        if scene.settings.output_link.len() <= 1 {
            scene.settings.output_link.resize(9, true);
        }
        scene.settings.output_link[1] = true;
        if let Some(out) = scene.outputs.get_mut(2) {
            out.roomeq = Some(RoomEq::default());
        }
        if let Some(out) = scene.outputs.get_mut(3) {
            out.roomeq = Some(RoomEq::default());
        }
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &[(false, false, false); 4]);
        let has = |bus: GBus, channel: usize, pred: &dyn Fn(&ChannelControl) -> bool| {
            cmds.iter().any(|c| {
                matches!(c, GlobalCommand::Channel { bus: b, channel: ch, control }
                    if *b == bus && *ch == channel && pred(control))
            })
        };
        // Width is input and playback only.
        assert!(!cmds.iter().any(|c| matches!(c,
            GlobalCommand::Channel { bus: GBus::Output, control: ChannelControl::Width(_), .. })));
        // The UCX product carries no record feedback, and record
        // feedback never appears on a playback channel. Autoset
        // carries capability bit 21 instead of the record
        // devtype set: UCX inputs 0 to 3 send it, input 4 does
        // not.
        for bus in [GBus::Input, GBus::Playback, GBus::Output] {
            assert!(!cmds.iter().any(|c| matches!(c,
                GlobalCommand::Channel { bus: b, control: ChannelControl::Record(_), .. } if *b == bus)),
                "record feedback on {bus:?}");
        }
        for ch in 0..4 {
            assert!(has(GBus::Input, ch, &|ctl| matches!(ctl, ChannelControl::Autoset(_))),
                "autoset on UCX input {ch}");
        }
        assert!(!has(GBus::Input, 4, &|ctl| matches!(ctl, ChannelControl::Autoset(_))));
        // Input pair 0 is linked: the odd channel keeps only the
        // exempt phase feedback.
        assert!(has(GBus::Input, 1, &|ctl| matches!(ctl, ChannelControl::Phase(_))));
        assert!(!has(GBus::Input, 1, &|ctl| matches!(ctl, ChannelControl::Mute(_))));
        assert!(!has(GBus::Input, 1, &|ctl| matches!(ctl, ChannelControl::Width(_))));
        // Room EQ bands are exempt on the odd linked channel; the
        // enable field is not.
        if scene.outputs.len() > 3 {
            assert!(has(GBus::Output, 3, &|ctl| matches!(ctl,
                ChannelControl::RoomEq(EqControl::BandGain { band: 1, .. }))));
            assert!(!has(GBus::Output, 3, &|ctl| matches!(ctl,
                ChannelControl::RoomEq(EqControl::Enable(_)))));
            assert!(has(GBus::Output, 2, &|ctl| matches!(ctl,
                ChannelControl::RoomEq(EqControl::Enable(_)))));
        }
    }

    #[test]
    fn global_feedback_gates_follow_the_capability_mask() {
        fn has(
            cmds: &[GlobalCommand],
            bus: GBus,
            channel: usize,
            pred: &dyn Fn(&ChannelControl) -> bool,
        ) -> bool {
            cmds.iter().any(|c| {
                matches!(c, GlobalCommand::Channel { bus: b, channel: ch, control }
                    if *b == bus && *ch == channel && pred(control))
            })
        }
        let mut scene = split_pan_scene();
        scene.inputs[1].play_channel = 2;
        scene.outputs[1].play_channel = 4;
        let flags = [(false, false, false); 4];

        // UCX input rows: phantom bit 3 lives on channels 0-1,
        // instrument bit 4 on channels 2-3; the UCX mask has
        // no pad bit on either row.
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &flags);
        assert!(has(&cmds, GBus::Input, 0, &|c| matches!(c, ChannelControl::Phantom(_))));
        assert!(!has(&cmds, GBus::Input, 2, &|c| matches!(c, ChannelControl::Phantom(_))));
        assert!(has(&cmds, GBus::Input, 2, &|c| matches!(c, ChannelControl::Instrument(_))));
        assert!(!has(&cmds, GBus::Input, 0, &|c| matches!(c, ChannelControl::Instrument(_))));
        assert!(!has(&cmds, GBus::Input, 2, &|c| matches!(c, ChannelControl::Pad(_))));
        assert!(!has(&cmds, GBus::Input, 0, &|c| matches!(c, ChannelControl::Pad(_))));
        // FxSend: UCX input and playback carry bit 7.
        assert!(has(&cmds, GBus::Input, 0, &|c| matches!(c, ChannelControl::FxSend(_))));
        assert!(has(&cmds, GBus::Playback, 0, &|c| matches!(c, ChannelControl::FxSend(_))));
        // Playchan never sends on the UCX (devtype gate).
        assert!(!has(&cmds, GBus::Input, 1, &|c| matches!(c, ChannelControl::PlayChannel(_))));

        // UC pad on channels 2-3 exists only at version word 0.
        let cmds = global_state_commands(&scene, "Fireface UC", Some(0), &flags);
        assert!(has(&cmds, GBus::Input, 2, &|c| matches!(c, ChannelControl::Pad(_))));
        assert!(!has(&cmds, GBus::Input, 0, &|c| matches!(c, ChannelControl::Pad(_))));
        let cmds = global_state_commands(&scene, "Fireface UC", Some(5), &flags);
        assert!(!has(&cmds, GBus::Input, 2, &|c| matches!(c, ChannelControl::Pad(_))));
        // UC playback carries no fxsend bit.
        assert!(!has(&cmds, GBus::Playback, 0, &|c| matches!(c, ChannelControl::FxSend(_))));

        // UFX playchan sends on input and output, odd-exempt,
        // with the raw code as the value.
        let cmds = global_state_commands(&scene, "Fireface UFX", None, &flags);
        assert!(has(&cmds, GBus::Input, 1, &|c| matches!(c, ChannelControl::PlayChannel(2))));
        assert!(has(&cmds, GBus::Output, 1, &|c| matches!(c, ChannelControl::PlayChannel(4))));

        // Digiface USB outputs carry only the loopback bit of
        // the three gated output fields.
        let cmds = global_state_commands(&scene, "Digiface USB", None, &flags);
        assert!(has(&cmds, GBus::Output, 0, &|c| matches!(c, ChannelControl::Loopback(_))));
        assert!(!has(&cmds, GBus::Output, 0, &|c| matches!(c, ChannelControl::RefLevel(_))));
        assert!(!has(&cmds, GBus::Output, 0, &|c| matches!(c, ChannelControl::FxReturn(_))));

        // Babyface-classic output 2 carries fxreturn bit 18 of
        // its `0x40100` mask, and neither reflevel nor loopback.
        let cmds = global_state_commands(&scene, "Babyface-classic", None, &flags);
        assert!(has(&cmds, GBus::Output, 2, &|c| matches!(c, ChannelControl::FxReturn(_))));
        assert!(!has(&cmds, GBus::Output, 2, &|c| matches!(c, ChannelControl::RefLevel(_))));
        assert!(!has(&cmds, GBus::Output, 2, &|c| matches!(c, ChannelControl::Loopback(_))));

        // Output gain carries bit 28, version-gated on UCX II
        // at words above `0x1b`.
        let cmds = global_state_commands(&scene, "Fireface UCX II", Some(0x1b), &flags);
        assert!(!has(&cmds, GBus::Output, 0, &|c| matches!(c, ChannelControl::Gain(_))));
        let cmds = global_state_commands(&scene, "Fireface UCX II", Some(0x1c), &flags);
        assert!(has(&cmds, GBus::Output, 0, &|c| matches!(c, ChannelControl::Gain(_))));
    }

    #[test]
    fn global_pfl_feedback_only_while_pfl_replaces_solo() {
        let mut scene = split_pan_scene();
        let has_pfl = |scene: &Scene, bus: GBus, channel: usize| {
            global_state_commands(scene, "Fireface UCX", None, &[(false, false, false); 4])
                .iter()
                .any(|c| matches!(c,
                    GlobalCommand::Channel { bus: b, channel: ch, control: ChannelControl::Pfl(_) }
                    if *b == bus && *ch == channel))
        };
        // Live Mode off: no pfl feedback on any channel.
        scene.settings.pfl_mode = false;
        assert!(!has_pfl(&scene, GBus::Input, 0));
        assert!(!has_pfl(&scene, GBus::Playback, 0));
        // Live Mode on: pfl feedback on input and playback, never output.
        scene.settings.pfl_mode = true;
        assert!(has_pfl(&scene, GBus::Input, 0));
        assert!(has_pfl(&scene, GBus::Playback, 0));
        assert!(!has_pfl(&scene, GBus::Output, 0));
    }

    #[test]
    fn global_eq_feedback_has_no_band2_type() {
        let mut scene = split_pan_scene();
        if let Some(input) = scene.inputs.first_mut() {
            input.eq = Some(InputEq::default());
        }
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &[(false, false, false); 4]);
        let band_type = |band: usize| {
            cmds.iter().any(|c| matches!(c,
                GlobalCommand::Channel { control: ChannelControl::Eq(EqControl::BandType { band: b, .. }), .. }
                if *b == band))
        };
        assert!(band_type(1));
        assert!(band_type(3));
        assert!(!band_type(2));
    }

    #[test]
    fn global_echo_feedback_sends_the_high_cut() {
        let mut scene = split_pan_scene();
        scene.settings.echo = Some(totalcontrol_core::channel::Echo {
            high_cut: 3,
            ..Default::default()
        });
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &[(false, false, false); 4]);
        assert!(cmds.iter().any(|c| matches!(c,
            GlobalCommand::Echo(FxControl::HighCut(v)) if (*v - 3.0).abs() < 0.001)));
    }

    #[test]
    fn global_controlroom_feedback_sends_talkback() {
        let mut scene = split_pan_scene();
        scene.settings.talkback_active = true;
        let cmds = global_state_commands(&scene, "Fireface UCX", None, &[(false, false, false); 4]);
        assert!(cmds.iter().any(|c| matches!(c,
            GlobalCommand::ControlRoom(ControlRoomControl::Talkback(true)))));
    }

    #[test]
    fn sendsubmix_selects_the_submix_for_channel_volume() {
        let scene = split_pan_scene();
        let mut rec = Recorder::new("Fireface UCX");
        let mut actions = Vec::new();
        let mut submix = 0usize;
        let mut slot = 0usize;
        translate_global(
            &GlobalCommand::Send(SendControl::SendSubmix { submix: 9, mode: 1 }),
            &scene,
            &mut rec,
            &mut actions,
            &mut submix,
            &mut slot,
        );
        translate_global(
            &GlobalCommand::Channel {
                bus: GBus::Playback,
                channel: 2,
                control: ChannelControl::Volume(-6.0),
            },
            &scene,
            &mut rec,
            &mut actions,
            &mut submix,
            &mut slot,
        );
        let expected =
            totalcontrol_link::payload::cell_record(9, 2, true, 0, -6.0);
        assert!(
            rec.records.contains(&expected),
            "playback volume must land on the /sendsubmix-selected block 9"
        );
    }
}
