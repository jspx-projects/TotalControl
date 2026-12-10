//! `tm-diff` — apply one action script to two Remote endpoints and compare.
//!
//! The reference endpoint and the model under test receive the same set
//! frames.  After each action the tool fetches both full states and compares
//! the records the action changed, plus the cell state the action introduced.
//! A run starts and ends with a Total Reset on both endpoints.
//!
//! The script is JSON: a list of actions, each a label and one set frame of
//! key/value records.  A key is eight hex digits.  A value is a number
//! (binary32) or eight hex digits (the raw bytes).  Random campaigns need no
//! script: `--random <n> --seed <n>` generates the same action mix as the
//! prototype probe, and the report records every record it wrote.
//!
//! Endpoint addresses are command-line arguments because they are local to
//! the test bench.  A script holds only actions, so a captured unit state
//! never enters the repository.
//!
//! ```text
//! tm-diff --a 192.0.2.10:7020 --a-bind 7020 \
//!         --b 127.0.0.2:7010 --b-bind 7021 \
//!         --random 100 --seed 7 --report run.json
//! ```
//!
//! Exit status: 0 when both endpoints agree, 1 when they differ, 2 on an
//! error.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{json, Value as Json};

use totalcontrol_server::record::{
    encode_records, f32_value, parse_key, value_f32, Key, Record, Value, SEQUENCE_KEY,
    SESSION_ID_KEY,
};
use totalcontrol_server::reset_ops;
use totalcontrol_server::remote_client::{value_matches, Client};

const USAGE: &str = "\
tm-diff — differential between two TotalMix Remote endpoints

    --a <host:port>        reference endpoint
    --b <host:port>        endpoint under test
    --a-bind <port>        local UDP port for the reference (default: its port)
    --b-bind <port>        local UDP port for the model (default: its port)
    --a-device <name>      device name on the reference (default: the only one)
    --b-device <name>      device name on the model (default: the only one)
    --a-label <name>       name in the report (default: a)
    --b-label <name>       name in the report (default: b)
    --script <path>        JSON action script
    --random <n>           generate n actions instead of a script
    --seed <n>             random seed (default: 1)
    --batch <n>            compare every n actions with a full-state fetch;
                           0 (default) compares the full state once at the end
    --live                 compare the observer live state after every action
                           (no HTTP fetch; for locating the first difference)
    --checkpoint-from <n>  in full-speed mode, start a full-state check after
                           every action from action n onward
    --reset-trials <n>     run n randomised campaigns, reset both endpoints
                           after each one and compare the full served state
    --reset-code <n>       Reset Mix selector for the trial reset (default 5002)
    --no-reset             keep the current state instead of a Total Reset
    --expect-start-hash <n> fail unless the start state hashes to n
                           (pin a recorded start_hash for reproducible reruns)
    --report <path>        write the JSON report
    --show <n>             rows per action in the summary (default: 8)
    --settle-quiet-ms <n>  quiet window after a delta (default: 30)
    --settle-absence-ms <n> absence window when no delta arrives (default: 60)
    --settle-timeout-ms <n> hard settle cap (default: 100)
    --dump-failures <dir>  save the pre/post state of each failed trial
    --dump-all-trials      with --dump-failures, save every trial start/pre state

