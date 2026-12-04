//! Replay the measured Reset Mix trials through the TotalControl model.
//!
//! The host capture is local only. Point `RESET_TRANSITION_JSON` at the
//! local capture file and run:
//!
//! ```text
//! cargo test -p totalcontrol-server --test reset_replay -- --ignored --nocapture
//! ```
//!
//! Each trial carries the records sent to build the dirty state and the
//! records the host reported as changed after the reset. The replay applies
//! the same records to a fresh UCX model, applies the reset value, and
//! compares the model's postcondition with the host's.
//!
//! `REPLAY_ONLY` filters on the trial name (`value@trial`), for example
//! `REPLAY_ONLY=4000@`. `REPLAY_LIMIT` caps the number of trials.

use std::collections::BTreeMap;

use totalcontrol_core::mock::MockDevice;
use totalcontrol_server::backend::Backend;
use totalcontrol_server::core_backend::CoreBackend;
use totalcontrol_server::record::{decode_records, f32_value, value_f32, Key, Record, SEQUENCE_KEY};

const RESET_KEY: Key = [0x05, 0x00, 0x00, 0xd0];

fn parse_key_hex(text: &str) -> Key {
    let bytes = (0..4)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap())
        .collect::<Vec<_>>();
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn state(backend: &CoreBackend<MockDevice>) -> BTreeMap<Key, f32> {
    decode_records(&backend.blob())
        .into_iter()
        .filter(|(key, _)| *key != SEQUENCE_KEY)
        .map(|(key, value)| (key, value_f32(&value)))
        .collect()
}

/// The class name the probe uses, from the key's block nibble.
fn class(key: &Key) -> &'static str {
    match (key[3] >> 4) & 7 {
        0 => "input",
        1 => "playback",
        2 => "output",
        3 => "settings",
        4 => {
            if key[3] & 0x02 != 0 {
                "fader"
            } else {
                "cell"
            }
        }
        5 => "block5",
        6 => "block6",
        _ => "block7",
    }
}

fn property(key: &Key) -> u16 {
    key[0] as u16 | (key[1] as u16) << 8
}

/// A link record has property 0 and the family block in its kind nibble.
fn is_link(key: &Key) -> bool {
    property(key) == 0 && matches!((key[3] >> 4) & 7, 0..=2)
}

/// The block-5 session scalars: sequence, actions, monitor scalars and the
/// page scalar.  They are live session state, not records a Reset Mix owns.
fn is_block5_scalar(key: &Key) -> bool {
    if ((key[3] >> 4) & 7) != 5 {
        return false;
    }
    let property = property(key);
    property <= 0x0012 || property == 0x0032
}

fn key_block(key: &Key) -> u8 {
    (key[3] >> 4) & 7
}

fn is_cell(key: &Key) -> bool {
    key_block(key) == 4 && key[3] & 0x02 == 0
}

fn is_fader(key: &Key) -> bool {
    key_block(key) == 4 && key[3] & 0x02 != 0
}

fn is_channel(key: &Key) -> bool {
    key_block(key) <= 2
}

/// The subset of records one Reset Mix opcode owns.  A record outside this
/// set is dirty-state carry-over, not a reset postcondition.
fn is_owned(code: i64, key: &Key) -> bool {
    let property = property(key);
    let block = key_block(key);
    // A name is its NUL-terminated prefix.  The bytes after the terminator
    // are not reset-owned; the channel-name reset writes an empty prefix and
    // leaves the old suffix behind it.
    if block <= 2 && matches!(property, 0x0001 | 0x0101 | 0x0201 | 0x0301) {
        return false;
    }
    let channel = block <= 2;
    let field_pass = channel && (0x15..=0x2f).contains(&property);
    let input_extras =
        matches!(block, 0 | 1) && matches!(property, 0x0007 | 0x0008 | 0x0009 | 0x000b);
    let output_extras = block == 2 && matches!(property, 0x0003 | 0x0007);
    match code {
        4000 => is_fader(key),
        1000 | 2000 | 3000 => {
            is_cell(key) || (matches!(block, 0 | 1) && property == 0x0009)
        }
        1 | 7 => field_pass || input_extras || output_extras,
        4 | 5 | 6 => {
            (channel && property == 0) || is_cell(key) || is_fader(key)
        }
        // Block 5 carries host session state: the state scalars and the
        // opaque bytes after each name terminator.  The reset owns the
        // name prefix, which is a separate name action, not one state value.
        5002 => key_block(key) != 5,
        5003 => {
            field_pass
                || input_extras
                || output_extras
                || (block == 2 && property == 0x000c)
                || is_cell(key)
                || is_fader(key)
        }
        _ => true,
    }
}

