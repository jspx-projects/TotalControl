//! The controller engine: decode, dispatch and feedback, one path for every
//! definition file. See `TOTALCONTROL-CONTROLLER-SPEC.md` §8.
//!
//! The engine is map-driven. The Mackie codec primitives in
//! [`crate::mackie`] supply the byte parser, the fader curve, the handshake
//! and the feedback encoders; the definition file supplies every address,
//! action and option.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use crate::program_keys::{encoder_code_for_slot, ProgramKeysConfig};
use crate::ChannelId;

use super::message::{EncoderStep, SurfaceMessage as Message};
use crate::controllers::settings::ControllerValue;
use crate::controllers::mackie::{
    self, fader_to_gain, MackieAction, MackieNav, MidiEvent, StripFeedback, Window, STRIPS,
};
use crate::controllers::osc_rme::{fader_db, Bus, RmeToggle};

use super::expr::Vars;
use super::map::{Argument, Class, ControllerMap, Expanded, Kind, Mode};

/// One decoded control event. `expanded` indexes [`ControllerMap::expanded`].
#[derive(Debug, Clone, PartialEq)]
pub enum ControlEvent {
    Press { expanded: usize },
    Release { expanded: usize },
    Value { expanded: usize, raw: u16, decoded: Decoded },
}

/// A decoded value: a normalized position, relative steps, or the raw byte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decoded {
    Position(f32),
    Steps(i32),
    Raw(u32),
}

/// Per-instance engine state. The navigation and parser live in `nav` for
/// the surface shape; a remote uses the encoder fields.
#[derive(Debug, Clone)]
pub struct InstanceState {
    pub nav: MackieNav,
    pub encoder_target: String,
    pub cc_pair_msb: HashMap<(u8, u8), u8>,
    pub pressed: HashSet<usize>,
    pub last_recall: Option<Instant>,
    pub feedback: FeedbackCache,
    /// ARC USB packed-mode state: last full key mask (bits 0..14 =
    /// keys 1..15, bit 15 = footswitch), whether packed mode was
    /// detected, and the last LED mask sent in packed format.
    pub arc_packed_mask: u16,
    pub arc_packed_mode: bool,
    pub arc_led_mask: u16,
    /// PC-bank encoder-target code selected by a class-3 key
    /// (0 = the bank default applies).
    pub arc_enc_selected: i16,
    /// Push-Or hold counts per command code (session state).
    pub arc_pc_hold_counts: HashMap<i16, u16>,
}

impl Default for InstanceState {
    fn default() -> Self {
        Self {
            nav: MackieNav::default(),
            encoder_target: "main".into(),
            cc_pair_msb: HashMap::new(),
            pressed: HashSet::new(),
            last_recall: None,
            feedback: FeedbackCache::default(),
            arc_packed_mask: 0,
            arc_packed_mode: false,
            arc_led_mask: 0,
            arc_enc_selected: 0,
            arc_pc_hold_counts: HashMap::new(),
        }
    }
}

impl InstanceState {
    /// Reset the connection state on close or reconnect.
    pub fn reset_connection(&mut self) {
        self.nav.online = false;
        self.nav.parser = Default::default();
        self.pressed.clear();
        self.cc_pair_msb.clear();
        self.arc_packed_mask = 0;
        self.arc_packed_mode = false;
        self.arc_led_mask = 0;
        self.arc_enc_selected = 0;
        self.arc_pc_hold_counts.clear();
        self.feedback = FeedbackCache::default();
    }
}

// ---- decode ---------------------------------------------------------------

fn lookup(map: &ControllerMap, class: Class, ch: u8, addr: u8) -> Option<usize> {
    map.decode
        .get(&(class, Some(ch), addr))
        .or_else(|| map.decode.get(&(class, None, addr)))
        .copied()
}

/// Decode one parsed MIDI event into control events. SysEx and realtime are
/// handled by [`sysex`] and the caller.
pub fn decode(map: &ControllerMap, state: &mut InstanceState, ev: &MidiEvent) -> Vec<ControlEvent> {
    let mut out = Vec::new();
    let value_event = |ei: usize, raw: u16, out: &mut Vec<ControlEvent>| {
        let exp = &map.expanded[ei];
        let control = &map.controls[exp.control];
        let decoded = decode_value(map, control.value.as_deref(), raw);
        out.push(ControlEvent::Value { expanded: ei, raw, decoded });
    };
    match ev {
        MidiEvent::NoteOn { ch, note, vel } => {
            let Some(ei) = lookup(map, Class::Note, *ch + 1, *note) else {
                return out;
            };
            let control = &map.controls[map.expanded[ei].control];
            if control.is_value() {
                value_event(ei, u16::from(*vel), &mut out);
            } else if *vel >= control.press_threshold() {
                out.push(ControlEvent::Press { expanded: ei });
            } else {
                out.push(ControlEvent::Release { expanded: ei });
            }
        }
        MidiEvent::NoteOff { ch, note } => {
            if let Some(ei) = lookup(map, Class::Note, *ch + 1, *note) {
                if !map.controls[map.expanded[ei].control].is_value() {
                    out.push(ControlEvent::Release { expanded: ei });
                }
            }
        }
        MidiEvent::Cc { ch, cc, val } => {
            let Some(ei) = lookup(map, Class::Cc, *ch + 1, *cc) else {
                return out;
            };
            let exp = &map.expanded[ei];
            let control = &map.controls[exp.control];
            if control.kind == Kind::CcPair {
                let base = exp.cc.unwrap_or(0);
                if *cc == base {
                    // MSB: hold it until the LSB arrives.
                    state.cc_pair_msb.insert((*ch, base), *val);
                } else {
                    let msb = state.cc_pair_msb.get(&(*ch, base)).copied().unwrap_or(0);
                    let raw = (u16::from(msb) << 7) | u16::from(*val & 0x7f);
                    value_event(ei, raw, &mut out);
                }
            } else if control.is_value() {
                value_event(ei, u16::from(*val), &mut out);
            } else if *val >= control.press_threshold() {
                out.push(ControlEvent::Press { expanded: ei });
            } else {
                out.push(ControlEvent::Release { expanded: ei });
            }
        }
        MidiEvent::PitchBend { ch, value } => {
            if let Some(ei) = lookup(map, Class::PitchBend, *ch + 1, 0) {
                value_event(ei, *value, &mut out);
            }
        }
        MidiEvent::ChannelPressure { ch, val } => {
            if let Some(ei) = lookup(map, Class::ChannelPressure, *ch + 1, 0) {
                value_event(ei, u16::from(*val), &mut out);
            }
        }
        MidiEvent::PolyAftertouch { status, note, val } => {
            // ARC USB packed mode (the TotalMix FX default format):
            // one 3-byte message carries the full key state plus an
            // encoder delta.  Status byte: 101 F K15 s2 s1 s0 (F =
            // footswitch down, K15 = key 15 down, s = signed 3-bit
            // encoder delta -4..+3).  Note byte: keys 8-14 bits.
            // Val byte: keys 1-7 bits.  Translated into the same
            // press/release/value events the note format produces.
            if map.id == "rme_arc_usb" {
                state.arc_packed_mode = true;
                let s = status & 0x07;
                let steps = if s & 4 != 0 {
                    i32::from(s) - 8
                } else {
                    i32::from(s)
                };
                let mut mask: u16 = u16::from(val & 0x7f)
                    | (u16::from(note & 0x7f) << 7)
                    | (u16::from((status >> 3) & 1) << 14);
                if status & 0x10 != 0 {
                    mask |= 1 << 15;
                }
                let changed = mask ^ state.arc_packed_mask;
                state.arc_packed_mask = mask;
                for index in 0..16u8 {
                    let bit = 1u16 << index;
                    if changed & bit == 0 {
                        continue;
                    }
                    let note_no = if index < 15 { 0x36 + index } else { 0x45 };
                    let Some(ei) = lookup(map, Class::Note, 1, note_no) else {
                        continue;
                    };
                    let control = &map.controls[map.expanded[ei].control];
                    let rising = mask & bit != 0;
                    if control.is_value() {
                        value_event(ei, if rising { 0x7f } else { 0 }, &mut out);
                    } else if rising {
                        out.push(ControlEvent::Press { expanded: ei });
                    } else {
                        out.push(ControlEvent::Release { expanded: ei });
                    }
                }
                if steps != 0 {
                    if let Some(ei) = lookup(map, Class::Cc, 1, 16) {
                        out.push(ControlEvent::Value {
                            expanded: ei,
                            raw: 0,
                            decoded: Decoded::Steps(steps),
                        });
                    }
                }
            }
        }
        MidiEvent::SysEx(data) => {
            for (ci, pattern) in &map.sysex_patterns {
                if data.len() != pattern.len() {
                    continue;
                }
                if pattern
                    .iter()
                    .zip(data.iter())
                    .all(|(p, b)| p.map(|v| v == *b).unwrap_or(true))
                {
                    let control = &map.controls[*ci];
                    let raw = control
                        .value_byte
                        .and_then(|i| data.get(i))
                        .copied()
                        .unwrap_or(0);
                    // A pattern control has one expanded instance.
                    if let Some(ei) = map.expanded.iter().position(|e| e.control == *ci) {
                        value_event(ei, u16::from(raw), &mut out);
                    }
                    break;
                }
            }
        }
        MidiEvent::Realtime(_) => {}
    }
    out
}