The script shape:

    {\"actions\": [
      {\"label\": \"input 1 fader\", \"set\": [[\"00000ec1\", -6.0]]},
      {\"label\": \"split\",         \"set\": [{\"key\": \"00004000\", \"value\": 0}]}
    ]}
";

/// Total Reset command records: the selector is an action, not stored state.
const RESET_KEY: Key = [0x05, 0x00, 0x00, 0xd0];
/// The registration record is echoed only to the session that wrote it; it is
/// session state, not a parameter difference.
const REGISTRATION_KEY: Key = [0x1e, 0x00, 0x00, 0xb0];
const RESET_NAMES_KEY: Key = [0x06, 0x00, 0x00, 0xd0];
const TOTAL_RESET: f32 = 5002.0;

/// A trial action is one independent set.  The `09` acknowledgement already
/// proves the reference applied it; only a short quiet buffer is needed before
/// the next action.  A 20-trial campaign gives the same result at 0, 10 and
/// 60 ms absence, so the shipped window is twice the measured minimum of 5 ms.
const TRIAL_SETTLE_QUIET: Duration = Duration::from_millis(5);
const TRIAL_SETTLE_ABSENCE: Duration = Duration::from_millis(10);
const TRIAL_SETTLE_TIMEOUT: Duration = Duration::from_millis(100);

/// Record kinds that change without a parameter write: the sequence and the
/// clock and status blocks.
const NOISE_BLOCKS: [u8; 2] = [0x50, 0xd0];

/// The full state of one endpoint, by key.
type State = BTreeMap<Key, Value>;

struct Endpoint {
    label: String,
    host: String,
    port: u16,
    bind: u16,
    device: Option<String>,
}

struct Config {
    a: Endpoint,
    b: Endpoint,
    script: Option<PathBuf>,
    random: Option<usize>,
    seed: u64,
    batch: usize,
    live: bool,
    checkpoint_from: usize,
    reset_trials: Option<usize>,
    reset_code: f32,
    reset: bool,
    expect_start_hash: Option<u64>,
    report: Option<PathBuf>,
    show: usize,
    settle_quiet: Duration,
    settle_absence: Duration,
    settle_timeout: Duration,
    dump_failures: Option<PathBuf>,
    dump_all_trials: bool,
}

#[derive(Clone)]
struct Action {
    label: String,
    set: Vec<Record>,
}

/// One difference between the endpoints, with the value before and after the
/// action when the action produced it.
struct DiffRow {
    key: Key,
    a_before: Option<Value>,
    a_after: Option<Value>,
    b_before: Option<Value>,
    b_after: Option<Value>,
    reason: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Write one served state as the raw record stream used by the state load.
fn dump_state(
    dir: &std::path::Path,
    name: &str,
    state: &State,
) -> Result<(), String> {
    fs::create_dir_all(dir)
        .map_err(|error| format!("dump dir {}: {error}", dir.display()))?;
    let records: Vec<Record> = state.iter().map(|(key, value)| (*key, *value)).collect();
    fs::write(dir.join(name), encode_records(&records))
        .map_err(|error| format!("dump {name}: {error}"))
}

fn endpoint(flag: &str, text: &str, label: &str) -> Result<Endpoint, String> {
    let (host, port) = text
        .rsplit_once(':')
        .ok_or_else(|| format!("{flag} needs <host>:<port>"))?;
    let port: u16 = port.parse().map_err(|_| format!("{flag}: bad port"))?;
    if host.is_empty() || port == 0 {
        return Err(format!("{flag}: host and port are required"));
    }
    Ok(Endpoint {
        label: label.to_string(),
        host: host.to_string(),
        port,
        bind: 0,
        device: None,
    })
}

impl Config {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut config = Self {
            a: Endpoint {
                label: "a".to_string(),
                host: String::new(),
                port: 0,
                bind: 0,
                device: None,
            },
            b: Endpoint {
                label: "b".to_string(),
                host: String::new(),
                port: 0,
                bind: 0,
                device: None,
            },
            script: None,
            random: None,
            seed: 1,
            batch: 0,
            live: false,
            checkpoint_from: 0,
            reset_trials: None,
            reset_code: TOTAL_RESET,
            reset: true,
            expect_start_hash: None,
            report: None,
            show: 8,
            settle_quiet: TRIAL_SETTLE_QUIET,
            settle_absence: TRIAL_SETTLE_ABSENCE,
            settle_timeout: TRIAL_SETTLE_TIMEOUT,
            dump_failures: None,
            dump_all_trials: false,
        };
        let mut args = args.peekable();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--a" => config.a = endpoint(&flag, &value()?, "a")?,
                "--b" => config.b = endpoint(&flag, &value()?, "b")?,
                "--a-bind" => config.a.bind = value()?.parse().map_err(|_| "bad --a-bind")?,
                "--b-bind" => config.b.bind = value()?.parse().map_err(|_| "bad --b-bind")?,
                "--a-device" => config.a.device = Some(value()?),
                "--b-device" => config.b.device = Some(value()?),
                "--a-label" => config.a.label = value()?,
                "--b-label" => config.b.label = value()?,
                "--script" => config.script = Some(PathBuf::from(value()?)),
                "--random" => config.random = Some(value()?.parse().map_err(|_| "bad --random")?),
                "--seed" => config.seed = value()?.parse().map_err(|_| "bad --seed")?,
                "--batch" => {
                    config.batch = value()?.parse().map_err(|_| "bad --batch")?;
                }
                "--live" => config.live = true,
                "--checkpoint-from" => {
                    config.checkpoint_from =
                        value()?.parse().map_err(|_| "bad --checkpoint-from")?
                }
                "--reset-trials" => {
                    config.reset_trials =
                        Some(value()?.parse().map_err(|_| "bad --reset-trials")?)
                }
                "--reset-code" => {
                    config.reset_code =
                        value()?.parse().map_err(|_| "bad --reset-code")?
                }
                "--no-reset" => config.reset = false,
                "--expect-start-hash" => {
                    config.expect_start_hash =
                        Some(value()?.parse().map_err(|_| "bad --expect-start-hash")?)
                }
                "--report" => config.report = Some(PathBuf::from(value()?)),
                "--show" => config.show = value()?.parse().map_err(|_| "bad --show")?,
                "--settle-quiet-ms" => {
                    config.settle_quiet = Duration::from_millis(
                        value()?.parse().map_err(|_| "bad --settle-quiet-ms")?,
                    )
                }
                "--settle-absence-ms" => {
                    config.settle_absence = Duration::from_millis(
                        value()?.parse().map_err(|_| "bad --settle-absence-ms")?,
                    )
                }
                "--settle-timeout-ms" => {
                    config.settle_timeout = Duration::from_millis(
                        value()?.parse().map_err(|_| "bad --settle-timeout-ms")?,
                    )
                }
                "--dump-failures" => {
                    config.dump_failures = Some(PathBuf::from(value()?))
                }
                "--dump-all-trials" => config.dump_all_trials = true,
                "--help" | "-h" => {
                    print!("{USAGE}");
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if config.a.port == 0 {
            return Err("--a is required".to_string());
        }
        if config.b.port == 0 {
            return Err("--b is required".to_string());
        }
        if config.script.is_some() && config.random.is_some() {
            return Err("pass --script or --random, not both".to_string());
        }
        if config.script.is_some() && config.reset_trials.is_some() {
            return Err("pass --script or --reset-trials, not both".to_string());
        }
        if config.script.is_none()
            && config.random.is_none()
            && config.reset_trials.is_none()
        {
            return Err(
                "pass --script <path>, --random <n> or --reset-trials <n>".to_string(),
            );
        }
        if config.reset_trials == Some(0) {
            return Err("--reset-trials needs a positive count".to_string());
        }
        if config.a.bind == 0 {
            config.a.bind = config.a.port;
        }
        if config.b.bind == 0 {
            config.b.bind = config.b.port;
        }
        if config.a.bind == config.b.bind {
            return Err("--a-bind and --b-bind must differ".to_string());
        }
        Ok(config)
    }
}

fn parse_value(entry: &Json) -> Result<Value, String> {
    match entry {
        Json::Number(number) => Ok(f32_value(
            number.as_f64().unwrap_or(f64::NAN) as f32
        )),
        Json::String(text) => parse_key(text).map_err(|error| format!("value {text}: {error}")),
        _ => Err("a value is a number or eight hex digits".to_string()),
    }
}

fn parse_record(entry: &Json) -> Result<Record, String> {
    let (key_entry, value_entry) = if let Some(pair) = entry.as_array() {
        if pair.len() != 2 {
            return Err("a record is [key, value]".to_string());
        }
        (&pair[0], &pair[1])
    } else if let Some(object) = entry.as_object() {
        (
            object.get("key").ok_or("a record needs a key")?,
            object.get("value").ok_or("a record needs a value")?,
        )
    } else {
        return Err("a record is [key, value] or {key, value}".to_string());
    };
    let key_text = key_entry
        .as_str()
        .ok_or_else(|| "a key is eight hex digits".to_string())?;
    let key = parse_key(key_text)?;
    let value = parse_value(value_entry)?;
    Ok((key, value))
}

fn load_script(path: &PathBuf) -> Result<Vec<Action>, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("read script {}: {error}", path.display()))?;
    let root: Json =
        serde_json::from_str(&text).map_err(|error| format!("script {}: {error}", path.display()))?;
    let entries = root
        .get("actions")
        .and_then(Json::as_array)
        .ok_or_else(|| "script needs an actions array".to_string())?;
    let mut actions = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let label = entry
            .get("label")
            .and_then(Json::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("action {}", index + 1));
        let set = entry
            .get("set")
            .and_then(Json::as_array)
            .ok_or_else(|| format!("action {}: set is missing", index + 1))?;
        let records = set
            .iter()
            .map(|record| parse_record(record).map_err(|error| format!("action {}: {error}", index + 1)))
            .collect::<Result<Vec<_>, _>>()?;
        if records.is_empty() {
            return Err(format!("action {}: the set list is empty", index + 1));
        }
        actions.push(Action {
            label,
            set: records,
        });
    }
    Ok(actions)
}

fn connect(endpoint: &Endpoint) -> Result<Client, String> {
    Client::connect_with_wait(
        &endpoint.host,
        endpoint.port,
        endpoint.bind,
        endpoint.device.as_deref(),
        true,
    )
    .map_err(|error| {
        format!(
            "{}: connect {}:{}: {error}",
            endpoint.label, endpoint.host, endpoint.port
        )
    })
}

fn fetch(client: &Client, label: &str) -> Result<State, String> {
    client
        .fetch_state()
        .map(|records| records.into_iter().collect())
        .map_err(|error| format!("{label}: state fetch: {error}"))
}

/// The state a client sees: the connect blob plus every accepted delta.
fn snapshot(client: &Client, label: &str) -> Result<State, String> {
    client
        .snapshot()
        .map(|records| records.into_iter().collect())
        .map_err(|error| format!("{label}: live state: {error}"))
}

/// Send a Total Reset and wait for its `09` acknowledgement.  The caller
/// reads the full state afterwards: a reset changes the served channel set,
/// and a delta carries no removal marker for records that leave it.
fn reset_endpoint(client: &mut Client, code: f32) -> Result<(), String> {
    client
        .send_set(&[
            (RESET_KEY, f32_value(code)),
            (RESET_NAMES_KEY, f32_value(0.0)),
        ])
        .map_err(|error| format!("{}: Reset Mix {code}: {error}", client.device))
}

