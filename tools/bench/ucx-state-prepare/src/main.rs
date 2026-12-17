//! Prepare or restore the UCX state for a startup-card trial.
//!
//! `prepare_state` loads a typed TCS-state and applies one named case.
//! `prepare_spec` loads it and applies a JSON list of link, cell and mute
//! steps. `restore_state` loads the state without applying a difference.
//!
//! Usage:
//!   cargo run --release -- prepare_state <state> <backup> <case> [card]
//!   cargo run --release -- prepare_spec <state> <backup> <spec> [card]
//!   cargo run --release -- restore_state <state> [card]
//!   cargo run --release -- dump_words [card]
//!   cargo run --release -- write_words <card> <addr>=<value>...

use std::collections::HashMap;
use std::time::Duration;

use totalcontrol_core::fireface::device::dump_is_complete;
use totalcontrol_core::fireface::{Fireface, Model, UcxDump};
use totalcontrol_core::RmeDevice;
use totalcontrol::backend::Backend;
use totalcontrol::core_backend::CoreBackend;

fn raw(words: &HashMap<u16, u16>, addr: u16) -> String {
    words
        .get(&addr)
        .map(|value| format!("{value:04x}"))
        .unwrap_or_else(|| "----".into())
}

fn print_dump(words: &HashMap<u16, u16>, label: &str) {
    println!("{label}");
    println!(
        "  refs 0407={} 0507={} 0607={} 0707={} 1208={} 1308={} 1408={} 1508={} 1608={} 1708={} 1808={} 1908={}",
        raw(words, 0x0407),
        raw(words, 0x0507),
        raw(words, 0x0607),
        raw(words, 0x0707),
        raw(words, 0x1208),
        raw(words, 0x1308),
        raw(words, 0x1408),
        raw(words, 0x1508),
        raw(words, 0x1608),
        raw(words, 0x1708),
        raw(words, 0x1808),
        raw(words, 0x1908),
    );
    println!(
        "  input0 link={} eq_on={} eq_gain={} eq_slope={} dyn_on={} dyn_gain={} in1_link={} in1_eq_on={} in1_eq_gain={} in1_dyn_on={} in1_dyn_gain={} record0={} record1={}",
        raw(words, 0x0002),
        raw(words, 0x0040),
        raw(words, 0x0042),
        raw(words, 0x0022),
        raw(words, 0x0060),
        raw(words, 0x0061),
        raw(words, 0x0102),
        raw(words, 0x0140),
        raw(words, 0x0142),
        raw(words, 0x0160),
        raw(words, 0x0161),
        raw(words, 0x0003),
        raw(words, 0x0103),
    );
    let pairs = UcxDump::new(words.clone()).stored_input_mix();
    let phones: Vec<_> = pairs
        .iter()
        .filter(|(_, pair, _, _)| *pair == 0)
        .take(6)
        .map(|(input, _, level, pan)| format!("{input}:{level}/{pan}"))
        .collect();
    println!("  phones records {phones:?}");
}

fn open(card: i32) -> Fireface {
    let found = Fireface::enumerate()
        .into_iter()
        .find(|info| info.card == card && info.model == Model::Ucx)
        .expect("no UCX on that card");
    println!(
        "UCX card={} firmware={} transport={}",
        found.card,
        found.firmware,
        if found.iso { "ISO" } else { "interrupt" }
    );
    Fireface::open_identity(&found.identity()).expect("open UCX")
}

fn capture(dev: &mut Fireface) -> HashMap<u16, u16> {
    dev.flush_control_writes().expect("flush");
    dev.capture_state_dump(Duration::from_secs(4))
        .expect("state dump");
    let words = dev.state_words().clone();
    if !dump_is_complete(&words) {
        panic!(
            "incomplete state dump ({} words); refusing to report the prepared state",
            words.len()
        );
    }
    words
}