fn decode_value(map: &ControllerMap, encoding: Option<&str>, raw: u16) -> Decoded {
    let Some(enc) = encoding.and_then(|name| map.numeric.get(name)) else {
        return Decoded::Raw(u32::from(raw));
    };
    match enc.encoding.as_deref() {
        Some("absolute_7bit") => Decoded::Position(f32::from(raw) / 127.0),
        Some("absolute_14bit") => {
            let v = if enc.order.as_deref() == Some("high_first") {
                ((raw & 0x7f) << 7) | (raw >> 7)
            } else {
                raw
            };
            Decoded::Position(f32::from(v) / 16383.0)
        }
        Some("relative_7bit") => {
            let v = raw as u8;
            let steps = if v >= 65 {
                -i32::from(v - 64)
            } else {
                i32::from(v.min(63))
            };
            Decoded::Steps(steps)
        }
        Some("relative_signed_bit") => {
            let v = raw as u8;
            let mut mag = i32::from(v & 0x3f);
            if let Some(max) = enc.max_step {
                mag = mag.min(i32::from(max));
            }
            Decoded::Steps(if v & 0x40 != 0 { -mag } else { mag })
        }
        Some("relative_low_nibble") => {
            let v = raw as u8;
            let mag = i32::from(v & 0x0f);
            Decoded::Steps(if v & 0x40 != 0 { -mag } else { mag })
        }
        _ => Decoded::Raw(u32::from(raw)),
    }
}

// ---- dispatch -------------------------------------------------------------

/// Everything dispatch needs from the confirmed model, built by the app.
pub struct DispatchCtx<'a> {
    pub window: Window,
    pub out_window: Window,
    pub counts: [usize; 3],
    pub strip_counts: [usize; 3],
    pub submix_count: usize,
    pub values: &'a BTreeMap<String, ControllerValue>,
    pub assignments: &'a BTreeMap<String, String>,
    pub external_input: bool,
    pub selected_pair: Option<usize>,
    /// Stored ARC USB Settings assignments (PC bank), when the
    /// caller serves them.  When present for the `rme_arc_usb`
    /// definition they replace the definition-file assignments.
    pub arc_pc: Option<&'a ProgramKeysConfig>,
    /// Whether a unit is served; the `offline` usage value disables
    /// the PC-connected ARC USB while no unit is online.
    pub arc_device_online: bool,
}

/// The resolved argument of one event.
#[derive(Debug, Clone)]
enum Arg {
    Int(i64),
    Text(String),
    None,
}

fn resolve_arg(
    map: &ControllerMap,
    control: &super::map::Control,
    exp: &Expanded,
    raw: u16,
    values: &BTreeMap<String, ControllerValue>,
) -> Arg {
    match &control.argument {
        Some(Argument::Int(v)) => Arg::Int(*v),
        Some(Argument::Text(t)) => Arg::Text(t.clone()),
        Some(Argument::OptionRef { option }) => {
            Arg::Text(map.option_choice(values, option))
        }
        Some(Argument::Expr { .. }) => {
            let vars = Vars {
                channel: i64::from(exp.channel.unwrap_or(1)),
                note: i64::from(exp.note.unwrap_or(0)),
                cc: i64::from(exp.cc.unwrap_or(0)),
                value: i64::from(raw),
                strip: exp.index as i64,
            };
            match map.exprs.get(&exp.control) {
                Some(expr) => Arg::Int(expr.eval(&vars)),
                None => Arg::None,
            }
        }
        None => Arg::Int(exp.index as i64),
    }
}

fn arg_int(arg: &Arg) -> i64 {
    match arg {
        Arg::Int(v) => *v,
        _ => 0,
    }
}

fn strip_out(nav: &MackieNav, cid: ChannelId) -> usize {
    match cid {
        ChannelId::Output(i) => i,
        _ => nav.submix,
    }
}

fn fader_message(nav: &MackieNav, cid: ChannelId, p: f32) -> Message {
    if nav.trim && !matches!(cid, ChannelId::Output(_)) {
        Message::TrimChanged(cid, fader_db(p))
    } else {
        Message::VolumeChanged(cid, strip_out(nav, cid), fader_to_gain(p))
    }
}

fn row_len(counts: [usize; 3], bus: Bus) -> usize {
    match bus {
        Bus::Input => counts[0],
        Bus::Playback => counts[1],
        Bus::Output => counts[2],
    }
}

fn shift_bank(nav: &mut MackieNav, strip_counts: [usize; 3], delta: isize) {
    let last = row_len(strip_counts, nav.bus).saturating_sub(1);
    nav.bank = (nav.bank as isize + delta).clamp(0, last as isize) as usize;
}

fn set_bus(nav: &mut MackieNav, strip_counts: [usize; 3], bus: Bus) {
    nav.bus = bus;
    let last = row_len(strip_counts, bus).saturating_sub(1);
    nav.bank = nav.bank.min(last);
}

/// Whether the control is momentary for the current option values.
fn effective_mode(
    map: &ControllerMap,
    control: &super::map::Control,
    values: &BTreeMap<String, ControllerValue>,
) -> Mode {
    if let Some(mo) = &control.mode_option {
        if map.option_choice(values, &mo.key) == mo.value {
            return Mode::Momentary;
        }
    }
    control.mode
}

