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

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value as Json};

use totalcontrol_server::record::{
    f32_value, parse_key, value_f32, Key, Record, Value, SEQUENCE_KEY, SESSION_ID_KEY,
};
use totalcontrol_server::remote_client::{value_matches, Client, SetOutcome};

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
    --settle-ms <n>        wait after each set before the fetch (default: 100)
    --reset-settle-ms <n>  wait after a Total Reset (default: 1000)
    --no-reset             keep the current state instead of a Total Reset
    --report <path>        write the JSON report
    --show <n>             rows per action in the summary (default: 8)

The script shape:

    {\"actions\": [
      {\"label\": \"input 1 fader\", \"set\": [[\"00000ec1\", -6.0]]},
      {\"label\": \"split\",         \"set\": [{\"key\": \"00004000\", \"value\": 0}]}
    ]}
";

/// Total Reset command records: the selector is an action, not stored state.
const RESET_KEY: Key = [0x05, 0x00, 0x00, 0xd0];
const RESET_NAMES_KEY: Key = [0x06, 0x00, 0x00, 0xd0];
const TOTAL_RESET: f32 = 5002.0;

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
    settle: Duration,
    reset_settle: Duration,
    reset: bool,
    report: Option<PathBuf>,
    show: usize,
}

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
            settle: Duration::from_millis(100),
            reset_settle: Duration::from_millis(1000),
            reset: true,
            report: None,
            show: 8,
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
                "--settle-ms" => {
                    config.settle = Duration::from_millis(value()?.parse().map_err(|_| "bad --settle-ms")?)
                }
                "--reset-settle-ms" => {
                    config.reset_settle =
                        Duration::from_millis(value()?.parse().map_err(|_| "bad --reset-settle-ms")?)
                }
                "--no-reset" => config.reset = false,
                "--report" => config.report = Some(PathBuf::from(value()?)),
                "--show" => config.show = value()?.parse().map_err(|_| "bad --show")?,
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
        if config.script.is_none() && config.random.is_none() {
            return Err("pass --script <path> or --random <n>".to_string());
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

fn reset_endpoint(client: &mut Client) -> Result<SetOutcome, String> {
    client
        .set_records(&[
            (RESET_KEY, f32_value(TOTAL_RESET)),
            (RESET_NAMES_KEY, f32_value(0.0)),
        ])
        .map_err(|error| format!("{}: Total Reset: {error}", client.device))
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

/// The records an action changed relative to the pre-action state.
fn changed_set(
    before: &State,
    after: &State,
) -> BTreeMap<Key, (Option<Value>, Option<Value>)> {
    let mut out = BTreeMap::new();
    let keys: BTreeSet<Key> = before.keys().chain(after.keys()).copied().collect();
    for key in keys {
        if key == SEQUENCE_KEY || key == SESSION_ID_KEY || NOISE_BLOCKS.contains(&key[3]) {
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

fn cell_inventory(state: &State) -> BTreeMap<CellId, (Key, f32)> {
    let mut out = BTreeMap::new();
    for (key, value) in state {
        if !is_cell(key) {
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
    const KINDS: [(&str, u32); 9] = [
        ("level", 4),
        ("pan", 4),
        ("solo", 1),
        ("in-link", 1),
        ("pb-link", 1),
        ("out-link", 1),
        ("mute", 1),
        ("level+pan", 2),
        ("link+cell", 1),
    ];
    for _ in 0..40 {
        let kind = rng.weighted(&KINDS);
        match kind {
            "level" | "pan" | "level+pan" => {
                let field = if kind == "level" { 0 } else { 1 };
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
                let pool: Vec<u8> = even_channels(a, block, 0)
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

fn outcome_name(outcome: SetOutcome) -> &'static str {
    match outcome {
        SetOutcome::Applied => "applied",
        SetOutcome::AppliedAfterResync => "resynced",
        SetOutcome::Unchanged => "unchanged",
        SetOutcome::Partial => "partial",
    }
}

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

fn run(config: Config) -> Result<bool, String> {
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
    if config.reset {
        let outcome_a = reset_endpoint(&mut a)?;
        let outcome_b = reset_endpoint(&mut b)?;
        println!(
            "total reset: {} {}, {} {}",
            config.a.label,
            outcome_name(outcome_a),
            config.b.label,
            outcome_name(outcome_b)
        );
        thread::sleep(config.reset_settle);
        reset_rows = mapped_diff(&fetch(&a, &config.a.label)?, &fetch(&b, &config.b.label)?);
        print_rows("reset state", &reset_rows, &config);
    }

    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    count_classes(&mut totals, &reset_rows);
    let mut clean = reset_rows.is_empty();

    let count = config.random.unwrap_or_else(|| actions.as_ref().map_or(0, Vec::len));
    let mut action_reports = Vec::with_capacity(count);
    let mut rng = Rng::new(config.seed);
    for index in 1..=count {
        let pre_a = snapshot(&a, &config.a.label)?;
        let pre_b = snapshot(&b, &config.b.label)?;
        let generated;
        let action: &Action = match (&actions, config.random) {
            (Some(actions), _) => &actions[index - 1],
            (None, Some(_)) => {
                let Some((label, set)) = choose_action(&mut rng, &pre_a, &pre_b) else {
                    println!("{index:02} no valid action");
                    action_reports.push(json!({
                        "index": index,
                        "skipped": "no valid action",
                    }));
                    continue;
                };
                generated = Action { label, set };
                &generated
            }
            (None, None) => return Err("no actions".to_string()),
        };
        let outcome_a = a
            .set_records(&action.set)
            .map_err(|error| format!("{}: set: {error}", config.a.label))?;
        let outcome_b = b
            .set_records(&action.set)
            .map_err(|error| format!("{}: set: {error}", config.b.label))?;
        if !config.settle.is_zero() {
            thread::sleep(config.settle);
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
            "{index:02} {:width$} {}={:<9} {}={:<9} {}",
            action.label,
            config.a.label,
            outcome_name(outcome_a),
            config.b.label,
            outcome_name(outcome_b),
            if differences == 0 {
                "ok".to_string()
            } else {
                format!("{} effect, {} cell", effects.len(), cells.len())
            },
            width = 18
        );
        print_rows("", &effects, &config);
        print_rows("", &cells, &config);
        action_reports.push(json!({
            "index": index,
            "label": action.label,
            "records": action.set.iter().map(|(key, value)| json!({
                "key": hex(key),
                "name": describe(key),
                "value": value_f32(value),
            })).collect::<Vec<_>>(),
            "a": outcome_name(outcome_a),
            "b": outcome_name(outcome_b),
            "effects": effects.iter().map(row_json).collect::<Vec<_>>(),
            "cells": cells.iter().map(row_json).collect::<Vec<_>>(),
        }));
    }

    let mut final_rows = Vec::new();
    if config.reset {
        reset_endpoint(&mut a)?;
        reset_endpoint(&mut b)?;
        thread::sleep(config.reset_settle);
        final_rows = mapped_diff(&fetch(&a, &config.a.label)?, &fetch(&b, &config.b.label)?);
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
            "reset": reset_rows.iter().map(row_json).collect::<Vec<_>>(),
            "actions": action_reports,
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