/// One validated spec step. Validation runs before the unit is opened, so
/// a malformed spec fails without touching hardware.
#[derive(Debug)]
enum Step {
    Cell {
        block: u8,
        source: u8,
        dest: u8,
        level: f32,
        pan: f32,
    },
    LinkInput {
        pair: usize,
        on: bool,
    },
    LinkOutput {
        pair: usize,
        on: bool,
    },
    MuteInput {
        channel: u8,
        on: bool,
    },
    SoloCell {
        block: u8,
        source: u8,
        dest: u8,
        on: bool,
    },
    TrimInput {
        channel: usize,
        db: f32,
    },
    NoTrim {
        output: usize,
        on: bool,
    },
}

fn field_u64(step: &serde_json::Value, key: &str, what: &str) -> Result<u64, String> {
    step.get(key)
        .and_then(|value| value.as_u64())
        .ok_or_else(|| format!("{what}: missing or non-integer {key}"))
}

fn field_bool(step: &serde_json::Value, key: &str, what: &str) -> Result<bool, String> {
    step.get(key)
        .and_then(|value| value.as_bool())
        .ok_or_else(|| format!("{what}: missing or non-boolean {key}"))
}

fn field_f64(step: &serde_json::Value, key: &str, what: &str) -> Result<f64, String> {
    step.get(key)
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("{what}: missing or non-finite {key}"))
}

fn ranged(value: u64, max: u64, what: &str) -> Result<u64, String> {
    if value > max {
        return Err(format!("{what}: {value} out of range 0..={max}"));
    }
    Ok(value)
}

/// Parse and validate a spec file into steps. Nothing here touches the
/// unit; `run.sh` relies on a bad spec failing before any write.
fn parse_spec(text: &str) -> Result<Vec<Step>, String> {
    let spec: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("spec is not JSON: {error}"))?;
    let array = spec
        .as_array()
        .ok_or_else(|| "spec must be a bare array of steps".to_string())?;
    let mut steps = Vec::new();
    for (index, step) in array.iter().enumerate() {
        let what = format!("step {index}");
        let object = step
            .as_object()
            .ok_or_else(|| format!("{what}: step must be an object"))?;
        if object.len() != 1 {
            return Err(format!("{what}: step must carry exactly one action"));
        }
        if let Some(cell) = step.get("cell") {
            let block = match cell.get("block") {
                Some(value) => ranged(
                    value
                        .as_u64()
                        .ok_or_else(|| format!("{what} cell: block must be an integer"))?,
                    1,
                    &format!("{what} cell block"),
                )?,
                None => 0,
            };
            let source = ranged(field_u64(cell, "source", &what)?, 17, &what)?;
            let dest = field_u64(cell, "dest", &what)?;
            if !(2..=19).contains(&dest) {
                return Err(format!("{what} cell dest: {dest} out of range 2..=19"));
            }
            let level = field_f64(cell, "level", &what)? as f32;
            if !(-300.0..=6.0).contains(&level) {
                return Err(format!("{what} cell level: {level} out of range -300..=6 dB"));
            }
            let pan = match cell.get("pan") {
                Some(_) => field_f64(cell, "pan", &what)? as f32,
                None => 0.0,
            };
            if !(-100.0..=100.0).contains(&pan) {
                return Err(format!("{what} cell pan: {pan} out of range -100..=100"));
            }
            steps.push(Step::Cell {
                block: block as u8,
                source: source as u8,
                dest: dest as u8,
                level,
                pan,
            });
        } else if let Some(link) = step.get("link_input") {
            steps.push(Step::LinkInput {
                pair: ranged(field_u64(link, "pair", &what)?, 8, &what)? as usize,
                on: field_bool(link, "on", &what)?,
            });
        } else if let Some(link) = step.get("link_output") {
            steps.push(Step::LinkOutput {
                pair: ranged(field_u64(link, "pair", &what)?, 8, &what)? as usize,
                on: field_bool(link, "on", &what)?,
            });
        } else if let Some(solo) = step.get("solo_cell") {
            let block = match solo.get("block") {
                Some(value) => ranged(
                    value
                        .as_u64()
                        .ok_or_else(|| format!("{what} solo_cell: block must be an integer"))?,
                    1,
                    &format!("{what} solo_cell block"),
                )?,
                None => 0,
            };
            let dest = field_u64(solo, "dest", &what)?;
            if !(2..=19).contains(&dest) {
                return Err(format!("{what} solo_cell dest: {dest} out of range 2..=19"));
            }
            steps.push(Step::SoloCell {
                block: block as u8,
                source: ranged(field_u64(solo, "source", &what)?, 17, &what)? as u8,
                dest: dest as u8,
                on: field_bool(solo, "on", &what)?,
            });
        } else if let Some(mute) = step.get("mute_input") {
            steps.push(Step::MuteInput {
                channel: ranged(field_u64(mute, "channel", &what)?, 17, &what)? as u8,
                on: field_bool(mute, "on", &what)?,
            });
        } else if let Some(trim) = step.get("trim_input") {
            let db = field_f64(trim, "db", &what)? as f32;
            if !(-65.0..=0.0).contains(&db) {
                return Err(format!("{what} trim db: {db} out of range -65..=0 dB"));
            }
            steps.push(Step::TrimInput {
                channel: ranged(field_u64(trim, "channel", &what)?, 17, &what)? as usize,
                db,
            });
        } else if let Some(no_trim) = step.get("no_trim") {
            steps.push(Step::NoTrim {
                output: ranged(field_u64(no_trim, "output", &what)?, 17, &what)? as usize,
                on: field_bool(no_trim, "on", &what)?,
            });
        } else {
            return Err(format!("{what}: unknown action in {step}"));
        }
    }
    Ok(steps)
}