/// Dispatch one control event into ordinary mixer messages. Navigation
/// changes mutate `state.nav`; the caller detects them and refreshes the
/// feedback.
pub fn dispatch(
    map: &ControllerMap,
    state: &mut InstanceState,
    ctx: &DispatchCtx<'_>,
    ev: &ControlEvent,
) -> Vec<Message> {
    let (ei, raw) = match ev {
        ControlEvent::Press { expanded } | ControlEvent::Release { expanded } => (*expanded, 0),
        ControlEvent::Value { expanded, raw, .. } => (*expanded, *raw),
    };
    let exp = &map.expanded[ei];
    let control = &map.controls[exp.control];

    // With protocol support off only the simple controls work.
    if !map.protocol_on(ctx.values) && !control.simple {
        return Vec::new();
    }

    // Stored ARC USB Settings govern the ARC USB keys and encoder
    // when the caller serves them; the definition-file assignment
    // table then no longer applies to this surface.
    if map.id == "rme_arc_usb" {
        if let Some(cfg) = ctx.arc_pc {
            match ev {
                ControlEvent::Press { .. } => {
                    state.pressed.insert(ei);
                }
                ControlEvent::Release { .. } => {
                    state.pressed.remove(&ei);
                }
                ControlEvent::Value { .. } => {}
            }
            return dispatch_arc_pc(map, state, ctx, cfg, control, ev);
        }
    }

    // The assignment table overrides the shipped action.
    let assigned = map
        .assignment
        .as_ref()
        .filter(|a| a.controls.contains(&control.id))
        .and_then(|_| ctx.assignments.get(&control.id));
    let action = assigned.map(String::as_str).unwrap_or(&control.action);
    let arg = if assigned.is_some() {
        Arg::Int(exp.index as i64)
    } else {
        resolve_arg(map, control, exp, raw, ctx.values)
    };

    let mode = effective_mode(map, control, ctx.values);
    let nav = &mut state.nav;

    match ev {
        ControlEvent::Release { .. } => {
            state.pressed.remove(&ei);
            // SELECT hold state, for the SEL+DYN combination.
            if control.action == "strip_select" && exp.index < STRIPS {
                nav.sel_held[exp.index] = false;
            }
            if mode == Mode::Momentary {
                return momentary_set(action, &arg, false);
            }
            return Vec::new();
        }
        ControlEvent::Press { .. } => {
            state.pressed.insert(ei);
            if control.action == "strip_select" && exp.index < STRIPS {
                nav.sel_held[exp.index] = true;
            }
            if mode == Mode::Momentary {
                return momentary_set(action, &arg, true);
            }
        }
        ControlEvent::Value { .. } => {}
    }

    let decoded = match ev {
        ControlEvent::Value { decoded, .. } => *decoded,
        _ => Decoded::Raw(0),
    };
    let position = match decoded {
        Decoded::Position(p) => p,
        _ => 0.0,
    };
    let index = exp.index;
    let strip = |i: usize| -> Option<ChannelId> { ctx.window.get(i).copied().flatten() };

    match action {
        "none" => Vec::new(),
        "strip_volume" => strip(index)
            .map(|cid| vec![fader_message(nav, cid, position)])
            .unwrap_or_default(),
        "master_volume" => vec![Message::RmeMasterVolume(fader_to_gain(position))],
        "strip_pan" => {
            let Decoded::Steps(steps) = decoded else {
                return Vec::new();
            };
            if steps == 0 {
                return Vec::new();
            }
            let Some(cid) = strip(index) else {
                return Vec::new();
            };
            vec![Message::MackiePanNudge(cid, strip_out(nav, cid), (steps * 5) as i16)]
        }
        "strip_pan_center" => strip(index)
            .map(|cid| vec![Message::PanChanged(cid, strip_out(nav, cid), 0)])
            .unwrap_or_default(),
        "strip_mute" => strip(index)
            .map(|cid| vec![Message::RmeToggle(RmeToggle::Mute(cid))])
            .unwrap_or_default(),
        "strip_solo" => strip(index)
            .map(|cid| vec![Message::RmeToggle(RmeToggle::Solo(cid))])
            .unwrap_or_default(),
        "strip_select" => strip(index)
            .map(|cid| vec![Message::RmeSelect(cid, true)])
            .unwrap_or_default(),
        "submix_select" => {
            let any_row = map.behaviour_on(ctx.values, "submix_any_row");
            if !any_row && nav.bus != Bus::Output {
                return Vec::new();
            }
            let Some(ChannelId::Output(i)) = ctx.out_window.get(index).copied().flatten() else {
                return Vec::new();
            };
            let pair = i / 2;
            if pair < ctx.submix_count.max(1) {
                nav.submix = pair;
                vec![Message::SelectOutput(pair)]
            } else {
                Vec::new()
            }
        }
        "submix_select_index" => {
            let idx = arg_int(&arg) as usize;
            if idx < ctx.submix_count.max(1) {
                nav.submix = idx;
                vec![Message::SelectOutput(idx)]
            } else {
                Vec::new()
            }
        }
        "navigate" => {
            let Arg::Text(dir) = &arg else {
                return Vec::new();
            };
            match dir.as_str() {
                "bank_left" => shift_bank(nav, ctx.strip_counts, -(STRIPS as isize)),
                "bank_right" => shift_bank(nav, ctx.strip_counts, STRIPS as isize),
                "channel_left" => shift_bank(nav, ctx.strip_counts, -1),
                "channel_right" => shift_bank(nav, ctx.strip_counts, 1),
                "row_up" => set_bus(
                    nav,
                    ctx.strip_counts,
                    match nav.bus {
                        Bus::Input => Bus::Output,
                        Bus::Playback => Bus::Input,
                        Bus::Output => Bus::Playback,
                    },
                ),
                "row_down" => set_bus(
                    nav,
                    ctx.strip_counts,
                    match nav.bus {
                        Bus::Input => Bus::Playback,
                        Bus::Playback => Bus::Output,
                        Bus::Output => Bus::Input,
                    },
                ),
                _ => {}
            }
            Vec::new()
        }
        "trim_mode" => {
            nav.trim = !nav.trim;
            Vec::new()
        }
        "trim_on" => {
            nav.trim = true;
            Vec::new()
        }
        "trim_off" => {
            nav.trim = false;
            Vec::new()
        }
        "snapshot" => vec![Message::SnapshotClicked(arg_int(&arg) as u8)],
        "dim" => vec![Message::RmeToggle(RmeToggle::MainDim)],
        "mono" => vec![Message::RmeToggle(RmeToggle::MainMono)],
        "talkback" => vec![Message::RmeToggle(RmeToggle::MainTalkback)],
        "speaker_b" => vec![Message::RmeToggle(RmeToggle::MainSpeakerB)],
        "external_input" => vec![Message::ExternalInput(!ctx.external_input)],
        "recall_volume" => {
            state.last_recall = Some(Instant::now());
            vec![Message::ControlRoomRecall]
        }
        "mute_main" | "master_mute" => vec![Message::MackieAction(MackieAction::MasterMute)],
        "master_solo" => vec![Message::MackieAction(MackieAction::MasterSolo)],
        "global_mute" => vec![Message::RmeToggle(RmeToggle::GlobalMute)],
        "global_solo" => vec![Message::RmeToggle(RmeToggle::GlobalSolo)],
        "cue_main" => vec![Message::MackieAction(MackieAction::CueMainOut)],
        "select_cue_main" => vec![
            Message::MackieAction(MackieAction::SelectMainOut),
            Message::MackieAction(MackieAction::CueMainOut),
        ],
        "cue_phones" => {
            let slot = (arg_int(&arg) - 1).max(0) as usize;
            vec![Message::MackieAction(MackieAction::CuePhones(slot))]
        }
        "input_gain" => vec![Message::Gain(arg_int(&arg) as usize, u32::from(raw))],
        "row_fader" => {
            let idx = arg_int(&arg) as usize;
            let row = idx / 64;
            let ch = idx % 64;
            let bus = match row {
                0 => Bus::Input,
                1 => Bus::Playback,
                _ => Bus::Output,
            };
            if row > 2 || ch >= row_len(ctx.counts, bus) {
                return Vec::new();
            }
            let cid = match bus {
                Bus::Input => ChannelId::Input(ch),
                Bus::Playback => ChannelId::Playback(ch),
                Bus::Output => ChannelId::Output(ch),
            };
            if nav.trim && row != 2 {
                vec![Message::TrimChanged(cid, fader_db(position))]
            } else {
                vec![Message::VolumeChanged(cid, strip_out(nav, cid), fader_to_gain(position))]
            }
        }
        "encoder_target" => {
            if let Arg::Text(t) = &arg {
                if super::map::ENCODER_TARGETS.contains(&t.as_str()) {
                    state.encoder_target = t.clone();
                }
            }
            Vec::new()
        }
        "encoder_target_volume" => {
            let Decoded::Steps(steps) = decoded else {
                return Vec::new();
            };
            if steps == 0 {
                return Vec::new();
            }
            let mode = match map.option_choice(ctx.values, "encoder_step").as_str() {
                "fine" => EncoderStep::Snap(0.1),
                _ => EncoderStep::Table,
            };
            let target = if map.behaviour_on(ctx.values, "encoder_follows_selection") {
                match ctx.selected_pair {
                    Some(_) => "selected".to_string(),
                    None => state.encoder_target.clone(),
                }
            } else {
                state.encoder_target.clone()
            };
            if target == "none" {
                return Vec::new();
            }
            vec![Message::EncoderNudge { target, steps, mode }]
        }
        "layout_preset" => vec![Message::LayoutClicked(arg_int(&arg) as u8)],
        // Unavailable actions: inert until the model carries them.
        _ => Vec::new(),
    }
}