/// Reset both endpoints and confirm the complete factory postcondition.
///
/// The campaign is reproducible from a seed only when both endpoints hold the
/// same state before the first action.  The full-state fetch waits for the
/// apply barrier.  A single differing served record means the reset did not
/// apply as a whole, so retry until every record matches; never sleep.
fn reset_and_confirm(
    a: &mut Client,
    b: &mut Client,
    label_a: &str,
    label_b: &str,
    code: f32,
) -> Result<(State, State), String> {
    // The reset is applied once.  The protocol's completion evidence is the
    // quiesced delta stream; read the postcondition after it.  A difference
    // is reported, not retried.
    let mark_a = a.delta_count();
    let mark_b = b.delta_count();
    reset_endpoint(a, code)?;
    reset_endpoint(b, code)?;
    let _ = a.wait_for_settled(mark_a, Duration::from_secs(5));
    let _ = b.wait_for_settled(mark_b, Duration::from_secs(5));
    let state_a = fetch(a, label_a)?;
    let state_b = fetch(b, label_b)?;
    let differences = all_diff(&state_a, &state_b);
    if differences.is_empty() {
        return Ok((state_a, state_b));
    }
    let mut detail = String::new();
    for row in &differences {
        detail.push_str(&format!(
            "\n  {} {} {label_a}={} {label_b}={}",
            hex(&row.key),
            describe(&row.key),
            format_value(row.a_after),
            format_value(row.b_after),
        ));
    }
    Err(format!(
        "the two endpoints did not reach the same reset state: {} differences remain{detail}",
        differences.len()
    ))
}

fn is_cell(key: &Key) -> bool {
    let kind = key[3] & 0x7f;
    (kind == 0x40 || kind == 0x41) && key[0] <= 2
}

fn key_class(key: &Key) -> &'static str {
    let kind = key[3] & 0x7f;
    if is_cell(key) {
        return match (kind, key[0]) {
            (0x40, 0) => "cell-in-level",
            (0x40, 1) => "cell-in-pan",
            (0x40, 2) => "cell-in-flags",
            (0x41, 0) => "cell-pb-level",
            (0x41, 1) => "cell-pb-pan",
            (0x41, 2) => "cell-pb-flags",
            _ => "cell",
        };
    }
    if key[1] == 0 && kind == 0x42 {
        return "fader";
    }
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let block = (element >> 12) & 7;
    let property = key[0] as u16 | (key[1] as u16) << 8;
    if matches!(block, 0..=2) && property == 0x0000 {
        return "link";
    }
    if matches!(block, 0..=2) && property == 0x0002 {
        return "mute";
    }
    "other"
}

fn describe(key: &Key) -> String {
    let kind = key[3] & 0x7f;
    if is_cell(key) {
        let family = if kind == 0x41 { "playback" } else { "input" };
        let field = match key[0] {
            0 => "level",
            1 => "pan",
            2 => "flags",
            _ => "field",
        };
        return format!("{family} {} -> dest {} {field}", key[2], key[1]);
    }
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let block = (element >> 12) & 7;
    let channel = (element >> 4) & 0xff;
    let property = key[0] as u16 | (key[1] as u16) << 8;
    if key[1] == 0 && kind == 0x42 {
        return format!("fader {channel} field {}", key[0]);
    }
    let family = match block {
        0 => "input",
        1 => "playback",
        2 => "output",
        4 => "fader",
        5 => "command",
        _ => "block",
    };
    format!("{family} {channel} property 0x{property:04x}")
}

fn option_values_match(a: Option<Value>, b: Option<Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => value_matches(&a, &b),
        (None, None) => true,
        _ => false,
    }
}

/// A reset comparison uses an absolute tolerance.
///
/// A reset result can be a near-zero floating-point residual (for example
/// `-1e-8` against `0.0`).  The set-confirmation matcher adds a relative
/// check, which rejects that residual.  The reset check compares the served
/// values with the 0.01 dB/unit absolute tolerance only.
fn reset_values_match(a: Option<Value>, b: Option<Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            if a == b {
                return true;
            }
            let a = value_f32(&a);
            let b = value_f32(&b);
            a.is_finite() && b.is_finite() && (a - b).abs() < 0.01
        }
        (None, None) => true,
        _ => false,
    }
}

/// The records an action changed relative to the pre-action state.
fn changed_set(
    before: &State,
    after: &State,
) -> BTreeMap<Key, (Option<Value>, Option<Value>)> {
    let mut out = BTreeMap::new();
    let keys: BTreeSet<Key> = before.keys().chain(after.keys()).copied().collect();
    for key in keys {
        if key == SEQUENCE_KEY
            || key == SESSION_ID_KEY
            || key == REGISTRATION_KEY
            || NOISE_BLOCKS.contains(&key[3])
        {
            continue;
        }
        let old = before.get(&key).copied();
        let new = after.get(&key).copied();
        if !option_values_match(old, new) {
            out.insert(key, (old, new));
        }
    }
    out
}

fn compare_effects(
    a: &BTreeMap<Key, (Option<Value>, Option<Value>)>,
    b: &BTreeMap<Key, (Option<Value>, Option<Value>)>,
) -> Vec<DiffRow> {
    let keys: BTreeSet<Key> = a.keys().chain(b.keys()).copied().collect();
    let mut rows = Vec::new();
    for key in keys {
        let (a_before, a_after) = a.get(&key).copied().unwrap_or((None, None));
        let (b_before, b_after) = b.get(&key).copied().unwrap_or((None, None));
        let reason = match (a_after, b_after) {
            (None, None) => continue,
            (Some(_), None) => "missing-in-b".to_string(),
            (None, Some(_)) => "missing-in-a".to_string(),
            (Some(a_value), Some(b_value)) => {
                if value_matches(&a_value, &b_value) {
                    continue;
                }
                "value".to_string()
            }
        };
        rows.push(DiffRow {
            key,
            a_before,
            a_after,
            b_before,
            b_after,
            reason,
        });
    }
    rows
}

/// The cell records whose values differ between the endpoints.
fn cell_differences(a: &State, b: &State) -> Vec<(Key, Option<Value>, Option<Value>)> {
    let keys: BTreeSet<Key> = a.keys().chain(b.keys()).copied().collect();
    keys.into_iter()
        .filter(|key| is_cell(key))
        .filter_map(|key| {
            let a_value = a.get(&key).copied();
            let b_value = b.get(&key).copied();
            (!option_values_match(a_value, b_value)).then_some((key, a_value, b_value))
        })
        .collect()
}

/// The cell differences this action introduced or changed.  A standing gap
/// the action did not touch is not a regression of the action.
fn new_cell_differences(
    pre_a: &State,
    pre_b: &State,
    post_a: &State,
    post_b: &State,
) -> Vec<DiffRow> {
    let before: BTreeMap<Key, (Option<Value>, Option<Value>)> = cell_differences(pre_a, pre_b)
        .into_iter()
        .map(|(key, a, b)| (key, (a, b)))
        .collect();
    cell_differences(post_a, post_b)
        .into_iter()
        .filter(|(key, a, b)| before.get(key) != Some(&(*a, *b)))
        .map(|(key, a, b)| DiffRow {
            key,
            a_before: pre_a.get(&key).copied(),
            a_after: a,
            b_before: pre_b.get(&key).copied(),
            b_after: b,
            reason: "cell".to_string(),
        })
        .collect()
}