fn clean(backend: &mut CoreBackend<MockDevice>) {
    backend.apply(&[(RESET_KEY, f32_value(5002.0))]);
}

fn apply_reset(backend: &mut CoreBackend<MockDevice>, value: f32) {
    // Total Reset does not write the separate Reset channel names action.
    backend.apply(&[(RESET_KEY, f32_value(value))]);
}

fn near(a: f32, b: f32) -> bool {
    if a.is_nan() || b.is_nan() {
        return a.is_nan() && b.is_nan();
    }
    (a - b).abs() <= 0.02
}

/// Exact equality for detecting a change; two NaN payloads are the same
/// state value here.
fn same(previous: Option<&f32>, value: f32) -> bool {
    previous.is_some_and(|previous| *previous == value || (previous.is_nan() && value.is_nan()))
}

#[derive(Default)]
struct Counts {
    host: usize,
    matched: usize,
    missing: usize,
    wrong: usize,
    extra: usize,
    /// A host postcondition equal to the value sent to build the dirty state.
    /// A large set can leave late deltas in the capture, so a mismatch on
    /// such a record is a capture artifact, not a model transition.
    suspect: usize,
    wrong_suspect: usize,
    clean_trials: usize,
    clean_host: usize,
    clean_matched: usize,
    /// Full post-reset state, when the capture carries `after`.
    state_host: usize,
    state_wrong: usize,
    state_missing: usize,
    state_extra: usize,
}