/// The direct set messages of a momentary control.
fn momentary_set(action: &str, _arg: &Arg, on: bool) -> Vec<Message> {
    match action {
        "dim" => vec![Message::Dim(on)],
        "mono" => vec![Message::ControlRoomMono(on)],
        "talkback" => vec![Message::TalkbackChanged(on)],
        "speaker_b" => vec![Message::SpeakerB(on)],
        "external_input" => vec![Message::ExternalInput(on)],
        _ => Vec::new(),
    }
}

/// The reference Default encoder function's position table: entry 0 is
/// a sentinel, entries 1.. are the fader grid from +6 dB down. Spacings
/// over entries 1..=54 are 0.5 dB near 0 dB widening to 3.0 dB at the
/// bottom; there is no escalation counter, the step size is a function
/// of the current value.
const ARC_ENCODER_TABLE: [f32; 65] = [
    0.0, 6.0, 5.0, 4.5, 4.0, 3.5, 3.0, 2.5, 2.0, 1.5, 1.0, 0.5, 0.0, -0.5, -1.0, -1.5, -2.0, -2.5,
    -3.0, -3.5, -4.0, -4.5, -5.0, -6.0, -7.0, -8.0, -9.0, -10.0, -11.0, -12.0, -13.0, -14.0, -15.0,
    -16.5, -18.0, -19.5, -21.0, -22.5, -24.0, -25.5, -27.5, -29.5, -31.5, -33.5, -35.5, -38.0,
    -40.5, -43.0, -45.5, -48.5, -51.5, -54.5, -57.5, -60.5, -63.5, -66.0, -70.0, -71.0, -72.0,
    -73.0, -74.0, -75.0, -76.0, -77.0, -78.0,
];

/// The new volume in dB after an ARC encoder turn, under one step law.
/// `steps` is the signed aggregated detent count. The result is clamped
/// to the fader range −65..+6 dB; −65 is the muted floor.
pub fn arc_encoder_db(current_db: f32, steps: i32, mode: EncoderStep) -> f32 {
    let target = match mode {
        EncoderStep::Table => {
            // Binary search for the table position of the current value:
            // keep a candidate bit while the midpoint of the candidate
            // cell exceeds the current value.
            let mut idx: i32 = if current_db < -15.75 { 0x20 } else { 0 };
            for bit in [0x10, 0x08, 0x04, 0x02, 0x01] {
                let cand = idx | bit;
                let mid = (ARC_ENCODER_TABLE[cand as usize]
                    + ARC_ENCODER_TABLE[cand as usize + 1])
                    * 0.5;
                if mid > current_db {
                    idx = cand;
                }
            }
            let idx = idx.min(54);
            let idx = (idx - steps).max(0);
            ARC_ENCODER_TABLE[idx as usize + 1]
        }
        EncoderStep::Snap(step) => {
            let v = (current_db + steps as f32 * step) / step;
            let r = if v >= 0.0 {
                (v + 0.5).floor()
            } else {
                (v - 0.5).ceil()
            };
            r * step
        }
    };
    target.clamp(-65.0, 6.0)
}

// ---- ARC USB Settings (PC bank) dispatch -----------------------------------
//
// When stored assignments are served, keys 1-15, the footswitch and
// the encoder of the `rme_arc_usb` definition execute through the
// dialog assignment of their row (command code + mode), mirroring
// the shared ProgramKeys executor's mode law for the codes the
// engine's message vocabulary can carry.  Snapshots and layouts,
// which the device-level executor cannot run, execute here through
// the ordinary snapshot/layout messages.  Codes with no engine
// message (groups, transport, mic-gain encoder targets) stay inert,
// as they were under the definition-file assignments.

/// PC-bank row index of an ARC USB control id (keys 1-15, footswitch).
fn arc_pc_row(control_id: &str) -> Option<usize> {
    if control_id == "footswitch" {
        return Some(15);
    }
    let number: usize = control_id.strip_prefix("key")?.parse().ok()?;
    (1..=15).contains(&number).then_some(number - 1)
}

/// Encoder target name of a class-3 volume code.
fn arc_pc_enc_target(code: i16) -> Option<&'static str> {
    Some(match code {
        -80 => "phones1",
        -81 => "phones2",
        -82 => "phones3",
        -83 => "phones4",
        -85 | -86 | -89 => "main",
        _ => return None,
    })
}

/// The toggle message of a boolean command code, if the engine has one.
fn arc_pc_toggle(code: i16, external_input: bool) -> Option<Message> {
    Some(match code {
        1 => Message::RmeToggle(RmeToggle::GlobalMute),
        2 => Message::RmeToggle(RmeToggle::GlobalSolo),
        23 => Message::RmeToggle(RmeToggle::MainSpeakerB),
        26 => Message::RmeToggle(RmeToggle::MainDim),
        32 => Message::RmeToggle(RmeToggle::MainMuteFx),
        34 => Message::RmeToggle(RmeToggle::MainMono),
        36 => Message::ExternalInput(!external_input),
        39 => Message::RmeToggle(RmeToggle::MainTalkback),
        44 => Message::RmeToggle(RmeToggle::ReverbEnable),
        58 => Message::RmeToggle(RmeToggle::EchoEnable),
        -30 => Message::MackieAction(MackieAction::MasterMute),
        _ => return None,
    })
}