/// The scope of one reset selector.
///
/// The mask follows the measured transition table: field range and extras,
/// settings table, link, routing, monitor and solos.  The Main row is derived
/// and is in scope for every reset.  A link or split reset also creates the
/// odd output fader records.
fn reset_scope(key: &Key, op: &reset_ops::ResetOp) -> bool {
    let prop = key[0] as u16 | (key[1] as u16) << 8;
    let element = key[2] as u16 | (key[3] as u16) << 8;
    let block = ((element >> 12) & 7) as u8;
    let kind = key[3] & 0x7f;
    let cell = is_cell(key);
    let fader = key[1] == 0 && kind == 0x42;
    // A channel record is a channel block whose element low nibble is zero.
    // The key byte also carries the group bit and the channel's high nibble.
    let channel = block <= 2 && !cell && !fader && (element & 0x0f) == 0;
    let main_cell = cell && key[1] == 0;

    if main_cell {
        // The Main row is derived from the cells.  A reset that changes a
        // cell owns it; a field-only or fader-only reset does not.
        return op.code == 5002
            || !matches!(op.link, reset_ops::LinkMode::Keep)
            || !matches!(op.routing, reset_ops::RoutingMode::Keep)
            || !matches!(op.monitor, reset_ops::MonitorMode::Keep);
    }
    if op.code == 5002 {
        return true;
    }
    if let reset_ops::FieldPass::Range(lo, hi) = op.field {
        if channel && prop >= lo && prop <= hi {
            return true;
        }
        if channel && block <= 1 && matches!(prop, 0x0007 | 0x0008 | 0x0009 | 0x000b) {
            return true;
        }
        if channel && block == 2 && matches!(prop, 0x0003 | 0x0007) {
            return true;
        }
        if channel && block == 2 && op.selector == 3 && prop == 0x000c {
            return true;
        }
    }
    if op.settings_table && block == 3 && !cell && !fader {
        return true;
    }
    if !matches!(op.link, reset_ops::LinkMode::Keep) {
        if channel && prop == 0x0000 {
            return true;
        }
        if cell || fader {
            return true;
        }
    }
    if !matches!(op.routing, reset_ops::RoutingMode::Keep) {
        if cell {
            return true;
        }
        if channel && block <= 1 && prop == 0x0009 {
            return true;
        }
    }
    if !matches!(op.monitor, reset_ops::MonitorMode::Keep) {
        if fader {
            return true;
        }
    }
    if op.solos && cell && key[0] == 2 {
        return true;
    }
    false
}

/// A meta record that changes without a parameter write.
fn is_noise(key: &Key) -> bool {
    *key == SEQUENCE_KEY
        || *key == SESSION_ID_KEY
        || *key == REGISTRATION_KEY
        || NOISE_BLOCKS.contains(&key[3])
}

/// Absolute differences in every served record.  This is the authoritative
/// comparison: the two live maps and the record classes are only aids for
/// locating a difference.
fn all_diff(a: &State, b: &State) -> Vec<DiffRow> {
    let keys: BTreeSet<Key> = a.keys().chain(b.keys()).copied().collect();
    let mut rows = Vec::new();
    for key in keys {
        if key == SEQUENCE_KEY
            || key == SESSION_ID_KEY
            || key == REGISTRATION_KEY
            || NOISE_BLOCKS.contains(&key[3])
        {
            continue;
        }
        let a_value = a.get(&key).copied();
        let b_value = b.get(&key).copied();
        if !option_values_match(a_value, b_value) {
            rows.push(DiffRow {
                key,
                a_before: a_value,
                a_after: a_value,
                b_before: b_value,
                b_after: b_value,
                reason: "state".to_string(),
            });
        }
    }
    rows
}

/// A stable hash of every served record that defines the campaign start.
///
/// Session, sequence and noise records are excluded, because the server
/// changes them without a state transition.  Two runs of the same seed must
/// report the same hash; a different hash proves the start state was not
/// reproduced.
fn state_hash(state: &State) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (key, value) in state {
        if *key == SEQUENCE_KEY
            || *key == SESSION_ID_KEY
            || *key == REGISTRATION_KEY
            || NOISE_BLOCKS.contains(&key[3])
        {
            continue;
        }
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    hasher.finish()
}

/// Absolute differences in the records the matrix model owns.
fn mapped_diff(a: &State, b: &State) -> Vec<DiffRow> {
    let keys: BTreeSet<Key> = a.keys().chain(b.keys()).copied().collect();
    let mut rows = Vec::new();
    for key in keys {
        if key_class(&key) == "other" {
            continue;
        }
        let a_value = a.get(&key).copied();
        let b_value = b.get(&key).copied();
        if !option_values_match(a_value, b_value) {
            rows.push(DiffRow {
                key,
                a_before: a_value,
                a_after: a_value,
                b_before: b_value,
                b_after: b_value,
                reason: "state".to_string(),
            });
        }
    }
    rows
}

// Random actions -----------------------------------------------------------

