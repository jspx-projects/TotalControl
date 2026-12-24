//! The settings these dialogs edit.
//!
//! TCS settings are authoritative.  The dialogs read and write the OSC,
//! MIDI and startup pages through the daemon socket (`td.rs`); this
//! module only shapes the values.  A `host-settings.json` file is still
//! read once as a display seed when no daemon answers, because TCS
//! imports it at its first start after the store split.  Nothing here
//! writes that file.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const SCHEMA: u32 = 1;

fn schema() -> u32 {
    SCHEMA
}

fn recv_port() -> u16 {
    7001
}

fn send_port() -> u16 {
    9001
}

fn send_host() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// Which TotalMix FX OSC compatibility mode the surface speaks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OscDialect {
    /// Banked OSC 1.96 address space (TotalMix FX 1.96).
    #[default]
    Classic,
    /// Absolute-channel TotalMix FX 2.1+ address space.
    Global,
}

/// What a mixer GUI writes to the device on its first connect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncDirection {
    /// Read the device into the mixer GUI.  The safe default, no writes.
    #[default]
    DeviceToGui,
    /// Write the saved mixer scene into the device.
    GuiToDevice,
}

impl SyncDirection {
    fn as_str(self) -> &'static str {
        match self {
            Self::DeviceToGui => "DeviceToGui",
            Self::GuiToDevice => "GuiToDevice",
        }
    }

    fn from_str(value: &str) -> Self {
        match value {
            "GuiToDevice" => Self::GuiToDevice,
            _ => Self::DeviceToGui,
        }
    }
}

/// One controller option value: a checkbox boolean or a choice string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ControllerValue {
    Bool(bool),
    Choice(String),
}

/// One device's controller choice: input and output enable plus the
/// protocol id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceChoice {
    pub input: bool,
    pub output: bool,
    pub protocol: String,
    /// Keys this dialog does not model, carried through unchanged.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The generic MIDI controller settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerSettings {
    pub enabled: bool,
    pub show_log: bool,
    pub devices: BTreeMap<String, DeviceChoice>,
    pub values: BTreeMap<String, BTreeMap<String, ControllerValue>>,
    pub assignments: BTreeMap<String, BTreeMap<String, String>>,
    /// Keys this dialog does not model, carried through unchanged.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ControllerSettings {
    pub fn device(&self, key: &str) -> DeviceChoice {
        self.devices.get(key).cloned().unwrap_or_default()
    }

    pub fn values_for(&self, protocol: &str) -> BTreeMap<String, ControllerValue> {
        self.values.get(protocol).cloned().unwrap_or_default()
    }

    pub fn assignments_for(&self, protocol: &str) -> BTreeMap<String, String> {
        self.assignments.get(protocol).cloned().unwrap_or_default()
    }
}

/// The part of `host-settings.json` these dialogs own.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(default = "schema")]
    pub schema: u32,
    pub osc_enabled: bool,
    pub osc_mode: OscDialect,
    #[serde(default = "recv_port")]
    pub osc_recv_port: u16,
    #[serde(default = "send_port")]
    pub osc_send_port: u16,
    #[serde(default = "send_host")]
    pub osc_send_host: IpAddr,
    pub controllers: ControllerSettings,

    /// The unit whose rows the TotalControl page edits.
    #[serde(default)]
    pub active_unit: Option<String>,
    /// The per-unit settings the TotalControl page edits.  Each entry is a
    /// JSON object; keys this crate does not model are carried through.
    #[serde(default)]
    pub units: BTreeMap<String, Value>,
    /// Opt-in host audio performance mode.
    #[serde(default)]
    pub audio_performance: bool,
    /// Allowed CPU wake latency for the performance mode, microseconds.
    #[serde(default)]
    pub audio_perf_max_sleep_us: i32,

    /// Everything else in the document, carried through unchanged.
    #[serde(flatten)]
    pub extra: Map<String, Value>,

    /// Editable text of the port and host fields, kept while a partly
    /// typed value is not a valid port or address yet.
    #[serde(skip)]
    pub recv_text: String,
    #[serde(skip)]
    pub send_text: String,
    #[serde(skip)]
    pub host_text: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            osc_enabled: false,
            osc_mode: OscDialect::Classic,
            osc_recv_port: recv_port(),
            osc_send_port: send_port(),
            osc_send_host: send_host(),
            controllers: ControllerSettings::default(),
            active_unit: None,
            units: BTreeMap::new(),
            audio_performance: false,
            audio_perf_max_sleep_us: 0,
            extra: Map::new(),
            recv_text: recv_port().to_string(),
            send_text: send_port().to_string(),
            host_text: send_host().to_string(),
        }
    }
}

/// `$XDG_CONFIG_HOME/totalcontrol/host-settings.json`.
pub fn path() -> Option<PathBuf> {
    totalcontrol_core::workspace::host_settings_path()
}