/// The direct set message of a boolean command code, if the engine
/// has one (the five Control Room booleans).
fn arc_pc_set(code: i16, on: bool) -> Option<Message> {
    Some(match code {
        23 => Message::SpeakerB(on),
        26 => Message::Dim(on),
        34 => Message::ControlRoomMono(on),
        36 => Message::ExternalInput(on),
        39 => Message::TalkbackChanged(on),
        _ => return None,
    })
}

/// Execute one boolean command under its key mode.
///
/// The hold modes count overlapping presses per code.  This copy
/// counts every increment edge: the dispatch context carries no
/// live device value, so an external change mid-hold is not
/// observed here, unlike the shared executor.
fn arc_pc_bool(
    code: i16,
    mode: u8,
    rising: bool,
    external_input: bool,
    state: &mut InstanceState,
) -> Vec<Message> {
    match mode {
        0 => {
            // Toggle.
            if rising {
                arc_pc_toggle(code, external_input).into_iter().collect()
            } else {
                Vec::new()
            }
        }
        1 => {
            // Enable.
            if rising {
                arc_pc_set(code, true).into_iter().collect()
            } else {
                Vec::new()
            }
        }
        2 => {
            // Disable.
            if rising {
                arc_pc_set(code, false).into_iter().collect()
            } else {
                Vec::new()
            }
        }
        3 => {
            // Push: on while pressed.
            arc_pc_set(code, rising).into_iter().collect()
        }
        4 if rising => {
            let count = state.arc_pc_hold_counts.entry(code).or_insert(0);
            *count = count.saturating_add(1);
            arc_pc_set(code, true).into_iter().collect()
        }
        4 => arc_pc_hold_release(code, state),
        5 => {
            // Push-Off: off while pressed, on on release.
            arc_pc_set(code, !rising).into_iter().collect()
        }
        6 if !rising => {
            let count = state.arc_pc_hold_counts.entry(code).or_insert(0);
            *count = count.saturating_add(1);
            arc_pc_set(code, true).into_iter().collect()
        }
        6 => arc_pc_hold_release(code, state),
        _ => {
            // A mode above 6 resolves as Toggle.
            if rising {
                arc_pc_toggle(code, external_input).into_iter().collect()
            } else {
                Vec::new()
            }
        }
    }
}

/// Decrement-edge resolution of a hold mode in this copy.
fn arc_pc_hold_release(code: i16, state: &mut InstanceState) -> Vec<Message> {
    let count = state.arc_pc_hold_counts.entry(code).or_insert(0);
    if *count > 0 {
        *count -= 1;
    }
    if *count == 0 {
        arc_pc_set(code, false).into_iter().collect()
    } else {
        Vec::new()
    }
}

/// Dispatch one ARC USB event through the stored PC-bank assignments.
fn dispatch_arc_pc(
    _map: &ControllerMap,
    state: &mut InstanceState,
    ctx: &DispatchCtx<'_>,
    cfg: &ProgramKeysConfig,
    control: &super::map::Control,
    ev: &ControlEvent,
) -> Vec<Message> {
    // Usage gate (PC-connected source only): 1 ignores the remote,
    // 2 disables it while no unit is online.
    match cfg.usage.as_str() {
        "ignore" => return Vec::new(),
        "offline" if !ctx.arc_device_online => return Vec::new(),
        _ => {}
    }
    if control.id == "encoder" {
        let decoded = match ev {
            ControlEvent::Value { decoded, .. } => *decoded,
            _ => return Vec::new(),
        };
        let Decoded::Steps(steps) = decoded else {
            return Vec::new();
        };
        if steps == 0 {
            return Vec::new();
        }
        let code = if state.arc_enc_selected != 0 {
            state.arc_enc_selected
        } else {
            encoder_code_for_slot(&cfg.encoder_function).unwrap_or(-89)
        };
        let Some(target) = arc_pc_enc_target(code) else {
            return Vec::new();
        };
        let mode = match code {
            -85 => EncoderStep::Snap(0.1),
            -86 => EncoderStep::Snap(0.5),
            _ => EncoderStep::Table,
        };
        return vec![Message::EncoderNudge {
            target: target.to_string(),
            steps,
            mode,
        }];
    }
    let Some(row) = arc_pc_row(&control.id) else {
        return Vec::new();
    };
    let Some(assignment) = cfg.pc.get(row).copied() else {
        return Vec::new();
    };
    let code = assignment.code;
    let mode = assignment.mode;
    let rising = matches!(ev, ControlEvent::Press { .. });
    // Class-3 encoder-target selection (Volume Phones/Main keys).
    if arc_pc_enc_target(code).is_some() {
        let default_target = encoder_code_for_slot(&cfg.encoder_function)
            .and_then(arc_pc_enc_target)
            .unwrap_or("main");
        let select = |state: &mut InstanceState| {
            state.arc_enc_selected = code;
            if let Some(t) = arc_pc_enc_target(code) {
                state.encoder_target = t.to_string();
            }
        };
        let clear = |state: &mut InstanceState| {
            state.arc_enc_selected = 0;
            state.encoder_target = default_target.to_string();
        };
        if mode == 1 {
            // Push Enc.: select while pressed.
            if rising {
                select(state);
            } else {
                clear(state);
            }
        } else if rising {
            if state.arc_enc_selected == code {
                clear(state);
            } else {
                select(state);
            }
        }
        return Vec::new();
    }
    match code {
        -1 => Vec::new(),
        -27..=-20 if rising => {
            vec![Message::SnapshotClicked((-code - 19) as u8)]
        }
        -65..=-60 if rising => {
            vec![Message::LayoutClicked((-code - 59) as u8)]
        }
        -14 if rising => vec![Message::MackieAction(MackieAction::CueMainOut)],
        -13..=-10 if rising => {
            vec![Message::MackieAction(MackieAction::CuePhones(
                (-code - 10) as usize,
            ))]
        }
        -34 if rising => {
            state.last_recall = Some(Instant::now());
            vec![Message::ControlRoomRecall]
        }
        -46 if rising => vec![Message::Undo],
        -47 if rising => vec![Message::Redo],
        1 | 2 | 23 | 26 | 32 | 34 | 36 | 39 | 44 | 58 | -30 => {
            arc_pc_bool(code, mode, rising, ctx.external_input, state)
        }
        _ => {
            if rising {
                log::debug!("arc pc: code {code} has no engine executor");
            }
            Vec::new()
        }
    }
}

/// The LED state of one assigned command code.
fn arc_pc_code_state(
    code: i16,
    state: &InstanceState,
    ctx: &FeedbackCtx<'_>,
    cfg: &ProgramKeysConfig,
) -> bool {
    match code {
        23 => ctx.main.speaker_b,
        26 => ctx.main.dim,
        34 => ctx.main.mono,
        36 => ctx.external_input,
        39 => ctx.main.talkback,
        -30 => ctx.main.mute,
        -27..=-20 => ctx.snapshot_current == Some((-code - 19) as u8),
        -83..=-80 | -85 | -86 | -89 => {
            let effective = if state.arc_enc_selected != 0 {
                state.arc_enc_selected
            } else {
                encoder_code_for_slot(&cfg.encoder_function).unwrap_or(-89)
            };
            effective == code
        }
        _ => false,
    }
}

