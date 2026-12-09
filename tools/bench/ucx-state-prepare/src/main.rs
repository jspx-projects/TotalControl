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

use std::collections::HashMap;
use std::time::Duration;

use totalcontrol_core::fireface::{Fireface, Model, UcxDump};
use totalcontrol_core::RmeDevice;
use totalcontrol_server::backend::Backend;
use totalcontrol_server::core_backend::CoreBackend;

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
    dev.state_words().clone()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args
        .next()
        .expect("prepare_state|prepare_spec|restore_state");
    let mut card = 2;
    let state_path;
    let backup_path;
    let case: String;
    match mode.as_str() {
        "prepare_state" => {
            state_path = args.next().expect("state path");
            backup_path = args.next().expect("backup path");
            case = args.next().expect("case");
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
            }
        }
        "prepare_spec" => {
            state_path = args.next().expect("state path");
            backup_path = args.next().expect("backup path");
            case = args.next().expect("spec path");
            if let Some(value) = args.next() {
                card = value.parse().expect("card");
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
            backend.load_live_state(&state).expect("load state");
            backend.flush_writes().expect("flush restore");
            println!("restored {state_path}");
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
    backend.load_live_state(&state).expect("load state");
    if mode == "prepare_spec" {
        let text = std::fs::read_to_string(&case).expect("read spec");
        let spec: serde_json::Value = serde_json::from_str(&text).expect("spec json");
        for step in spec.as_array().expect("spec array") {
            if let Some(cell) = step.get("cell") {
                let block = cell["block"].as_u64().unwrap_or(0) as u8;
                let source = cell["source"].as_u64().expect("cell source") as u8;
                let dest = cell["dest"].as_u64().expect("cell dest") as u8;
                let level = cell["level"].as_f64().expect("cell level") as f32;
                let pan = cell["pan"].as_f64().unwrap_or(0.0) as f32;
                backend.apply(&[
                    (
                        totalcontrol_server::state_map::cell_key(source, dest, 0, block),
                        totalcontrol_server::record::f32_value(level),
                    ),
                    (
                        totalcontrol_server::state_map::cell_key(source, dest, 1, block),
                        totalcontrol_server::record::f32_value(pan),
                    ),
                ]);
            } else if let Some(link) = step.get("link_input") {
                let pair = link["pair"].as_u64().expect("link pair") as usize;
                let on = link["on"].as_bool().expect("link on");
                backend.apply(&[(
                    totalcontrol_server::state_map::channel_key(0, (pair * 2) as u8, 0x0000, 0),
                    totalcontrol_server::record::f32_value(if on { 1.0 } else { 0.0 }),
                )]);
            } else if let Some(link) = step.get("link_output") {
                let pair = link["pair"].as_u64().expect("link pair") as usize;
                let on = link["on"].as_bool().expect("link on");
                backend.apply(&[(
                    totalcontrol_server::state_map::channel_key(2, (pair * 2) as u8, 0x0000, 0),
                    totalcontrol_server::record::f32_value(if on { 1.0 } else { 0.0 }),
                )]);
            } else if let Some(mute) = step.get("mute_input") {
                let channel = mute["channel"].as_u64().expect("mute channel") as u8;
                let on = mute["on"].as_bool().expect("mute on");
                backend.apply(&[(
                    totalcontrol_server::state_map::channel_key(0, channel, 0x0002, 0),
                    totalcontrol_server::record::f32_value(if on { 1.0 } else { 0.0 }),
                )]);
            } else {
                panic!("unknown spec step {step}");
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
            let key = totalcontrol_server::serialize::block3_key(0x002e);
            backend.apply(&[(key, totalcontrol_server::record::f32_value(200.0))]);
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
                totalcontrol_server::state_map::channel_key(0, channel as u8, property, 0)
            };
            backend.apply(&[(key(0, 0x0000), totalcontrol_server::record::f32_value(1.0))]);
            backend.apply(&[
                (key(0, 0x0016), totalcontrol_server::record::f32_value(1.0)),
                (key(0, 0x001b), totalcontrol_server::record::f32_value(6.0)),
                (key(0, 0x0025), totalcontrol_server::record::f32_value(1.0)),
                (key(0, 0x0029), totalcontrol_server::record::f32_value(3.0)),
            ]);
        }
        "record" => {
            let key = totalcontrol_server::state_map::channel_key(0, 0, 0x000f, 0);
            backend.apply(&[(key, totalcontrol_server::record::f32_value(1.0))]);
        }
        other => panic!("unknown case {other}"),
    }
    backend.flush_writes().expect("flush prepared state");
    let words = capture(backend.device_mut());
    print_dump(&words, &format!("prepared {case}"));
}