impl Settings {
    pub fn load() -> Self {
        path().map(|path| Self::load_from(&path)).unwrap_or_default()
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        let mut settings: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        settings.recv_text = settings.osc_recv_port.to_string();
        settings.send_text = settings.osc_send_port.to_string();
        settings.host_text = settings.osc_send_host.to_string();
        settings
    }

    /// The startup direction stored for one unit.
    pub fn sync_direction(&self, key: &str) -> SyncDirection {
        self.units
            .get(key)
            .and_then(|unit| unit.get("sync_direction"))
            .and_then(Value::as_str)
            .map(SyncDirection::from_str)
            .unwrap_or_default()
    }

    pub fn set_sync_direction(&mut self, key: &str, direction: SyncDirection) {
        self.unit_mut(key)
            .insert("sync_direction".into(), Value::from(direction.as_str()));
    }

    /// Whether the mixer writes its scene on every connect for one unit.
    pub fn always_init_device(&self, key: &str) -> bool {
        self.units
            .get(key)
            .and_then(|unit| unit.get("always_init_device"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_always_init_device(&mut self, key: &str, on: bool) {
        self.unit_mut(key)
            .insert("always_init_device".into(), Value::from(on));
    }

    /// Add a unit the settings document does not name yet.  An existing
    /// entry is left as it is, so a hand-edited value survives.
    pub fn ensure_unit(&mut self, key: &str, model: &str, serial: Option<&str>) {
        if self.units.contains_key(key) {
            return;
        }
        let mut unit = Map::new();
        unit.insert("model".into(), Value::from(model));
        if let Some(serial) = serial.filter(|serial| !serial.is_empty()) {
            unit.insert("serial".into(), Value::from(serial));
        }
        self.units.insert(key.to_string(), Value::Object(unit));
    }

    fn unit_mut(&mut self, key: &str) -> &mut Map<String, Value> {
        let unit = self
            .units
            .entry(key.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !unit.is_object() {
            *unit = Value::Object(Map::new());
        }
        unit.as_object_mut().expect("made an object")
    }

    /// The OSC page change for the current values.
    pub fn osc_change(&self) -> Value {
        serde_json::json!({
            "enabled": self.osc_enabled,
            "mode": match self.osc_mode {
                OscDialect::Classic => "classic",
                OscDialect::Global => "global",
            },
            "recv_port": self.osc_recv_port,
            "send_port": self.osc_send_port,
            "send_host": self.osc_send_host.to_string(),
        })
    }

    /// Adopt one OSC page as TCS reports it.
    pub fn apply_osc_page(&mut self, page: &Value) {
        if let Some(value) = page.get("enabled").and_then(Value::as_bool) {
            self.osc_enabled = value;
        }
        if let Some(mode) = page.get("mode").and_then(Value::as_str) {
            self.osc_mode = if mode == "global" {
                OscDialect::Global
            } else {
                OscDialect::Classic
            };
        }
        if let Some(port) = page.get("recv_port").and_then(Value::as_u64) {
            self.osc_recv_port = port as u16;
            self.recv_text = self.osc_recv_port.to_string();
        }
        if let Some(port) = page.get("send_port").and_then(Value::as_u64) {
            self.osc_send_port = port as u16;
            self.send_text = self.osc_send_port.to_string();
        }
        if let Some(host) = page.get("send_host").and_then(Value::as_str) {
            if let Ok(host) = host.parse() {
                self.osc_send_host = host;
                self.host_text = self.osc_send_host.to_string();
            }
        }
    }

    /// The MIDI page change for the current controller settings.
    pub fn midi_change(&self) -> Value {
        serde_json::to_value(&self.controllers).unwrap_or(Value::Null)
    }

    /// Adopt one MIDI page as TCS reports it.
    pub fn apply_midi_page(&mut self, page: &Value) {
        if let Ok(controllers) = serde_json::from_value::<ControllerSettings>(page.clone()) {
            self.controllers = controllers;
        }
    }

    /// The startup page change for one unit.  The persisted policy is
    /// `totalcontrol` when either legacy answer asks TCS to write its
    /// state without asking.
    pub fn startup_change(&self, key: &str) -> Value {
        let totalcontrol = self.always_init_device(key)
            || self.sync_direction(key) == SyncDirection::GuiToDevice;
        serde_json::json!({
            "policy": if totalcontrol { "totalcontrol" } else { "ask" },
            "audio_performance": self.audio_performance,
            "audio_perf_max_sleep_us": self.audio_perf_max_sleep_us,
        })
    }

    /// Adopt one startup page as TCS reports it for one unit.
    pub fn apply_startup_page(&mut self, key: &str, page: &Value) {
        if let Some(policy) = page.get("policy").and_then(Value::as_str) {
            let direction = if policy == "totalcontrol" {
                SyncDirection::GuiToDevice
            } else {
                SyncDirection::DeviceToGui
            };
            self.set_sync_direction(key, direction);
        }
        if let Some(value) = page.get("audio_performance").and_then(Value::as_bool) {
            self.audio_performance = value;
        }
        if let Some(value) = page.get("audio_perf_max_sleep_us").and_then(Value::as_i64) {
            self.audio_perf_max_sleep_us = value as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ControllerSettings, OscDialect, Settings};
    use serde_json::json;

    #[test]
    fn an_osc_page_round_trips_through_the_change() {
        let mut settings = Settings::default();
        settings.apply_osc_page(&json!({
            "enabled": true, "mode": "global", "recv_port": 7100,
            "send_port": 9100, "send_host": "127.0.0.2"
        }));
        assert!(settings.osc_enabled);
        assert_eq!(settings.osc_mode, OscDialect::Global);
        assert_eq!(settings.osc_recv_port, 7100);
        assert_eq!(settings.recv_text, "7100");
        assert_eq!(settings.osc_send_port, 9100);
        assert_eq!(settings.osc_send_host.to_string(), "127.0.0.2");
        assert_eq!(settings.osc_change()["mode"], json!("global"));
        assert_eq!(settings.osc_change()["recv_port"], json!(7100));
    }

    #[test]
    fn controller_choices_round_trip() {
        let settings: ControllerSettings = serde_json::from_str(
            r#"{"enabled":true,"show_log":false,
                "devices":{"device:0":{"input":true,"output":false,"protocol":"mackie_control"}},
                "values":{"mackie_control":{"peak_hold":true,"step":"standard"}},
                "assignments":{"mackie_control":{"strip1":"volume"}}}"#,
        )
        .expect("parse controller settings");
        assert!(settings.enabled);
        assert!(settings.device("device:0").input);
        assert_eq!(
            settings.values_for("mackie_control").get("step"),
            Some(&super::ControllerValue::Choice("standard".into()))
        );
        assert_eq!(
            settings.assignments_for("mackie_control").get("strip1"),
            Some(&"volume".to_string())
        );
    }

    #[test]
    fn a_missing_document_loads_defaults() {
        let settings = Settings::load_from(std::path::Path::new("/nonexistent/host-settings.json"));
        assert_eq!(settings.osc_recv_port, 7001);
        assert_eq!(settings.osc_send_port, 9001);
        assert_eq!(settings.recv_text, "7001");
        assert!(!settings.osc_enabled);
    }

    #[test]
    fn a_malformed_document_loads_defaults() {
        let path = std::env::temp_dir().join(format!(
            "totaldaemon-settings-bad-{}.json",
            std::process::id()
        ));
        let original = "{ not json";
        std::fs::write(&path, original).expect("write fixture");
        let settings = Settings::load_from(&path);
        assert_eq!(settings.osc_recv_port, 7001);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_startup_change_carries_the_policy_and_audio_rows() {
        let mut settings = Settings::default();
        settings.ensure_unit("u", "Fireface UCX", Some("x"));
        settings.set_sync_direction("u", super::SyncDirection::GuiToDevice);
        settings.audio_performance = true;
        settings.audio_perf_max_sleep_us = 10;
        let change = settings.startup_change("u");
        assert_eq!(change["policy"], json!("totalcontrol"));
        assert_eq!(change["audio_performance"], json!(true));
        assert_eq!(change["audio_perf_max_sleep_us"], json!(10));
        settings.set_sync_direction("u", super::SyncDirection::DeviceToGui);
        settings.apply_startup_page("u", &change);
        assert_eq!(
            settings.sync_direction("u"),
            super::SyncDirection::GuiToDevice
        );
        assert!(settings.audio_performance);
    }

    #[test]
    fn a_missing_unit_entry_is_added_without_replacing_another() {
        let mut settings = Settings::default();
        settings.ensure_unit("u", "Fireface UCX", Some("1"));
        settings.ensure_unit("u", "Fireface UCX", Some("2"));
        assert_eq!(settings.units["u"]["model"], json!("Fireface UCX"));
        assert_eq!(settings.units["u"]["serial"], json!("1"));
        assert_eq!(settings.sync_direction("u"), super::SyncDirection::DeviceToGui);
        assert!(!settings.always_init_device("u"));
    }

    #[test]
    fn unknown_controller_keys_survive_a_midi_page() {
        let mut settings = Settings::default();
        settings.apply_midi_page(&json!({
            "enabled": true, "future_key": 42,
            "devices": {"device:0": {"input": true, "output": false,
                "protocol": "mackie_control", "future_device_key": "keep"}},
            "values": {}, "assignments": {}
        }));
        assert!(settings.controllers.enabled);
        let change = settings.midi_change();
        assert_eq!(change["future_key"], json!(42));
        assert_eq!(change["devices"]["device:0"]["future_device_key"], json!("keep"));
    }
}