/// Packed LED mask from the stored PC-bank assignments.
fn arc_pc_led_mask(
    state: &InstanceState,
    ctx: &FeedbackCtx<'_>,
    cfg: &ProgramKeysConfig,
) -> u16 {
    let mut mask = 0u16;
    for (index, assignment) in cfg.pc.iter().take(16).enumerate() {
        if arc_pc_code_state(assignment.code, state, ctx, cfg) {
            mask |= 1u16 << index;
        }
    }
    mask
}

// ---- SysEx handshake --------------------------------------------------------

/// The messages to send when a port opens.
pub fn on_open(map: &ControllerMap) -> Vec<Vec<u8>> {
    if map.extra.handshake.as_deref() == Some("mackie") {
        vec![mackie::device_query(), mackie::version_request()]
    } else {
        Vec::new()
    }
}

/// The message to send when a port closes.
pub fn on_close(map: &ControllerMap) -> Option<Vec<u8>> {
    (map.extra.handshake.as_deref() == Some("mackie")).then(|| mackie::go_offline())
}

/// The outcome of one inbound SysEx message.
pub enum SysexOutcome {
    /// Not a handshake message.
    Ignored,
    /// Send these bytes back.
    Reply(Vec<u8>),
    /// The surface confirmed the connection.
    Online,
}

/// Handle the handshake SysEx of the definition. The challenge reply is
/// built here; the app owns the output queue.
pub fn sysex(map: &ControllerMap, state: &mut InstanceState, data: &[u8]) -> SysexOutcome {
    if map.extra.handshake.as_deref() != Some("mackie") {
        return SysexOutcome::Ignored;
    }
    match mackie::parse_sysex_command(data) {
        Some(mackie::SysexCommand::ConnectionQuery { serial, challenge }) => {
            state.nav.serial = serial;
            state.nav.online = false;
            SysexOutcome::Reply(mackie::host_connection_reply(&serial, &challenge))
        }
        Some(mackie::SysexCommand::DeviceQuery) => {
            SysexOutcome::Reply(mackie::device_query())
        }
        Some(mackie::SysexCommand::ConnectionConfirm) => {
            state.nav.online = true;
            SysexOutcome::Online
        }
        Some(mackie::SysexCommand::ConnectionError) => {
            log::warn!("controller: surface reported a connection error");
            SysexOutcome::Ignored
        }
        Some(mackie::SysexCommand::VersionReply) | None => SysexOutcome::Ignored,
    }
}

/// Whether the event is the loopback-detection note of this definition.
pub fn is_loopback(map: &ControllerMap, ev: &MidiEvent) -> bool {
    let MidiEvent::NoteOn { ch, note, vel } = ev else {
        return false;
    };
    map.feedback.iter().any(|fb| {
        fb.state == "loopback"
            && matches!(&fb.address.note, Some(super::map::NoteAddress::Num(n)) if *n == *note)
            && fb.address.channel.map(|c| c - 1 == *ch).unwrap_or(false)
            && map
                .numeric
                .get(&fb.value)
                .and_then(|n| n.value)
                .map(|v| v == *vel)
                .unwrap_or(false)
    })
}

/// The loopback note bytes and period, when the definition carries one.
pub fn loopback(map: &ControllerMap) -> Option<(Vec<u8>, u64)> {
    let fb = map.feedback.iter().find(|fb| fb.state == "loopback")?;
    let note = match &fb.address.note {
        Some(super::map::NoteAddress::Num(n)) => *n,
        _ => return None,
    };
    let ch = fb.address.channel.unwrap_or(1) - 1;
    let vel = map.numeric.get(&fb.value)?.value?;
    Some((mackie::note_on(ch, note, vel).to_vec(), fb.period_ms.unwrap_or(500)))
}

// ---- feedback ---------------------------------------------------------------

/// The Control Room flags the feedback states read.
#[derive(Debug, Clone, Copy, Default)]
pub struct MainFlags {
    pub dim: bool,
    pub talkback: bool,
    pub mono: bool,
    pub speaker_b: bool,
    pub mute: bool,
    pub solo: bool,
    pub rude_solo: bool,
}

/// The snapshot slot a surface lights: the current slot (`slot`,
/// one-based; 0 = none selected) while the mixer still matches it.
/// Currency is selected and not dirty — once any edit diverges from
/// the slot, no key lights. One law for every executor (TCS, GUI,
/// OSC feedback) feeding [`FeedbackCtx::snapshot_current`].
pub fn snapshot_currency(slot: u8, dirty: bool) -> Option<u8> {
    if slot == 0 || dirty {
        None
    } else {
        Some(slot)
    }
}

/// Everything the feedback encoder needs for one refresh, built by the app.
pub struct FeedbackCtx<'a> {
    pub strips: [StripFeedback; STRIPS],
    pub master_fader: f32,
    pub main: MainFlags,
    pub trim: bool,
    pub external_input: bool,
    pub levels: [f32; STRIPS],
    pub over: [bool; STRIPS],
    pub row_name: &'static str,
    pub first_channel: usize,
    pub snapshot_current: Option<u8>,
    pub values: &'a BTreeMap<String, ControllerValue>,
    /// Stored ARC USB Settings assignments (PC bank) for the
    /// `rme_arc_usb` definition's LED derivation; see
    /// [`DispatchCtx::arc_pc`].
    pub arc_pc: Option<&'a ProgramKeysConfig>,
}

/// Last-sent feedback values, so a refresh only emits the deltas.
#[derive(Debug, Clone)]
pub struct FeedbackCache {
    values: HashMap<(usize, usize), u16>,
    lcd: [u8; 112],
    lcd_init: bool,
}

impl Default for FeedbackCache {
    fn default() -> Self {
        Self { values: HashMap::new(), lcd: [0; 112], lcd_init: false }
    }
}

const LCD_ROW: usize = 56;
const LCD_STRIP: usize = 7;

fn pad7(s: &str) -> [u8; LCD_STRIP] {
    let mut out = [b' '; LCD_STRIP];
    for (i, b) in s.bytes().take(LCD_STRIP).enumerate() {
        out[i] = if (0x20..0x7f).contains(&b) { b } else { b' ' };
    }
    out
}

/// The state of the action bound to a control, for `action_state` LEDs.
fn action_state(
    map: &ControllerMap,
    state: &InstanceState,
    ctx: &FeedbackCtx<'_>,
    control: &super::map::Control,
    exp: &Expanded,
) -> bool {
    if map.id == "rme_arc_usb" {
        if let Some(cfg) = ctx.arc_pc {
            return arc_pc_row(&control.id)
                .and_then(|row| cfg.pc.get(row).copied())
                .map(|a| arc_pc_code_state(a.code, state, ctx, cfg))
                .unwrap_or(false);
        }
    }
    let arg = resolve_arg(map, control, exp, 0, ctx.values);
    let index = exp.index;
    match control.action.as_str() {
        "dim" => ctx.main.dim,
        "mono" => ctx.main.mono,
        "talkback" => ctx.main.talkback,
        "speaker_b" => ctx.main.speaker_b,
        "external_input" => ctx.external_input,
        "mute_main" | "master_mute" => ctx.main.mute,
        "master_solo" => ctx.main.solo,
        "trim_mode" | "trim_on" | "trim_off" => ctx.trim,
        "snapshot" => ctx.snapshot_current == Some(arg_int(&arg) as u8),
        "encoder_target" => match &arg {
            Arg::Text(t) => &state.encoder_target == t,
            _ => false,
        },
        "strip_mute" => ctx.strips.get(index).map(|s| s.mute).unwrap_or(false),
        "strip_solo" => ctx.strips.get(index).map(|s| s.solo).unwrap_or(false),
        "strip_select" => ctx.strips.get(index).map(|s| s.select).unwrap_or(false),
        "submix_select" => ctx.strips.get(index).map(|s| s.rec).unwrap_or(false),
        _ => false,
    }
}