#[test]
#[ignore = "needs RESET_TRANSITION_JSON pointing at the local host capture"]
fn replay_measured_reset_transitions() {
    let path = std::env::var("RESET_TRANSITION_JSON")
        .expect("set RESET_TRANSITION_JSON to the local capture");
    let text = std::fs::read_to_string(&path).expect("read capture");
    let data: serde_json::Value = serde_json::from_str(&text).expect("parse capture");
    let only = std::env::var("REPLAY_ONLY").unwrap_or_default();
    let limit: usize = std::env::var("REPLAY_LIMIT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(usize::MAX);

    let mut per_value: BTreeMap<i64, Counts> = BTreeMap::new();
    let mut failure_classes: BTreeMap<(i64, &'static str, u16), usize> = BTreeMap::new();
    let mut examples: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut extra_classes: BTreeMap<(i64, &'static str, u16), usize> = BTreeMap::new();
    let mut state_fail_classes: BTreeMap<(i64, &'static str, u16), usize> = BTreeMap::new();
    let mut state_fail_samples: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut state_extra_classes: BTreeMap<(i64, &'static str, u16), usize> = BTreeMap::new();
    let mut extra_examples: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    let mut ran = 0;

    for (name, entry) in data.as_object().expect("object of trials") {
        if !only.is_empty() && !name.contains(&only) {
            continue;
        }
        if ran >= limit {
            break;
        }
        ran += 1;
        let value = entry["value"].as_f64().expect("value") as f32;
        let code = value.round() as i64;
        let counts = per_value.entry(code).or_default();

        let mut backend = CoreBackend::new(MockDevice::open_ucx().expect("mock opens"));
        clean(&mut backend);

        // An exact capture carries the fetched state before the reset.  It is
        // the true precondition: the sent dirty values are not the host state
        // because the host couples and clamps writes.  Without it, apply the
        // recorded dirty records; links go first, as the probe sent them.
        let dirty_object = entry["dirty_values"].as_object().expect("dirty_values");
        let mut dirty: Vec<Record> = dirty_object
            .iter()
            .map(|(key, value)| {
                (
                    parse_key_hex(key),
                    f32_value(value.as_f64().unwrap_or(f32::NAN as f64) as f32),
                )
            })
            .collect();
        let dirty_values: BTreeMap<Key, f32> = dirty
            .iter()
            .map(|(key, value)| (*key, value_f32(value)))
            .collect();
        if let Some(before_object) = entry.get("before").and_then(|value| value.as_object()) {
            let mut records: Vec<Record> = before_object
                .iter()
                .map(|(key, value)| {
                    (
                        parse_key_hex(key),
                        f32_value(value.as_f64().unwrap_or(f32::NAN as f64) as f32),
                    )
                })
                .collect();
            records.sort_by_key(|(key, _)| (!is_link(key), *key));
            // A captured host state is a saved state, not a sequence of live
            // setter actions.  Load it through the state path so derived Main
            // cells and the saved pan/cell order are reproduced.
            backend.load_state(&records);
        } else {
            dirty.sort_by_key(|(key, _)| (!is_link(key), *key));
            backend.apply(&dirty);
        }

        let before = state(&backend);
        apply_reset(&mut backend, value);
        let after = state(&backend);

        let mut td_changed: BTreeMap<Key, f32> = BTreeMap::new();
        for (key, value) in &after {
            if !same(before.get(key), *value) {
                td_changed.insert(*key, *value);
            }
        }

        let host_changed = entry["changed"].as_object().expect("changed");
        let mut trial_samples: BTreeMap<(&'static str, u16), String> = BTreeMap::new();
        for (key, value) in host_changed {
            let key = parse_key_hex(key);
            if is_block5_scalar(&key) || !is_owned(code, &key) {
                continue;
            }
            let expected = value.as_f64().unwrap_or(f32::NAN as f64) as f32;
            counts.host += 1;
            let suspect = dirty_values
                .get(&key)
                .is_some_and(|dirty| near(*dirty, expected));
            if suspect {
                counts.suspect += 1;
            }
            let mut mismatch = false;
            match after.get(&key) {
                Some(actual) if near(*actual, expected) => counts.matched += 1,
                Some(actual) => {
                    mismatch = true;
                    trial_samples.entry((class(&key), property(&key))).or_insert_with(|| {
                        format!(
                            "  WRONG   {:02x}{:02x}{:02x}{:02x} {} 0x{:04x}: host {expected} td {actual}",
                            key[0], key[1], key[2], key[3], class(&key), property(&key)
                        )
                    });
                }
                None => {
                    mismatch = true;
                    trial_samples.entry((class(&key), property(&key))).or_insert_with(|| {
                        format!(
                            "  MISSING {:02x}{:02x}{:02x}{:02x} {} 0x{:04x}: host {expected}",
                            key[0], key[1], key[2], key[3], class(&key), property(&key)
                        )
                    });
                }
            }
            if mismatch {
                if suspect {
                    counts.wrong_suspect += 1;
                } else {
                    counts.wrong += 1;
                    *failure_classes
                        .entry((code, class(&key), property(&key)))
                        .or_default() += 1;
                }
            }
        }
        // Records TD changed that the host did not report.
        let mut trial_extra: Vec<String> = Vec::new();
        for key in td_changed.keys() {
            if is_block5_scalar(key) || !is_owned(code, key) {
                continue;
            }
            let text = format!(
                "{:02x}{:02x}{:02x}{:02x}",
                key[0], key[1], key[2], key[3]
            );
            if !host_changed.contains_key(&text) {
                counts.extra += 1;
                *extra_classes
                    .entry((code, class(key), property(key)))
                    .or_default() += 1;
                if trial_extra.len() < 16 {
                    trial_extra.push(format!(
                        "  EXTRA   {:02x}{:02x}{:02x}{:02x} {} 0x{:04x}: td {}",
                        key[0],
                        key[1],
                        key[2],
                        key[3],
                        class(key),
                        property(key),
                        td_changed[key]
                    ));
                }
            }
        }
        // A full-state capture is the exact reference; compare every record.
        if let Some(host_after) = entry.get("after").and_then(|value| value.as_object()) {
            let mut host_keys = std::collections::BTreeSet::new();
            for (key, value) in host_after {
                let key = parse_key_hex(key);
                if is_block5_scalar(&key) || !is_owned(code, &key) {
                    continue;
                }
                host_keys.insert(key);
                let expected = value.as_f64().unwrap_or(f32::NAN as f64) as f32;
                counts.state_host += 1;
                match after.get(&key) {
                    Some(actual) if near(*actual, expected) => {}
                    Some(actual) => {
                        counts.state_wrong += 1;
                        *state_fail_classes
                            .entry((code, class(&key), property(&key)))
                            .or_default() += 1;
                        let samples = state_fail_samples.entry(code).or_default();
                        if samples.len() < 16 {
                            samples.push(format!(
                                "  WRONG   {:02x}{:02x}{:02x}{:02x} {} 0x{:04x}: host {expected} td {actual}",
                                key[0], key[1], key[2], key[3], class(&key), property(&key)
                            ));
                        }
                    }
                    None => {
                        counts.state_missing += 1;
                        *state_fail_classes
                            .entry((code, class(&key), property(&key)))
                            .or_default() += 1;
                        let samples = state_fail_samples.entry(code).or_default();
                        if samples.len() < 16 {
                            samples.push(format!(
                                "  MISSING {:02x}{:02x}{:02x}{:02x} {} 0x{:04x}: host {expected}",
                                key[0], key[1], key[2], key[3], class(&key), property(&key)
                            ));
                        }
                    }
                }
            }
            for key in after.keys() {
                if is_block5_scalar(key) || !is_owned(code, key) {
                    continue;
                }
                if !host_keys.contains(key) {
                    counts.state_extra += 1;
                    *state_extra_classes
                        .entry((code, class(key), property(key)))
                        .or_default() += 1;
                }
            }
        }
        // Keep one full trial per value for the diagnosis.
        let header = format!(
            "  (trial {name}; dirty {}; host changed {}; td changed {})",
            dirty_object.len(),
            host_changed.len(),
            td_changed.len()
        );
        if !trial_samples.is_empty() && !examples.contains_key(&code) {
            let mut rows: Vec<String> = trial_samples.into_values().collect();
            rows.insert(0, header.clone());
            examples.insert(code, rows);
        }
        if !trial_extra.is_empty() && !extra_examples.contains_key(&code) {
            extra_examples.insert(code, trial_extra);
        }
    }

    for (code, samples) in &state_fail_samples {
        println!("full-state failures for {code}:");
        for line in samples {
            println!("{line}");
        }
    }

    // A verified reset owns its full postcondition.  When the capture carries
    // the exact precondition and the full post-reset state, every owned record
    // must match.  Values with an open decode (2000 family-2 Main display,
    // 4/5/6 link rebuild) are reported but not asserted until the law lands.
    const VERIFIED: &[i64] = &[1, 7, 1000, 2000, 3000, 4000, 5002, 5003];
    for code in VERIFIED {
        if let Some(counts) = per_value.get(code) {
            if counts.state_host > 0 {
                assert_eq!(counts.state_wrong, 0, "{code} full-state wrong records");
                assert_eq!(counts.state_missing, 0, "{code} full-state missing records");
                assert_eq!(counts.state_extra, 0, "{code} full-state TD-only records");
            }
        }
    }

    println!("\n=== reset replay: {ran} trials ===");
    println!(
        "{:>6} {:>7} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7}",
        "value", "host", "matched", "missing", "wrong", "extra", "suspect", "wrongS", "match%"
    );
    for (code, counts) in &per_value {
        let pct = if counts.host == 0 {
            0.0
        } else {
            100.0 * counts.matched as f64 / counts.host as f64
        };
        println!(
            "{:>6} {:>7} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>6.1}%",
            code,
            counts.host,
            counts.matched,
            counts.missing,
            counts.wrong,
            counts.extra,
            counts.suspect,
            counts.wrong_suspect,
            pct
        );
    }

    if per_value.values().any(|counts| counts.state_host > 0) {
        println!("\n=== full post-reset state ===");
        println!(
            "{:>6} {:>8} {:>7} {:>8} {:>7}",
            "value", "host", "wrong", "missing", "tdExtra"
        );
        for (code, counts) in &per_value {
            if counts.state_host == 0 {
                continue;
            }
            println!(
                "{:>6} {:>8} {:>7} {:>8} {:>7}",
                code, counts.state_host, counts.state_wrong, counts.state_missing, counts.state_extra
            );
        }
    }

    if !state_fail_classes.is_empty() {
        println!("\n--- full-state failures (value, class, property) ---");
        for ((code, class, property), count) in state_fail_classes.iter().take(40) {
            println!("{code:>6} {class:<9} 0x{property:04x}: {count}");
        }
    }
    if !state_extra_classes.is_empty() {
        println!("\n--- TD-only state records (value, class, property) ---");
        for ((code, class, property), count) in state_extra_classes.iter().take(40) {
            println!("{code:>6} {class:<9} 0x{property:04x}: {count}");
        }
    }

    println!("\n--- failure classes (value, class, property) ---");
    for ((code, class, property), count) in &failure_classes {
        println!("{code:>6} {class:<9} 0x{property:04x}: {count}");
    }

    for (code, example) in &examples {
        println!("\n--- value {code} first trial differences ---");
        for line in example {
            println!("{line}");
        }
    }

    println!("\n--- extra classes (TD changed, host did not) ---");
    for ((code, class, property), count) in &extra_classes {
        println!("{code:>6} {class:<9} 0x{property:04x}: {count}");
    }
    for (code, example) in &extra_examples {
        println!("\n--- value {code} first trial extras ---");
        for line in example {
            println!("{line}");
        }
    }
}
