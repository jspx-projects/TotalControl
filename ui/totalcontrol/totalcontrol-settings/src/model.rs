//! The settings document TotalControl edits.
//!
//! The four dialogs read and write the same `host-settings.json` the mixer
//! uses, so a change made here is what the next mixer start reads.  Fields
//! this crate does not model are carried through untouched, because the
//! document is shared with other parts of the suite.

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

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or_else(|| "no configuration directory".to_string())?;
        self.save_to(&path)
    }

    /// Write the fields this dialog owns back into the document, leaving
    /// every other key as the file has it now.
    ///
    /// A file that exists but does not parse is never overwritten.  The
    /// dialogs are temporary and must not silently discard the rest of the
    /// shared settings document.
    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let mut document: Map<String, Value> = match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(map)) => map,
                Ok(_) => {
                    return Err(format!(
                        "{} is not a JSON object; refusing to overwrite it",
                        path.display()
                    ))
                }
                Err(error) => {
                    return Err(format!(
                        "{} is not valid JSON; refusing to overwrite it: {error}",
                        path.display()
                    ))
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Err(error) => {
                return Err(format!(
                    "cannot read {}: {error}; refusing to overwrite it",
                    path.display()
                ))
            }
        };
        document.insert("schema".into(), Value::from(self.schema));
        document.insert("osc_enabled".into(), Value::from(self.osc_enabled));
        document.insert(
            "osc_mode".into(),
            serde_json::to_value(self.osc_mode).map_err(|error| error.to_string())?,
        );
        document.insert("osc_recv_port".into(), Value::from(self.osc_recv_port));
        document.insert("osc_send_port".into(), Value::from(self.osc_send_port));
        document.insert(
            "osc_send_host".into(),
            Value::from(self.osc_send_host.to_string()),
        );
        document.insert(
            "controllers".into(),
            serde_json::to_value(&self.controllers).map_err(|error| error.to_string())?,
        );
        if let Some(active) = &self.active_unit {
            document.insert("active_unit".into(), Value::from(active.clone()));
        }
        if !self.units.is_empty() {
            document.insert(
                "units".into(),
                serde_json::to_value(&self.units).map_err(|error| error.to_string())?,
            );
        }
        document.insert(
            "audio_performance".into(),
            Value::from(self.audio_performance),
        );
        document.insert(
            "audio_perf_max_sleep_us".into(),
            Value::from(self.audio_perf_max_sleep_us),
        );
        for (key, value) in &self.extra {
            document.entry(key.clone()).or_insert_with(|| value.clone());
        }
        let text = serde_json::to_string_pretty(&Value::Object(document))
            .map_err(|error| error.to_string())?;
        totalcontrol_core::workspace::write_atomic(path, &text).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{ControllerSettings, OscDialect, Settings};
    use serde_json::json;

    /// A document written by another part of the suite keeps every key this
    /// crate does not model, and the dialog's own keys land as typed.
    #[test]
    fn unknown_keys_survive_a_save() {
        let path = std::env::temp_dir().join(format!(
            "totaldaemon-settings-test-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"schema":1,"active_unit":"u","units":{"u":{"model":"Fireface UCX"}},
                "osc_enabled":false,"osc_mode":"classic","osc_recv_port":7001,
                "osc_send_port":9001,"osc_send_host":"127.0.0.1"}"#,
        )
        .expect("write fixture");
        let mut settings = Settings::load_from(&path);
        settings.osc_enabled = true;
        settings.osc_mode = OscDialect::Global;
        settings.osc_recv_port = 7100;
        settings.save_to(&path).expect("save");
        let text = std::fs::read_to_string(&path).expect("read back");
        let document: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(document["osc_enabled"], json!(true));
        assert_eq!(document["osc_mode"], json!("global"));
        assert_eq!(document["osc_recv_port"], json!(7100));
        assert_eq!(document["active_unit"], json!("u"));
        assert_eq!(document["units"]["u"]["model"], json!("Fireface UCX"));
        let _ = std::fs::remove_file(&path);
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
    fn a_malformed_document_is_not_overwritten() {
        let path = std::env::temp_dir().join(format!(
            "totaldaemon-settings-bad-{}.json",
            std::process::id()
        ));
        let original = "{ not json";
        std::fs::write(&path, original).expect("write fixture");
        let settings = Settings::load_from(&path);
        let error = settings.save_to(&path).expect_err("must refuse");
        assert!(error.contains("refusing to overwrite"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_totalcontrol_rows_keep_every_other_unit_key() {
        let path = std::env::temp_dir().join(format!(
            "totaldaemon-settings-totalcontrol-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"schema":1,"active_unit":"u","osc_enabled":false,
                "osc_mode":"classic","osc_recv_port":7001,
                "osc_send_port":9001,"osc_send_host":"127.0.0.1",
                "audio_performance":false,"audio_perf_max_sleep_us":0,
                "units":{"u":{"model":"Fireface UCX","serial":"x",
                  "current_workspace":"/tmp/current.tcws","future_key":7}}}"#,
        )
        .expect("write fixture");
        let mut settings = Settings::load_from(&path);
        settings.ensure_unit("u", "Fireface UCX", Some("x"));
        settings.set_sync_direction("u", super::SyncDirection::GuiToDevice);
        settings.set_always_init_device("u", true);
        settings.audio_performance = true;
        settings.audio_perf_max_sleep_us = 10;
        settings.save_to(&path).expect("save");
        let document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).expect("valid JSON");
        assert_eq!(document["units"]["u"]["sync_direction"], json!("GuiToDevice"));
        assert_eq!(document["units"]["u"]["always_init_device"], json!(true));
        assert_eq!(document["units"]["u"]["future_key"], json!(7));
        assert_eq!(
            document["units"]["u"]["current_workspace"],
            json!("/tmp/current.tcws")
        );
        assert_eq!(document["audio_performance"], json!(true));
        assert_eq!(document["audio_perf_max_sleep_us"], json!(10));
        let _ = std::fs::remove_file(&path);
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
    fn unknown_controller_keys_survive_a_save() {
        let path = std::env::temp_dir().join(format!(
            "totaldaemon-settings-controller-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"schema":1,"osc_enabled":false,"osc_mode":"classic",
                "osc_recv_port":7001,"osc_send_port":9001,
                "osc_send_host":"127.0.0.1",
                "controllers":{"enabled":true,"future_key":42,
                  "devices":{"device:0":{"input":true,"output":false,
                    "protocol":"mackie_control","future_device_key":"keep"}}}}"#,
        )
        .expect("write fixture");
        let mut settings = Settings::load_from(&path);
        settings.osc_enabled = true;
        settings.save_to(&path).expect("save");
        let document: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).expect("valid JSON");
        assert_eq!(document["controllers"]["future_key"], json!(42));
        assert_eq!(
            document["controllers"]["devices"]["device:0"]["future_device_key"],
            json!("keep")
        );
        let _ = std::fs::remove_file(&path);
    }
}