/// One feedback value as the wire byte(s) carry it.
enum FbValue {
    Bool(bool),
    Position(f32),
    Pan(i8),
    Meter(u8),
}

fn state_value(
    map: &ControllerMap,
    state: &InstanceState,
    ctx: &FeedbackCtx<'_>,
    fb: &super::map::Feedback,
    exp: Option<&Expanded>,
    index: usize,
) -> Option<FbValue> {
    match fb.state.as_str() {
        "action_state" => {
            let exp = exp?;
            let control = &map.controls[exp.control];
            Some(FbValue::Bool(action_state(map, state, ctx, control, exp)))
        }
        "strip.mute" => Some(FbValue::Bool(ctx.strips.get(index)?.mute)),
        "strip.solo" => Some(FbValue::Bool(ctx.strips.get(index)?.solo)),
        "strip.select" => Some(FbValue::Bool(ctx.strips.get(index)?.select)),
        "strip.rec" => Some(FbValue::Bool(ctx.strips.get(index)?.rec)),
        "strip.fader" => Some(FbValue::Position(ctx.strips.get(index)?.fader)),
        "strip.pan" => Some(FbValue::Pan(ctx.strips.get(index)?.pan)),
        "master.fader" => Some(FbValue::Position(ctx.master_fader)),
        "main.dim" => Some(FbValue::Bool(ctx.main.dim)),
        "main.talkback" => Some(FbValue::Bool(ctx.main.talkback)),
        "main.mono" => Some(FbValue::Bool(ctx.main.mono)),
        "main.speaker_b" => Some(FbValue::Bool(ctx.main.speaker_b)),
        "main.mute" => Some(FbValue::Bool(ctx.main.mute)),
        "main.solo" => Some(FbValue::Bool(ctx.main.solo)),
        "main.rude_solo" => Some(FbValue::Bool(ctx.main.rude_solo)),
        "nav.trim" => Some(FbValue::Bool(ctx.trim)),
        "meter" => {
            let db = ctx.levels.get(index).copied().unwrap_or(-100.0);
            let mut nib = mackie::meter_nibble(db);
            if ctx.over.get(index).copied().unwrap_or(false) {
                nib = 0x0e;
            }
            Some(FbValue::Meter(nib))
        }
        _ => None,
    }
}

/// Encode the changed feedback into `out`. Emits nothing when the surface
/// already shows everything. The LCD and the periodic loopback note are
/// part of the same loop; meters run at their own rate through
/// [`refresh_meters`].
pub fn refresh(
    map: &ControllerMap,
    state: &mut InstanceState,
    ctx: &FeedbackCtx<'_>,
    out: &mut Vec<u8>,
) {
    // ARC USB packed mode: LEDs go out as one packed 0xA7/0xAF
    // state message (keys 1-7 in byte 2, keys 8-14 plus key 15 in
    // byte 1/status), diffed against the last mask sent.  The ARC
    // definition has this single feedback entry.
    if map.id == "rme_arc_usb" && state.arc_packed_mode {
        let Some(fb) = map
            .feedback
            .iter()
            .find(|fb| fb.state == "action_state" && fb.kind == Kind::Note)
        else {
            return;
        };
        if let Some(opt) = &fb.enabled_by {
            if !map.option_bool(ctx.values, opt) {
                return;
            }
        }
        let mask = match ctx.arc_pc {
            Some(cfg) => arc_pc_led_mask(state, ctx, cfg),
            None => arc_packed_led_mask(map, state, ctx, fb),
        };
        if mask != state.arc_led_mask {
            state.arc_led_mask = mask;
            out.extend_from_slice(&[
                0xa7 | (((mask >> 14) & 1) as u8) << 3,
                ((mask >> 7) & 0x7f) as u8,
                (mask & 0x7f) as u8,
            ]);
        }
        return;
    }
    for (fi, fb) in map.feedback.iter().enumerate() {
        if fb.state == "loopback" || fb.state == "meter" {
            continue;
        }
        if let Some(opt) = &fb.enabled_by {
            if !map.option_bool(ctx.values, opt) {
                continue;
            }
        }
        if fb.state == "lcd" {
            refresh_lcd(map, fb, state, ctx, out);
            continue;
        }
        let count = fb.address.expand.as_ref().map(|e| e.count).unwrap_or(1);
        // The "control" binding: one entry per expanded note control.
        let bound: Vec<usize> = if matches!(&fb.address.note, Some(super::map::NoteAddress::Text(t)) if t == "control")
        {
            map.expanded
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    let c = &map.controls[e.control];
                    c.kind == Kind::Note && !c.is_value()
                })
                .map(|(ei, _)| ei)
                .collect()
        } else {
            (0..count).collect()
        };
        for (index, ei) in bound.iter().copied().enumerate() {
            let control_bound = matches!(&fb.address.note, Some(super::map::NoteAddress::Text(t)) if t == "control");
            let exp = if control_bound { Some(&map.expanded[ei]) } else { None };
            let Some(value) = state_value(map, state, ctx, fb, exp, index) else {
                continue;
            };
            let ch = fb.address.channel.unwrap_or(1) - 1;
            let bytes: Vec<u8> = match (&value, fb.kind) {
                (FbValue::Bool(on), Kind::Note) => {
                    let Some(enc) = map.boolean_encodings.get(&fb.value) else {
                        continue;
                    };
                    let v = if *on { &enc.on } else { &enc.off };
                    // A control-bound entry takes the control's own note;
                    // an expanded address entry counts from its base.
                    let note = match (&fb.address.note, exp) {
                        (Some(super::map::NoteAddress::Num(n)), _) => *n + index as u8,
                        (_, Some(e)) => e.note.unwrap_or(0),
                        _ => continue,
                    };
                    mackie::note_on(ch, note, v.velocity).to_vec()
                }
                (FbValue::Position(p), Kind::PitchBend) => {
                    let v = (p.clamp(0.0, 1.0) * 16383.0).round() as u16;
                    let key = (fi, index);
                    if state.feedback.values.get(&key) == Some(&v) {
                        continue;
                    }
                    state.feedback.values.insert(key, v);
                    let channel = fb.address.channel.unwrap_or(1) - 1 + index as u8;
                    mackie::pitch_bend(channel, v).to_vec()
                }
                (FbValue::Pan(pan), Kind::Cc) => {
                    // ring_position: the single-dot position only.
                    let val = mackie::ring_value(*pan);
                    let key = (fi, index);
                    if state.feedback.values.get(&key) == Some(&u16::from(val)) {
                        continue;
                    }
                    state.feedback.values.insert(key, u16::from(val));
                    let cc = fb.address.cc.unwrap_or(48) + index as u8;
                    mackie::control_change(ch, cc, val).to_vec()
                }
                _ => continue,
            };
            // Bool LEDs diff on the velocity byte the encoding chose.
            if let FbValue::Bool(_) = &value {
                let vel = u16::from(bytes[2]);
                let key = (fi, index);
                if state.feedback.values.get(&key) == Some(&vel) {
                    continue;
                }
                state.feedback.values.insert(key, vel);
            }
            out.extend_from_slice(&bytes);
        }
    }
}