const NAMED_CASES: [&str; 9] = [
    "none",
    "line_out_ref_0",
    "phones_ref_2",
    "reverb_pre_delay_200",
    "line_in_ref_58_0",
    "line_in_ref_58_1",
    "line_in_ref_58_2",
    "eq_pair",
    "record",
];

fn main() {
    env_logger::init();
    let mut args = std::env::args().skip(1);
    let mode = args
        .next()
        .expect("prepare_state|prepare_spec|restore_state");
    let mut card = 2;
    let state_path;
    let backup_path;
    let case: String;
    let mut steps: Vec<Step> = Vec::new();
    match mode.as_str() {
        "prepare_state" => {
            state_path = args.next().expect("state path");
            backup_path = args.next().expect("backup path");
            case = args.next().expect("case");
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
            }
            if !NAMED_CASES.contains(&case.as_str()) {
                eprintln!("unknown case {case}; expected one of {NAMED_CASES:?}");
                std::process::exit(2);
            }
        }
        "prepare_spec" => {
            state_path = args.next().expect("state path");
            backup_path = args.next().expect("backup path");
            case = args.next().expect("spec path");
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
            }
            // Validate the whole spec before the unit is opened or written.
            let text = match std::fs::read_to_string(&case) {
                Ok(text) => text,
                Err(error) => {
                    eprintln!("cannot read spec {case}: {error}");
                    std::process::exit(2);
                }
            };
            match parse_spec(&text) {
                Ok(parsed) => steps = parsed,
                Err(error) => {
                    eprintln!("invalid spec {case}: {error}");
                    std::process::exit(2);
                }
            }
        }
        "restore_state" => {
            state_path = args.next().expect("state path");
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
            }
            let state = std::fs::read(&state_path).expect("read state");
            let dev = open(card);
            let mut backend = CoreBackend::new(dev);
            let links = |backend: &CoreBackend<Fireface>| {
                (0..9)
                    .map(|pair| backend.device().output_linked(pair))
                    .collect::<Vec<_>>()
            };
            let settings = |backend: &CoreBackend<Fireface>| {
                let s = backend.device().settings();
                format!(
                    "main={:?} main_b={:?} phones={:?}/{:?}/{:?}/{:?}",
                    s.main_out, s.main_b_out, s.phones_out, s.phones_2_out, s.phones_3_out,
                    s.phones_4_out
                )
            };
            println!("settings before load: {}", settings(&backend));
            println!("output links before load: {:?}", links(&backend));
            // Mirror the server startup transition: capture the unit
            // state before any write so the load judges links and
            // monitor assignments against the unit, not defaults.
            backend.capture_pre_connect().expect("pre-connect capture");
            println!("output links after capture: {:?}", links(&backend));
            println!("settings after capture: {}", settings(&backend));
            backend.load_live_state(&state).expect("load state");
            println!("settings after load: {}", settings(&backend));
            println!("load_failure: {:?}", backend.load_failure());
            println!("output links after load: {:?}", links(&backend));
            // Server startup replays the cell store after the load. A
            // load alone skips hidden primary cells (a linked source's
            // odd member into a split destination), leaving the unit
            // short one send.
            let outcome = backend.write_full_mixer();
            println!("write_full_mixer outcome: {outcome:?}");
            backend.flush_writes().expect("flush restore");
            let words = capture(backend.device_mut());
            print_dump(&words, "restored");
            println!("restored {state_path}");
            return;
        }
        "dump_words" => {
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
            }
            let mut dev = open(card);
            let words = capture(&mut dev);
            for (addr, value) in words.iter().collect::<Vec<_>>() {
                println!("{addr:04x} {value:04x}");
            }
            return;
        }
        "write_words" => {
            // Raw word-only probe writes (no model): the caller dumps
            // before/after with dump_words to observe firmware effects.
            let card: i32 = args.next().expect("card").parse().expect("card");
            let parse = |text: &str| -> u16 {
                let text = text.strip_prefix("0x").unwrap_or(text);
                u16::from_str_radix(text, 16).expect("hex word")
            };
            let mut words = Vec::new();
            for pair in args {
                let (addr, value) = pair.split_once('=').expect("addr=value");
                words.push((parse(addr), parse(value)));
            }
            let hw = totalcontrol_core::fireface::Hwdep::open(card).expect("open hwdep");
            hw.write_words(&words).expect("write words");
            for (addr, value) in &words {
                println!("wrote {addr:04x} {value:04x}");
            }
            return;
        }
        "probe_pb_dump" => {
            let dev = open(card);
            let mut backend = CoreBackend::new(dev);
            let args: Vec<String> = std::env::args().collect();
            let src: u8 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(0);
            let dst: u8 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(2);
            let level: f32 = args.get(5).and_then(|v| v.parse().ok()).unwrap_or(-12.0);
            backend.apply(&[(
                totalcontrol::state_map::cell_key(src, dst, 0, 1),
                totalcontrol::record::f32_value(level),
            )]);
            backend.flush_writes().expect("flush probe write");
            let words = capture(backend.device_mut());
            for (addr, value) in words.iter().collect::<Vec<_>>() {
                println!("{addr:04x} {value:04x}");
            }
            return;
        }
        other => panic!("unknown mode {other}"),
    }

    let dev = open(card);
    let scene = dev.capture_scene();
    std::fs::write(&backup_path, scene.to_json().expect("scene json"))
        .expect("write backup");
    println!("backup {backup_path}");

    let mut backend = CoreBackend::new(dev);
    let state = std::fs::read(&state_path).expect("read state");
    backend.capture_pre_connect().expect("pre-connect capture");
    backend.load_live_state(&state).expect("load state");
    // The baseline must be the state the server startup would write,
    // including the full-mixer replay of hidden primary cells.
    backend.write_full_mixer();
    backend.flush_writes().expect("flush baseline");
    if mode == "prepare_spec" {
        for step in &steps {
            match *step {
                Step::Cell {
                    block,
                    source,
                    dest,
                    level,
                    pan,
                } => {
                    backend.apply(&[
                        (
                            totalcontrol::state_map::cell_key(source, dest, 0, block),
                            totalcontrol::record::f32_value(level),
                        ),
                        (
                            totalcontrol::state_map::cell_key(source, dest, 1, block),
                            totalcontrol::record::f32_value(pan),
                        ),
                    ]);
                }
                Step::LinkInput { pair, on } => {
                    backend.apply(&[(
                        totalcontrol::state_map::channel_key(
                            0,
                            (pair * 2) as u8,
                            0x0000,
                            0,
                        ),
                        totalcontrol::record::f32_value(if on { 1.0 } else { 0.0 }),
                    )]);
                }
                Step::LinkOutput { pair, on } => {
                    backend.apply(&[(
                        totalcontrol::state_map::channel_key(
                            2,
                            (pair * 2) as u8,
                            0x0000,
                            0,
                        ),
                        totalcontrol::record::f32_value(if on { 1.0 } else { 0.0 }),
                    )]);
                }
                Step::SoloCell {
                    block,
                    source,
                    dest,
                    on,
                } => {
                    let flags = if on { 64.0 } else { 0.0 };
                    backend.apply(&[(
                        totalcontrol::state_map::cell_key(source, dest, 2, block),
                        totalcontrol::record::f32_value(flags),
                    )]);
                }
                Step::MuteInput { channel, on } => {
                    backend.apply(&[(
                        totalcontrol::state_map::channel_key(0, channel, 0x0002, 0),
                        totalcontrol::record::f32_value(if on { 1.0 } else { 0.0 }),
                    )]);
                }
                Step::TrimInput { channel, db } => {
                    backend
                        .device_mut()
                        .set_trim(totalcontrol_core::ChannelId::Input(channel), db)
                        .expect("set trim");
                }
                Step::NoTrim { output, on } => {
                    backend
                        .device_mut()
                        .set_no_trim(output, on)
                        .expect("set no-trim");
                }
            }
        }
        backend.flush_writes().expect("flush spec");
        let words = capture(backend.device_mut());
        print_dump(&words, "prepared spec");
        return;
    }
    match case.as_str() {
        "none" => {}
        "line_out_ref_0" => {
            backend
                .device_mut()
                .set_line_out_ref(0)
                .expect("line out -10 dBV");
        }
        "phones_ref_2" => {
            backend
                .device_mut()
                .set_phones_ref(2)
                .expect("Phones Hi Gain");
        }
        "reverb_pre_delay_200" => {
            let key = totalcontrol::serialize::block3_key(0x002e);
            backend.apply(&[(key, totalcontrol::record::f32_value(200.0))]);
        }
        "line_in_ref_58_0" => {
            backend
                .device_mut()
                .set_line_in_ref_58(0)
                .expect("inputs 5-8 -10 dBV");
        }
        "line_in_ref_58_1" => {
            backend
                .device_mut()
                .set_line_in_ref_58(1)
                .expect("inputs 5-8 +4 dBu");
        }
        "line_in_ref_58_2" => {
            backend
                .device_mut()
                .set_line_in_ref_58(2)
                .expect("inputs 5-8 LoGain");
        }
        "eq_pair" => {
            let key = |channel: usize, property: u16| {
                totalcontrol::state_map::channel_key(0, channel as u8, property, 0)
            };
            backend.apply(&[(key(0, 0x0000), totalcontrol::record::f32_value(1.0))]);
            backend.apply(&[
                (key(0, 0x0016), totalcontrol::record::f32_value(1.0)),
                (key(0, 0x001b), totalcontrol::record::f32_value(6.0)),
                (key(0, 0x0025), totalcontrol::record::f32_value(1.0)),
                (key(0, 0x0029), totalcontrol::record::f32_value(3.0)),
            ]);
        }
        "record" => {
            let key = totalcontrol::state_map::channel_key(0, 0, 0x000f, 0);
            backend.apply(&[(key, totalcontrol::record::f32_value(1.0))]);
        }
        other => panic!("unknown case {other}"),
    }
    backend.flush_writes().expect("flush prepared state");
    let words = capture(backend.device_mut());
    print_dump(&words, &format!("prepared {case}"));
}