/// A small deterministic generator; the campaign must be reproducible from
/// its seed without another dependency.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn unit(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        Some(&items[(self.next_u64() % items.len() as u64) as usize])
    }

    fn weighted(&mut self, items: &[(&'static str, u32)]) -> &'static str {
        let total: u32 = items.iter().map(|(_, weight)| weight).sum();
        let mut choice = (self.next_u64() % total as u64) as u32;
        for (name, weight) in items {
            if choice < *weight {
                return name;
            }
            choice -= weight;
        }
        items[items.len() - 1].0
    }
}

type CellId = (u8, u8, u8, u8);

fn round_to(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

fn rand_level(rng: &mut Rng, current: f32) -> f32 {
    for _ in 0..8 {
        let value = round_to(rng.range(-60.0, 6.0), 0.1);
        if (value - current).abs() >= 0.1 {
            return value;
        }
    }
    round_to(current + 0.5, 0.1)
}

fn rand_pan(rng: &mut Rng, current: f32) -> f32 {
    for _ in 0..8 {
        let value = round_to(rng.range(-1.0, 1.0), 0.01);
        if (value - current).abs() >= 0.05 {
            return value;
        }
    }
    if current >= 0.0 {
        -1.0
    } else {
        1.0
    }
}

/// Whether a cell belongs to a displayed source channel.
///
/// A linked pair is addressed by its even base; the odd source is hidden.
/// Selecting an odd key would measure the host's odd-address handling, not
/// the cell law, and TD is not required to reproduce a key the host does not
/// address.
fn source_displayed(state: &State, key: &Key) -> bool {
    let kind = key[3] & 0x7f;
    let block = match kind {
        0x40 => 0u8,
        0x41 => 1u8,
        _ => return true,
    };
    let source = key[2] as u8;
    if source % 2 == 0 {
        return true;
    }
    let Some(link) = channel_key(state, block, 0, source - 1) else {
        return true;
    };
    state
        .get(&link)
        .map(|value| value_f32(value) < 0.5)
        .unwrap_or(true)
}

fn cell_inventory(state: &State) -> BTreeMap<CellId, (Key, f32)> {
    let mut out = BTreeMap::new();
    for (key, value) in state {
        if !is_cell(key) || !source_displayed(state, key) {
            continue;
        }
        out.insert(
            (key[3] & 0x7f, key[1], key[2], key[0]),
            (*key, value_f32(value)),
        );
    }
    out
}

fn channel_key(state: &State, block: u8, property: u16, channel: u8) -> Option<Key> {
    state.keys().copied().find(|key| {
        let element = key[2] as u16 | (key[3] as u16) << 8;
        ((element >> 12) & 7) == block as u16
            && ((element >> 4) & 0xff) == channel as u16
            && (key[0] as u16 | (key[1] as u16) << 8) == property
    })
}

/// Link-leaf channels present in a state, optionally including odd pair
/// members.  An odd-member link write is a distinct protocol path in the
/// reference (the even leaf stays stale during the transition), so all
/// link pools include odd members.
fn link_channels(state: &State, block: u8, property: u16, allow_odd: bool) -> Vec<u8> {
    let mut channels = BTreeSet::new();
    for key in state.keys() {
        let element = key[2] as u16 | (key[3] as u16) << 8;
        if ((element >> 12) & 7) == block as u16
            && (key[0] as u16 | (key[1] as u16) << 8) == property
        {
            let channel = ((element >> 4) & 0xff) as u8;
            if allow_odd || channel % 2 == 0 {
                channels.insert(channel);
            }
        }
    }
    channels.into_iter().collect()
}

fn even_channels(state: &State, block: u8, property: u16) -> Vec<u8> {
    let mut channels = BTreeSet::new();
    for key in state.keys() {
        let element = key[2] as u16 | (key[3] as u16) << 8;
        if ((element >> 12) & 7) == block as u16
            && (key[0] as u16 | (key[1] as u16) << 8) == property
        {
            let channel = ((element >> 4) & 0xff) as u8;
            if channel % 2 == 0 {
                channels.insert(channel);
            }
        }
    }
    channels.into_iter().collect()
}

/// Choose one action whose keys exist on both endpoints.  The reference
/// endpoint supplies the wire key, so both endpoints receive the same frame.
fn choose_action(rng: &mut Rng, a: &State, b: &State) -> Option<(String, Vec<Record>)> {
    let cells_a = cell_inventory(a);
    let cells_b = cell_inventory(b);
    let shared: Vec<CellId> = cells_a
        .keys()
        .filter(|cell| cells_b.contains_key(cell))
        .copied()
        .collect();
    const KINDS: [(&str, u32); 14] = [
        ("level", 4),
        ("pan", 4),
        ("solo", 1),
        ("in-link", 1),
        ("pb-link", 1),
        ("out-link", 1),
        ("mute", 1),
        ("level+pan", 2),
        ("link+cell", 1),
        ("pfl", 1),
        ("strip", 1),
        ("monitor", 1),
        ("group-enable", 1),
        ("group-flag", 1),
    ];
    for _ in 0..40 {
        let kind = rng.weighted(&KINDS);
        match kind {
            "level" | "pan" | "level+pan" => {
                // A pair action writes the level cell and its pan cell; a
                // single action writes one field.
                let field = if kind == "pan" { 1 } else { 0 };
                let pool: Vec<CellId> =
                    shared.iter().copied().filter(|cell| cell.3 == field).collect();
                let Some(cell) = rng.pick(&pool).copied() else {
                    continue;
                };
                let (key, current) = cells_a[&cell];
                let value = if field == 0 {
                    rand_level(rng, current)
                } else {
                    rand_pan(rng, current)
                };
                if kind == "level+pan" {
                    let pan_cell = (cell.0, cell.1, cell.2, 1);
                    if !cells_b.contains_key(&pan_cell) {
                        continue;
                    }
                    let (pan_key, pan_current) = cells_a[&pan_cell];
                    return Some((
                        kind.to_string(),
                        vec![
                            (key, f32_value(value)),
                            (pan_key, f32_value(rand_pan(rng, pan_current))),
                        ],
                    ));
                }
                return Some((kind.to_string(), vec![(key, f32_value(value))]));
            }
            "solo" => {
                let pool: Vec<CellId> =
                    shared.iter().copied().filter(|cell| cell.3 == 2).collect();
                let Some(cell) = rng.pick(&pool).copied() else {
                    continue;
                };
                let (key, current) = cells_a[&cell];
                let bits = (current.round() as i32) ^ 64;
                return Some(("solo".to_string(), vec![(key, f32_value(bits as f32))]));
            }
            kind @ ("in-link" | "pb-link" | "out-link" | "link+cell") => {
                let block = match kind {
                    "pb-link" => 1,
                    "out-link" => 2,
                    _ => 0,
                };
                let pool: Vec<u8> = link_channels(a, block, 0, true)
                    .into_iter()
                    .filter(|channel| channel_key(b, block, 0, *channel).is_some())
                    .collect();
                let Some(channel) = rng.pick(&pool).copied() else {
                    continue;
                };
                let key = channel_key(a, block, 0, channel)?;
                let old = value_f32(&a[&key]);
                let value = if old >= 0.5 { 0.0 } else { 1.0 };
                if kind == "link+cell" {
                    let Some(cell) = rng.pick(&shared).copied() else {
                        continue;
                    };
                    let (cell_key, cell_current) = cells_a[&cell];
                    let cell_value = match cell.3 {
                        0 => rand_level(rng, cell_current),
                        1 => rand_pan(rng, cell_current),
                        _ => ((cell_current.round() as i32) ^ 64) as f32,
                    };
                    return Some((
                        kind.to_string(),
                        vec![
                            (key, f32_value(value)),
                            (cell_key, f32_value(cell_value)),
                        ],
                    ));
                }
                return Some((kind.to_string(), vec![(key, f32_value(value))]));
            }
            kind @ ("pfl" | "strip") => {
                // Strip boolean fields beyond mute: PFL (0x000a) alone, or
                // phase / M-S coding / width / record-enable.
                let props: &[u16] = if kind == "pfl" {
                    &[0x000a]
                } else {
                    &[0x0007, 0x0008, 0x0009, 0x000f]
                };
                let mut pool = Vec::new();
                for block in 0..3u8 {
                    for key in a.keys() {
                        let element = key[2] as u16 | (key[3] as u16) << 8;
                        let property = key[0] as u16 | (key[1] as u16) << 8;
                        if ((element >> 12) & 7) == block as u16 && props.contains(&property) {
                            let channel = ((element >> 4) & 0xff) as u8;
                            if channel_key(b, block, property, channel).is_some() {
                                pool.push(*key);
                            }
                        }
                    }
                }
                let Some(key) = rng.pick(&pool).copied() else {
                    continue;
                };
                let old = value_f32(&a[&key]);
                return Some((
                    kind.to_string(),
                    vec![(key, f32_value(if old >= 0.5 { 0.0 } else { 1.0 }))],
                ));
            }
            kind @ ("monitor" | "group-enable") => {
                // Block-3 toggles: the monitor switches, or the fader-group
                // enable leaves (properties 2..=14).  A toggle flips the
                // served 0/1 value.
                let in_pool = |property: u16| -> bool {
                    if kind == "group-enable" {
                        (2..=14).contains(&property)
                    } else {
                        matches!(
                            property,
                            0x0010
                                | 0x0017
                                | 0x001a
                                | 0x0020
                                | 0x0022
                                | 0x0024
                                | 0x0027
                                | 0x002c
                                | 0x003a
                        )
                    }
                };
                let mut pool = Vec::new();
                for key in a.keys() {
                    let element = key[2] as u16 | (key[3] as u16) << 8;
                    let property = key[0] as u16 | (key[1] as u16) << 8;
                    if ((element >> 12) & 7) == 3 && in_pool(property) && b.contains_key(key) {
                        pool.push(*key);
                    }
                }
                let Some(key) = rng.pick(&pool).copied() else {
                    continue;
                };
                let old = value_f32(&a[&key]);
                return Some((
                    kind.to_string(),
                    vec![(key, f32_value(if old >= 0.5 { 0.0 } else { 1.0 }))],
                ));
            }
            "group-flag" => {
                // Toggle the FaderGroup1 membership bit (4096) of a cell's
                // flag word, the counterpart of the solo bit toggle.
                let pool: Vec<CellId> =
                    shared.iter().copied().filter(|cell| cell.3 == 2).collect();
                let Some(cell) = rng.pick(&pool).copied() else {
                    continue;
                };
                let (key, current) = cells_a[&cell];
                let bits = (current.round() as i32) ^ 4096;
                return Some((
                    "group-flag".to_string(),
                    vec![(key, f32_value(bits as f32))],
                ));
            }
            _ => {
                let mut pool = Vec::new();
                for block in 0..3u8 {
                    for key in a.keys() {
                        let element = key[2] as u16 | (key[3] as u16) << 8;
                        if ((element >> 12) & 7) == block as u16
                            && (key[0] as u16 | (key[1] as u16) << 8) == 0x0002
                        {
                            let channel = ((element >> 4) & 0xff) as u8;
                            if channel_key(b, block, 0x0002, channel).is_some() {
                                pool.push(*key);
                            }
                        }
                    }
                }
                let Some(key) = rng.pick(&pool).copied() else {
                    continue;
                };
                let old = value_f32(&a[&key]);
                return Some((
                    "mute".to_string(),
                    vec![(key, f32_value(if old >= 0.5 { 0.0 } else { 1.0 }))],
                ));
            }
        }
    }
    None
}

// Reporting ----------------------------------------------------------------

fn format_value(value: Option<Value>) -> String {
    match value {
        Some(value) => {
            let number = value_f32(&value);
            if number.is_finite() {
                format!("{number:.3}")
            } else {
                format!("0x{}", hex(&value))
            }
        }
        None => "-".to_string(),
    }
}

fn format_side(label: &str, before: Option<Value>, after: Option<Value>) -> String {
    if before == after {
        format!("{label}={}", format_value(after))
    } else {
        format!(
            "{label}={}->{}",
            format_value(before),
            format_value(after)
        )
    }
}

fn json_value(value: Option<Value>) -> Json {
    match value {
        None => Json::Null,
        Some(value) => {
            let number = value_f32(&value);
            if number.is_finite() {
                json!({"hex": hex(&value), "number": number})
            } else {
                json!({"hex": hex(&value)})
            }
        }
    }
}

fn row_json(row: &DiffRow) -> Json {
    json!({
        "key": hex(&row.key),
        "name": describe(&row.key),
        "class": key_class(&row.key),
        "reason": row.reason.as_str(),
        "a_before": json_value(row.a_before),
        "a_after": json_value(row.a_after),
        "b_before": json_value(row.b_before),
        "b_after": json_value(row.b_after),
    })
}

fn print_rows(title: &str, rows: &[DiffRow], config: &Config) {
    if !title.is_empty() {
        println!("{title}: {} differences", rows.len());
    }
    for row in rows.iter().take(config.show) {
        println!(
            "    {:<10} {} {:<34} {} {}",
            row.reason,
            hex(&row.key),
            describe(&row.key),
            format_side(&config.a.label, row.a_before, row.a_after),
            format_side(&config.b.label, row.b_before, row.b_after),
        );
    }
    if rows.len() > config.show {
        println!("    ... {} more", rows.len() - config.show);
    }
}

fn count_classes(totals: &mut BTreeMap<String, usize>, rows: &[DiffRow]) {
    for row in rows {
        *totals.entry(key_class(&row.key).to_string()).or_default() += 1;
    }
}

/// Randomised Total Reset trials in one process.
///
/// Each trial applies a fresh random campaign to both endpoints, sends Total
/// Reset, and compares the full served state.  The initial reset establishes
/// one common start state.  The reported result is the reset postcondition,
/// separate from the mid-campaign action differential.
fn run_reset_trials(config: Config) -> Result<bool, String> {
    let trials = config.reset_trials.expect("reset trials");
    let per_trial = config.random.unwrap_or(10);
    let mut a = connect(&config.a)?;
    let mut b = connect(&config.b)?;
    println!(
        "{} {} and {} {}; {trials} trials, {per_trial} random actions each",
        config.a.label, a.device, config.b.label, b.device
    );
    reset_and_confirm(
        &mut a,
        &mut b,
        &config.a.label,
        &config.b.label,
        TOTAL_RESET,
    )?;

    let mut clean = 0usize;
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut all_actions = Vec::new();
    for trial in 1..=trials {
        let mut shadow_a = snapshot(&a, &config.a.label)?;
        let mut shadow_b = snapshot(&b, &config.b.label)?;
        if config.dump_all_trials {
            if let Some(dir) = &config.dump_failures {
                dump_state(dir, &format!("trial-{trial:03}.start-a.state"), &shadow_a)?;
                dump_state(dir, &format!("trial-{trial:03}.start-b.state"), &shadow_b)?;
            }
        }
        let mut trial_actions = Vec::new();
        let mut rng = Rng::new(config.seed.wrapping_add(trial as u64));
        for _ in 0..per_trial {
            let Some((_label, set)) = choose_action(&mut rng, &shadow_a, &shadow_b)
            else {
                break;
            };
            let mark = a.delta_count();
            a.send_set(&set)
                .map_err(|error| format!("{}: set: {error}", config.a.label))?;
            b.send_set(&set)
                .map_err(|error| format!("{}: set: {error}", config.b.label))?;
            let _ = a.wait_for_settled_with(
                mark,
                config.settle_quiet,
                config.settle_absence,
                config.settle_timeout,
            );
            for (key, value) in &set {
                shadow_a.insert(*key, *value);
                shadow_b.insert(*key, *value);
                trial_actions.push((*key, value_f32(value)));
            }
        }
        all_actions.push(json!({
            "trial": trial,
            "actions": trial_actions
                .iter()
                .map(|(key, value)| json!({"key": hex(key), "value": value}))
                .collect::<Vec<_>>(),
        }));
        // The reset is applied once.  The pre-reset state separates a
        // standing campaign gap from a reset failure.  The protocol's own
        // completion evidence is the quiesced delta stream.
        let pre_a = fetch(&a, &config.a.label)?;
        let pre_b = fetch(&b, &config.b.label)?;
        if config.dump_all_trials {
            if let Some(dir) = &config.dump_failures {
                dump_state(dir, &format!("trial-{trial:03}.pre-a.state"), &pre_a)?;
                dump_state(dir, &format!("trial-{trial:03}.pre-b.state"), &pre_b)?;
            }
        }
        // The `09` acknowledgement completes the primary write.  The
        // reference then publishes the derived Main and cell records.  A
        // full-state fetch issued on the acknowledgement alone can catch the
        // cell fold before the Main recompute; wait for the short delta
        // quiet window before fetching.
        let mark_a = a.delta_count();
        let mark_b = b.delta_count();
        reset_endpoint(&mut a, config.reset_code)?;
        reset_endpoint(&mut b, config.reset_code)?;
        let _ = a.wait_for_settled_with(
            mark_a,
            config.settle_quiet,
            config.settle_absence,
            config.settle_timeout,
        );
        let _ = b.wait_for_settled_with(
            mark_b,
            config.settle_quiet,
            config.settle_absence,
            config.settle_timeout,
        );
        let mut state_a = fetch(&a, &config.a.label)?;
        let mut state_b = fetch(&b, &config.b.label)?;
        let Some(op) = reset_ops::get(config.reset_code.round() as i64) else {
            return Err(format!("unknown reset selector {}", config.reset_code));
        };
        let compare = |state_a: &State, state_b: &State| -> Vec<DiffRow> {
            let keys: BTreeSet<Key> = pre_a
                .keys()
                .chain(pre_b.keys())
                .chain(state_a.keys())
                .chain(state_b.keys())
                .copied()
                .collect();
            let mut rows = Vec::new();
            for key in keys {
                if is_noise(&key) {
                    continue;
                }
                let a_before = pre_a.get(&key).copied();
                let b_before = pre_b.get(&key).copied();
                let a_after = state_a.get(&key).copied();
                let b_after = state_b.get(&key).copied();
                if reset_scope(&key, op) {
                    if !reset_values_match(a_after, b_after) {
                        // A reset owns a record only when it changes it.  A
                        // standing campaign gap that is identical before and
                        // after the reset is an action-law residual, not a
                        // reset failure.  A record the reset changed on
                        // either endpoint is a reset failure even when it was
                        // already different.
                        let standing = !reset_values_match(a_before, b_before)
                            && reset_values_match(a_before, a_after)
                            && reset_values_match(b_before, b_after);
                        if !standing {
                            rows.push(DiffRow {
                                key,
                                a_before,
                                a_after,
                                b_before,
                                b_after,
                                reason: "reset".to_string(),
                            });
                        }
                    }
                } else {
                    // A link transition changes which channels are served, so
                    // a record can appear or disappear on both endpoints.
                    // That is a served-set change, not a value reset.  A
                    // value change is a scope violation.
                    let presence = a_before.is_none() != a_after.is_none()
                        || b_before.is_none() != b_after.is_none();
                    let link_change = !matches!(op.link, reset_ops::LinkMode::Keep)
                        || op.code == 5002;
                    if presence && link_change && option_values_match(a_after, b_after) {
                        continue;
                    }
                    if !reset_values_match(a_before, a_after)
                        || !reset_values_match(b_before, b_after)
                    {
                        rows.push(DiffRow {
                            key,
                            a_before,
                            a_after,
                            b_before,
                            b_after,
                            reason: "scope".to_string(),
                        });
                    }
                }
            }
            rows
        };
        let mut rows = compare(&state_a, &state_b);
        if !rows.is_empty() {
            // The reference can publish a served set one fetch late after a
            // reset.  Re-fetch once and use the retry as authoritative.  A
            // real difference remains; a transient one disappears and is
            // reported so it is not silently hidden.
            let first = rows.len();
            let retry_a = fetch(&a, &config.a.label)?;
            let retry_b = fetch(&b, &config.b.label)?;
            let retry_rows = compare(&retry_a, &retry_b);
            println!(
                "trial {trial:03} first fetch {first} differences, retry {}",
                retry_rows.len()
            );
            state_a = retry_a;
            state_b = retry_b;
            rows = retry_rows;
        }
        if rows.is_empty() {
            clean += 1;
            println!("trial {trial:03} reset ok");
        } else {
            println!("trial {trial:03} reset {} differences", rows.len());
            print_rows("", &rows, &config);
            count_classes(&mut totals, &rows);
            if let Some(dir) = &config.dump_failures {
                for (name, state) in [
                    ("pre-a", &pre_a),
                    ("pre-b", &pre_b),
                    ("post-a", &state_a),
                    ("post-b", &state_b),
                ] {
                    dump_state(dir, &format!("trial-{trial:03}.{name}.state"), state)?;
                }
            }
            failures.push(json!({
                "trial": trial,
                "actions": trial_actions
                    .iter()
                    .map(|(key, value)| json!({"key": hex(key), "value": value}))
                    .collect::<Vec<_>>(),
                "differences": rows.iter().map(row_json).collect::<Vec<_>>(),
            }));
        }
    }
    println!("{clean}/{trials} reset trials clean");
    if let Some(path) = &config.report {
        let document = json!({
            "a": {"label": config.a.label, "device": a.device, "id": a.id},
            "b": {"label": config.b.label, "device": b.device, "id": b.id},
            "seed": config.seed,
            "trials": trials,
            "actions_per_trial": per_trial,
            "clean": clean,
            "by_class": totals,
            "failures": failures,
            "all_actions": all_actions,
        });
        fs::write(
            path,
            serde_json::to_string_pretty(&document)
                .map_err(|error| format!("report: {error}"))?,
        )
        .map_err(|error| format!("write report {}: {error}", path.display()))?;
        println!("report written to {}", path.display());
    }
    Ok(clean == trials)
}

fn run(config: Config) -> Result<bool, String> {
    if config.reset_trials.is_some() {
        return run_reset_trials(config);
    }
    let actions = match &config.script {
        Some(path) => Some(load_script(path)?),
        None => None,
    };
    let mut a = connect(&config.a)?;
    let mut b = connect(&config.b)?;
    println!(
        "{} {} id {} nonce {} records {}",
        config.a.label,
        a.device,
        a.id,
        hex(&a.nonce()),
        a.state().len()
    );
    println!(
        "{} {} id {} nonce {} records {}",
        config.b.label,
        b.device,
        b.id,
        hex(&b.nonce()),
        b.state().len()
    );

    let mut reset_rows = Vec::new();
    let mut start_state: Option<(State, State)> = None;
    if config.reset {
        let (state_a, state_b) = reset_and_confirm(
            &mut a,
            &mut b,
            &config.a.label,
            &config.b.label,
            TOTAL_RESET,
        )?;
        println!(
            "total reset: confirmed on {} and {}",
            config.a.label, config.b.label
        );
        // A reset changes which channel records are served.  A delta cannot
        // express a removed record, so the reset boundary reads the full
        // served state on both endpoints.
        reset_rows = all_diff(&state_a, &state_b);
        print_rows("reset state", &reset_rows, &config);
        start_state = Some((state_a, state_b));
    }

    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    count_classes(&mut totals, &reset_rows);
    let mut clean = reset_rows.is_empty();

    let count = config.random.unwrap_or_else(|| actions.as_ref().map_or(0, Vec::len));
    let mut action_reports = Vec::with_capacity(count);
    let mut batch_reports = Vec::new();
    let mut rng = Rng::new(config.seed);
    let full_speed = config.batch == 0 && !config.live;
    let checkpoint_from = config.checkpoint_from;
    // The confirmed reset state is the seed state for action generation.  It
    // is identical on both endpoints by construction; a snapshot is taken
    // only when the caller deliberately skips the reset.
    let (mut shadow_a, mut shadow_b) = match start_state {
        Some((state_a, state_b)) => (state_a, state_b),
        None => (
            snapshot(&a, &config.a.label)?,
            snapshot(&b, &config.b.label)?,
        ),
    };
    let start_hash = state_hash(&shadow_a);
    if let Some(expected) = config.expect_start_hash {
        if expected != start_hash {
            return Err(format!(
                "start hash {start_hash} does not match --expect-start-hash {expected}; \
                 the start state is not the pinned one"
            ));
        }
    }
    let mut settle_timeouts = 0usize;
    let mut end_a_hash: Option<u64> = None;
    let mut end_b_hash: Option<u64> = None;
    let mut index = 1;
    while index <= count {
        let end = if full_speed {
            if checkpoint_from == 0 || index >= checkpoint_from {
                if checkpoint_from == 0 {
                    count
                } else {
                    index
                }
            } else {
                (checkpoint_from - 1).min(count)
            }
        } else if config.live {
            index
        } else {
            (index + config.batch - 1).min(count)
        };
        let pre_a = if full_speed {
            shadow_a.clone()
        } else {
            snapshot(&a, &config.a.label)?
        };
        let pre_b = if full_speed {
            shadow_b.clone()
        } else {
            snapshot(&b, &config.b.label)?
        };
        if !full_speed && !config.live {
            shadow_a = pre_a.clone();
            shadow_b = pre_b.clone();
        }
        let live_mark_a = a.delta_count();
        let live_mark_b = b.delta_count();
        // The protocol guards delivery: the `09` acknowledgement confirms
        // the set was accepted, a missing acknowledgement is retransmitted,
        // and the delta has its own acknowledgement.  Full speed sends every
        // action back to back and never waits for a delta or a device write.
        let mut sent = 0usize;
        for action_index in index..=end {
            let chosen: Option<Action> = match (&actions, config.random) {
                (Some(actions), _) => actions.get(action_index - 1).cloned(),
                (None, Some(_)) => choose_action(&mut rng, &shadow_a, &shadow_b)
                    .map(|(label, set)| Action { label, set }),
                (None, None) => return Err("no actions".to_string()),
            };
            let Some(action) = chosen else {
                println!("{action_index:02} no valid action");
                action_reports.push(json!({
                    "index": action_index,
                    "skipped": "no valid action",
                }));
                continue;
            };
            // The reference endpoint computes derived state (Main display,
            // pair folds) after the primary write.  A following action can
            // read that derived state in a gate, so wait for the observer
            // delta stream to quiesce before the next action.  This is the
            // protocol's own completion evidence, not a fixed delay.  TD's
            // full-state fetch already waits for its apply barrier.
            let action_mark_a = a.delta_count();
            a.send_set(&action.set)
                .map_err(|error| format!("{}: set: {error}", config.a.label))?;
            b.send_set(&action.set)
                .map_err(|error| format!("{}: set: {error}", config.b.label))?;
            if full_speed {
                if a.wait_for_settled_with(
                    action_mark_a,
                    Duration::from_millis(80),
                    Duration::from_millis(300),
                    Duration::from_secs(3),
                )
                .is_none()
                {
                    settle_timeouts += 1;
                    println!("{action_index:02} settle timeout after set");
                }
            }
            for (key, value) in &action.set {
                shadow_a.insert(*key, *value);
                shadow_b.insert(*key, *value);
            }
            sent += 1;
            action_reports.push(json!({
                "index": action_index,
                "label": action.label,
                "records": action.set.iter().map(|(key, value)| json!({
                    "key": hex(key),
                    "name": describe(key),
                    "value": value_f32(value),
                })).collect::<Vec<_>>(),
            }));
        }
        if sent == 0 {
            index = end + 1;
            continue;
        }
        if full_speed && checkpoint_from > 0 && end < checkpoint_from {
            // The prefix runs at protocol speed; checkpoints start later.
            index = end + 1;
            continue;
        }
        if full_speed {
            // The full-state fetch is the postcondition, but TMFX applies
            // derived work after the set acknowledgement.  Wait for the
            // protocol's own evidence that the observer delta stream has
            // quiesced; this is not a fixed delay.  Without it the reference
            // endpoint can be read while a derived value (and the gate that
            // reads it) is still the previous one.
            let settled = a
                .wait_for_settled(a.delta_count(), Duration::from_secs(5))
                .is_some();
            if !settled {
                settle_timeouts += 1;
                println!("{index:02}-{end:02} settle timeout before fetch");
            }
            let post_a = fetch(&a, &config.a.label)?;
            let post_b = fetch(&b, &config.b.label)?;
            end_a_hash = Some(state_hash(&post_a));
            end_b_hash = Some(state_hash(&post_b));
            // Resync the shadows from ground truth: a refused or clamped
            // sent value must not steer later action choices.
            shadow_a = post_a.clone();
            shadow_b = post_b.clone();
            let rows = all_diff(&post_a, &post_b);
            clean &= rows.is_empty() && settled;
            count_classes(&mut totals, &rows);
            println!(
                "{:02}-{:02} full state: {} differences",
                index,
                end,
                rows.len()
            );
            print_rows("", &rows, &config);
            batch_reports.push(json!({
                "index": index,
                "index_end": end,
                "actions": sent,
                "mode": "full-state",
                "settle_timeouts": settle_timeouts,
                "effects": rows.iter().map(row_json).collect::<Vec<_>>(),
                "cells": [],
            }));
            index = end + 1;
            continue;
        }
        if config.live {
            // Live mode uses the observer deltas only.  It is the fast way to
            // find the first action that diverges without a fetch per action.
            let timeout = Duration::from_secs(5);
            let settled_a = a.wait_for_settled(live_mark_a, timeout);
            let settled_b = b.wait_for_settled(live_mark_b, timeout);
            if settled_a.is_none() || settled_b.is_none() {
                return Err(format!(
                    "delta stream did not drain for action {index}"
                ));
            }
            let post_a = snapshot(&a, &config.a.label)?;
            let post_b = snapshot(&b, &config.b.label)?;
            let effects = compare_effects(
                &changed_set(&pre_a, &post_a),
                &changed_set(&pre_b, &post_b),
            );
            let cells = new_cell_differences(&pre_a, &pre_b, &post_a, &post_b);
            let differences = effects.len() + cells.len();
            clean &= differences == 0;
            count_classes(&mut totals, &effects);
            count_classes(&mut totals, &cells);
            println!(
                "{index:02} {:width$} {}",
                if differences == 0 {
                    "ok".to_string()
                } else {
                    format!("{} effect, {} cell", effects.len(), cells.len())
                },
                width = 18
            );
            print_rows("", &effects, &config);
            print_rows("", &cells, &config);
            batch_reports.push(json!({
                "index": index,
                "index_end": end,
                "actions": sent,
                "mode": "live",
                "effects": effects.iter().map(row_json).collect::<Vec<_>>(),
                "cells": cells.iter().map(row_json).collect::<Vec<_>>(),
            }));
            index = end + 1;
            continue;
        }
        // Checkpoint mode: a full-state fetch waits for the apply barrier, so
        // it is authoritative and still needs no delta wait.
        let post_a = fetch(&a, &config.a.label)?;
        let post_b = fetch(&b, &config.b.label)?;
        end_a_hash = Some(state_hash(&post_a));
        end_b_hash = Some(state_hash(&post_b));
        let rows = all_diff(&post_a, &post_b);
        clean &= rows.is_empty();
        count_classes(&mut totals, &rows);
        let span = if index == end {
            format!("{index:02}")
        } else {
            format!("{index:02}-{end:02}")
        };
        println!(
            "{span:width$} {}",
            if rows.is_empty() {
                "ok".to_string()
            } else {
                format!("{} differences", rows.len())
            },
            width = 18
        );
        print_rows("", &rows, &config);
        batch_reports.push(json!({
            "index": index,
            "index_end": end,
            "actions": sent,
            "mode": "full-state",
            "effects": rows.iter().map(row_json).collect::<Vec<_>>(),
            "cells": [],
        }));
        index = end + 1;
    }

    clean &= settle_timeouts == 0;
    let mut final_rows = Vec::new();
    if config.reset {
        let (state_a, state_b) = reset_and_confirm(
            &mut a,
            &mut b,
            &config.a.label,
            &config.b.label,
            TOTAL_RESET,
        )?;
        final_rows = all_diff(&state_a, &state_b);
        print_rows("final reset", &final_rows, &config);
        clean &= final_rows.is_empty();
        count_classes(&mut totals, &final_rows);
    }

    println!();
    if clean {
        println!("no differences");
    } else {
        let total: usize = totals.values().sum();
        println!("{total} differences");
        for (class, count) in &totals {
            println!("  {count:4} {class}");
        }
    }

    if let Some(path) = &config.report {
        let document = json!({
            "a": {"label": config.a.label, "device": a.device, "id": a.id},
            "b": {"label": config.b.label, "device": b.device, "id": b.id},
            "seed": config.seed,
            "start_hash": start_hash,
            "settle_timeouts": settle_timeouts,
            "end_a_hash": end_a_hash,
            "end_b_hash": end_b_hash,
            "reset": reset_rows.iter().map(row_json).collect::<Vec<_>>(),
            "actions": action_reports,
            "batches": batch_reports,
            "final_reset": final_rows.iter().map(row_json).collect::<Vec<_>>(),
            "summary": {"clean": clean, "by_class": totals},
        });
        fs::write(
            path,
            serde_json::to_string_pretty(&document)
                .map_err(|error| format!("report: {error}"))?,
        )
        .map_err(|error| format!("write report {}: {error}", path.display()))?;
        println!("report written to {}", path.display());
    }
    Ok(clean)
}

fn main() -> ExitCode {
    let config = match Config::parse(env::args().skip(1)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(config) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("tm-diff: {error}");
            ExitCode::from(2)
        }
    }
}