/// LED mask (bits 0..14 = keys 1..15) for the ARC USB packed format,
/// from the same action-state values the note format lights.
fn arc_packed_led_mask(
    map: &ControllerMap,
    state: &InstanceState,
    ctx: &FeedbackCtx<'_>,
    fb: &super::map::Feedback,
) -> u16 {
    let mut mask = 0u16;
    let mut index = 0usize;
    for exp in &map.expanded {
        let control = &map.controls[exp.control];
        if control.kind != Kind::Note || control.is_value() {
            continue;
        }
        if let Some(FbValue::Bool(on)) = state_value(map, state, ctx, fb, Some(exp), index) {
            if on {
                if let Some(note) = exp.note {
                    if (0x36..=0x44).contains(&note) {
                        mask |= 1u16 << (note - 0x36);
                    }
                }
            }
        }
        index += 1;
    }
    mask
}

/// Meter feedback at the entry's rate: channel pressure, strip in the high
/// nibble when `index_nibble` says so.
pub fn refresh_meters(
    map: &ControllerMap,
    state: &mut InstanceState,
    ctx: &FeedbackCtx<'_>,
    out: &mut Vec<u8>,
) {
    for (fi, fb) in map.feedback.iter().enumerate() {
        if fb.state != "meter" {
            continue;
        }
        if let Some(opt) = &fb.enabled_by {
            if !map.option_bool(ctx.values, opt) {
                continue;
            }
        }
        let count = fb.address.expand.as_ref().map(|e| e.count).unwrap_or(1);
        let ch = fb.address.channel.unwrap_or(1) - 1;
        let high_nibble = fb.address.index_nibble.as_deref() == Some("high");
        for index in 0..count {
            let Some(FbValue::Meter(nib)) = state_value(map, state, ctx, fb, None, index) else {
                continue;
            };
            let key = (fi, index);
            if state.feedback.values.get(&key) == Some(&u16::from(nib)) {
                continue;
            }
            state.feedback.values.insert(key, u16::from(nib));
            let val = if high_nibble { (index as u8) << 4 | nib } else { nib };
            out.extend_from_slice(&mackie::channel_pressure(ch, val));
        }
    }
}

fn refresh_lcd(
    map: &ControllerMap,
    fb: &super::map::Feedback,
    state: &mut InstanceState,
    ctx: &FeedbackCtx<'_>,
    out: &mut Vec<u8>,
) {
    let full = map.behaviour_on(ctx.values, "full_lcd");
    let send_names = map.behaviour_on(ctx.values, "send_user_names");
    let mut lcd = [b' '; LCD_ROW * 2];
    if full {
        for (i, strip) in ctx.strips.iter().enumerate() {
            let name = if send_names { strip.name.as_str() } else { "" };
            lcd[i * LCD_STRIP..(i + 1) * LCD_STRIP].copy_from_slice(&pad7(name));
            lcd[LCD_ROW + i * LCD_STRIP..LCD_ROW + (i + 1) * LCD_STRIP]
                .copy_from_slice(&pad7(&strip.value));
        }
    } else {
        let brief = format!("{} {}", ctx.row_name, ctx.first_channel);
        for (i, b) in brief.bytes().take(LCD_ROW).enumerate() {
            lcd[i] = b;
        }
    }
    if !state.feedback.lcd_init {
        state.feedback.lcd = [u8::MAX; 112];
        state.feedback.lcd_init = true;
    }
    // The SysEx header comes from the definition.
    let header: Vec<u8> = fb
        .address
        .header
        .as_deref()
        .unwrap_or("f0 00 00 66 14 12")
        .split_whitespace()
        .filter_map(|t| u8::from_str_radix(t, 16).ok())
        .collect();
    // Only write the runs that changed, one SysEx per contiguous run.
    let mut i = 0;
    while i < lcd.len() {
        if lcd[i] != state.feedback.lcd[i] {
            let start = i;
            while i < lcd.len() && lcd[i] != state.feedback.lcd[i] && i - start < LCD_ROW {
                i += 1;
            }
            let mut msg = header.clone();
            msg.push(start.min(111) as u8);
            for &b in &lcd[start..i] {
                if msg.len() >= 118 {
                    break;
                }
                msg.push(b & 0x7f);
            }
            msg.push(0xf7);
            out.extend_from_slice(&msg);
            state.feedback.lcd[start..i].copy_from_slice(&lcd[start..i]);
        } else {
            i += 1;
        }
    }
}
#[cfg(test)]
mod snapshot_currency_tests {
    use super::snapshot_currency;

    #[test]
    fn the_table_law_steps_by_position() {
        use super::arc_encoder_db;
        use crate::controllers::message::EncoderStep;
        // 0.5 dB spacings near 0 dB.
        assert_eq!(arc_encoder_db(0.0, 1, EncoderStep::Table), 0.5);
        assert_eq!(arc_encoder_db(0.0, -1, EncoderStep::Table), -0.5);
        // Wider spacings further down: −20 dB steps by 2 dB.
        assert_eq!(arc_encoder_db(-20.0, 1, EncoderStep::Table), -18.0);
        assert_eq!(arc_encoder_db(-20.0, -1, EncoderStep::Table), -21.0);
        // 3 dB spacing in the −48.5 region.
        assert_eq!(arc_encoder_db(-48.5, 1, EncoderStep::Table), -45.5);
        assert_eq!(arc_encoder_db(-48.5, -1, EncoderStep::Table), -51.5);
        // Multiple detents jump multiple entries.
        assert_eq!(arc_encoder_db(0.0, 3, EncoderStep::Table), 1.5);
        // The muted floor steps up to the first table entry above it.
        assert_eq!(arc_encoder_db(-65.0, 1, EncoderStep::Table), -63.5);
        // Clamped at the top and at the muted floor.
        assert_eq!(arc_encoder_db(6.0, 1, EncoderStep::Table), 6.0);
        assert_eq!(arc_encoder_db(-63.5, -1, EncoderStep::Table), -65.0);
    }

    #[test]
    fn the_snap_laws_round_to_their_grid() {
        use super::arc_encoder_db;
        use crate::controllers::message::EncoderStep;
        assert_eq!(arc_encoder_db(-20.3, 1, EncoderStep::Snap(0.5)), -20.0);
        assert_eq!(arc_encoder_db(-20.3, -1, EncoderStep::Snap(0.5)), -21.0);
        assert_eq!(arc_encoder_db(-20.34, 1, EncoderStep::Snap(0.1)), -20.2);
        assert_eq!(arc_encoder_db(5.9, 2, EncoderStep::Snap(0.5)), 6.0);
        assert_eq!(arc_encoder_db(-64.9, -1, EncoderStep::Snap(0.1)), -65.0);
    }

    #[test]
    fn currency_is_selected_and_not_dirty() {
        assert_eq!(snapshot_currency(0, false), None, "no slot selected");
        assert_eq!(snapshot_currency(3, false), Some(3), "selected, mix matches");
        assert_eq!(snapshot_currency(3, true), None, "selected but edited");
        assert_eq!(snapshot_currency(0, true), None);
    }
}
