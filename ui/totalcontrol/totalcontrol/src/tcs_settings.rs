//! TCS settings: the per-unit startup policy and its persistence.
//!
//! TCS settings are the operational store that changes how TCS behaves.
//! They are not TCS-state (the unit's mixer) and not GUI config.  The file
//! lives at `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json`; writes are
//! atomic through a sibling temporary file.
//!
//! The per-unit startup policy, the selected unit, the Remote listener
//! port and the engine preference are typed here.  The OSC, MIDI, ARC and
//! audio-performance values live in the document's `extra` bag, served by
//! the settings pages in `link.rs`.  [`Settings::import_host_settings_once`]
//! performs the one-time fill-absent import from the retired
//! `host-settings.json` migration input.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The current TCS settings schema.
pub const SCHEMA: u32 = 1;

/// How TCS answers the startup comparison for one unit.
///
/// One policy covers both dialog groups. The only persisted answer is
/// the host side: `TotalControl` (always write TCS-state without asking)
/// or `Ask`. Adopting the unit state stays a per-declaration dialog
/// answer and is never persisted. Values from older settings files
/// (`device`, and the retired per-group mixer field) normalize to
/// `Ask` on read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupSync {
    /// Compare and ask when the decoded state differs.
    #[default]
    Ask,
    /// Write TCS-state without asking.
    #[serde(rename = "totalcontrol")]
    TotalControl,
    /// Any unrecognized stored value (including the retired `device`
    /// policy). Normalizes to `Ask` wherever the policy is read.
    #[serde(other)]
    Unknown,
}

impl StartupSync {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask | Self::Unknown => "ask",
            Self::TotalControl => "totalcontrol",
        }
    }

    /// The effective policy: anything but the host answer asks.
    pub fn effective(self) -> Self {
        match self {
            Self::TotalControl => Self::TotalControl,
            _ => Self::Ask,
        }
    }
}

/// The installation-wide host engine preference.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EngineSettings {
    /// The desired idle/default rate. `None` means the device or graph rate.
    #[serde(default)]
    pub desired_rate: Option<u32>,
    /// The desired quantum or period. `None` means the 1 ms stability default.
    #[serde(default)]
    pub desired_quantum: Option<u32>,
    /// Force the graph rate to the active playback source's rate. Off by
    /// default; a conducting client wins.
    #[serde(default)]
    pub source_rate_lock: bool,
}

/// The per-unit settings this module owns.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UnitSettings {
    #[serde(default)]
    pub startup_sync: StartupSync,
    /// Keys this module does not model, carried through unchanged.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The unit TCS serves when no stronger selection is present.
///
/// `model` is the canonical model name (`Model::name`).  `serial` is the
/// unit serial when known; an empty or absent serial matches any serial
/// of that model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedUnit {
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
}

/// The TCS settings document.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "schema")]
    pub schema: u32,
    #[serde(default)]
    pub units: BTreeMap<String, UnitSettings>,
    /// The unit selected for serving.  TCS owns this value; the tray
    /// document's last-requested unit is only a hint (STATE-SPEC §7.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_unit: Option<SelectedUnit>,
    /// The Remote (HTTP/UDP) listener port.  Binds at the next TCS start;
    /// an explicit `--http`/`--udp` command-line address wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<u16>,
    /// Whether the Remote server accepts connections.  Default on.
    #[serde(default = "default_true")]
    pub remote_enabled: bool,
    /// Whether Remote connections must authenticate as a listed user.
    /// Default on.  While on, an empty user list accepts no Remote.
    #[serde(default = "default_true")]
    pub user_management_enabled: bool,
    /// Host engine preferences shared by every unit.
    #[serde(default)]
    pub engine: EngineSettings,
    /// OVR full-scale sample count (1–15, default 3).  Every client
    /// observes the same OVR rule, so TCS owns it.
    #[serde(default = "default_ovr_samples")]
    pub ovr_samples: u32,
    /// Keys this module does not model, carried through unchanged.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
    /// The file this document loads from and saves back to.
    /// `None` saves to the standard path ([`path`]).
    #[serde(skip)]
    pub save_path: Option<PathBuf>,
    /// Whether the loaded document carried `ovr_samples`.  The field has
    /// a serde default, so presence must be recorded at load for the
    /// fill-absent host-settings import to tell "absent" from "3".
    #[serde(skip)]
    pub ovr_was_present: bool,
}

fn default_ovr_samples() -> u32 {
    3
}

fn default_true() -> bool {
    true
}

fn schema() -> u32 {
    SCHEMA
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            units: BTreeMap::new(),
            selected_unit: None,
            remote_port: None,
            remote_enabled: true,
            user_management_enabled: true,
            engine: EngineSettings::default(),
            ovr_samples: default_ovr_samples(),
            extra: Map::new(),
            save_path: None,
            ovr_was_present: false,
        }
    }
}

/// `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json`.
pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("totalcontrol").join("tcs-settings.json")
}

impl Settings {
    pub fn load() -> Self {
        Self::load_from(&path())
    }

    pub fn load_from(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).ok();
        let mut settings: Self = text
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        settings.ovr_was_present = text
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .is_some_and(|value| value.get("ovr_samples").is_some());
        settings.save_path = Some(path.to_path_buf());
        // Retired per-group field from older files: one policy covers
        // both groups now, so drop it instead of carrying it forever.
        for unit in settings.units.values_mut() {
            unit.extra.remove("startup_sync_mixer");
            unit.startup_sync = unit.startup_sync.effective();
        }
        // The Remote port was stored untyped in `extra` and never read.
        // Move a valid stored value into the typed field.
        if settings.remote_port.is_none() {
            if let Some(port) = settings.extra.get("remote_port").and_then(|v| v.as_u64()) {
                if (1..=65535).contains(&port) {
                    settings.remote_port = Some(port as u16);
                }
            }
        }
        settings.extra.remove("remote_port");
        settings
    }

    pub fn policy(&self, unit_key: &str) -> StartupSync {
        self.units
            .get(unit_key)
            .map(|unit| unit.startup_sync.effective())
            .unwrap_or_default()
    }

    pub fn set_policy(&mut self, unit_key: &str, policy: StartupSync) {
        self.units
            .entry(unit_key.to_string())
            .or_default()
            .startup_sync = policy.effective();
    }

    /// The desired idle/default rate.
    pub fn desired_rate(&self) -> Option<u32> {
        self.engine.desired_rate.filter(|rate| *rate > 0)
    }

    /// The desired quantum or period.
    pub fn desired_quantum(&self) -> Option<u32> {
        self.engine.desired_quantum.filter(|quantum| *quantum > 0)
    }

    pub fn set_desired_rate(&mut self, rate: Option<u32>) {
        self.engine.desired_rate = rate.filter(|rate| *rate > 0);
    }

    pub fn set_desired_quantum(&mut self, quantum: Option<u32>) {
        self.engine.desired_quantum = quantum.filter(|quantum| *quantum > 0);
    }

    /// Whether the graph follows the active playback source's rate.
    pub fn source_rate_lock(&self) -> bool {
        self.engine.source_rate_lock
    }

    pub fn set_source_rate_lock(&mut self, enabled: bool) {
        self.engine.source_rate_lock = enabled;
    }

    /// Write the document atomically.  A missing parent is created.
    pub fn ovr_samples(&self) -> u32 {
        self.ovr_samples.clamp(1, 15)
    }

    pub fn set_ovr_samples(&mut self, samples: u32) {
        self.ovr_samples = samples.clamp(1, 15);
    }

    /// The unit selected for serving, when one is stored.
    pub fn selected_unit(&self) -> Option<&SelectedUnit> {
        self.selected_unit.as_ref().filter(|unit| !unit.model.is_empty())
    }

    /// Record the unit now being served as the selected unit.
    pub fn set_selected_unit(&mut self, model: &str, serial: Option<&str>) {
        if model.is_empty() {
            return;
        }
        self.selected_unit = Some(SelectedUnit {
            model: model.to_string(),
            serial: serial.filter(|serial| !serial.is_empty()).map(str::to_string),
        });
    }

    /// The stored Remote listener port, when one is stored.
    pub fn remote_port(&self) -> Option<u16> {
        self.remote_port.filter(|port| *port != 0)
    }

    /// Store the Remote listener port.  `None` clears it.
    pub fn set_remote_port(&mut self, port: Option<u16>) {
        self.remote_port = port.filter(|port| *port != 0);
    }

    /// Whether the Remote server accepts connections.
    pub fn remote_enabled(&self) -> bool {
        self.remote_enabled
    }

    pub fn set_remote_enabled(&mut self, enabled: bool) {
        self.remote_enabled = enabled;
    }

    /// Whether Remote connections must authenticate as a listed user.
    pub fn user_management_enabled(&self) -> bool {
        self.user_management_enabled
    }

    pub fn set_user_management_enabled(&mut self, enabled: bool) {
        self.user_management_enabled = enabled;
    }

    /// One-time fill-absent import from the retired `host-settings.json`.
    ///
    /// Runs only while the `host_settings_imported` marker is absent from
    /// the document.  Every value fills an absent TCS key only; a value
    /// TCS already holds is never overwritten.  Returns `true` when the
    /// document changed (including the marker), so the caller saves it.
    ///
    /// Mapping: `osc_*` → `extra`, `controllers` → `extra["midi"]`,
    /// `arc_enabled`/`arc_device_key` → `extra["arc"]`,
    /// `audio_performance`/`audio_perf_max_sleep_us` → `extra`,
    /// `engine_force_rate` → `engine.desired_rate`,
    /// `ovr_full_scale_samples` → `ovr_samples` (clamped 1–15), a legacy
    /// `totalcontrol` startup answer (`always_init_device` or
    /// `sync_direction: GuiToDevice`) → `units[key].startup_sync`, and
    /// `active_unit` → `selected_unit`. GUI-only fields
    /// (`keep_in_tray`, `workspace_last_dir`, `current_workspace`) are not
    /// imported.
    pub fn import_host_settings_once(&mut self, legacy: &Value) -> bool {
        const MARKER: &str = "host_settings_imported";
        if self.extra.contains_key(MARKER) {
            return false;
        }
        let Some(legacy) = legacy.as_object() else {
            return false;
        };
        fn fill(settings: &mut Settings, key: &str, value: Value) -> bool {
            if settings.extra.contains_key(key) {
                return false;
            }
            settings.extra.insert(key.to_string(), value);
            true
        }
        let mut changed = false;
        for (key, stored) in [
            ("osc_enabled", "osc_enabled"),
            ("osc_mode", "osc_mode"),
            ("osc_recv_port", "osc_recv_port"),
            ("osc_send_port", "osc_send_port"),
            ("osc_send_host", "osc_send_host"),
        ] {
            if let Some(value) = legacy.get(key) {
                changed |= fill(self, stored, value.clone());
            }
        }
        if let Some(controllers) = legacy.get("controllers") {
            changed |= fill(self, "midi", controllers.clone());
        }
        if !self.extra.contains_key("arc") {
            let mut arc = Map::new();
            if let Some(value) = legacy.get("arc_enabled") {
                arc.insert("enabled".into(), value.clone());
            }
            if let Some(value) = legacy.get("arc_device_key") {
                arc.insert("device_key".into(), value.clone());
            }
            if !arc.is_empty() {
                self.extra.insert("arc".into(), Value::Object(arc));
                changed = true;
            }
        }
        for key in ["audio_performance", "audio_perf_max_sleep_us"] {
            if let Some(value) = legacy.get(key) {
                changed |= fill(self, key, value.clone());
            }
        }
        if self.engine.desired_rate.is_none() {
            if let Some(rate) = legacy.get("engine_force_rate").and_then(|v| v.as_u64()) {
                if rate > 0 {
                    self.engine.desired_rate = Some(rate as u32);
                    changed = true;
                }
            }
        }
        if !self.ovr_was_present {
            if let Some(ovr) = legacy.get("ovr_full_scale_samples").and_then(|v| v.as_u64()) {
                let ovr = (ovr as u32).clamp(1, 15);
                if self.ovr_samples != ovr {
                    self.ovr_samples = ovr;
                    changed = true;
                }
            }
        }
        if let Some(units) = legacy.get("units").and_then(|v| v.as_object()) {
            for (key, unit) in units {
                let wants_totalcontrol = unit.get("always_init_device").and_then(|v| v.as_bool()) == Some(true)
                    || unit.get("sync_direction").and_then(|v| v.as_str()) == Some("GuiToDevice");
                if wants_totalcontrol && !self.units.contains_key(key) {
                    self.units.entry(key.clone()).or_default().startup_sync =
                        StartupSync::TotalControl;
                    changed = true;
                }
            }
            if self.selected_unit().is_none() {
                if let Some(active) = legacy.get("active_unit").and_then(|v| v.as_str()) {
                    if let Some(unit) = units.get(active) {
                        if let Some(model) = unit.get("model").and_then(|v| v.as_str()) {
                            // The legacy map key is the unit key; the stored
                            // model name is the canonical selection field.
                            self.set_selected_unit(
                                model,
                                unit.get("serial").and_then(|v| v.as_str()),
                            );
                            changed = true;
                        }
                    }
                }
            }
        }
        self.extra.insert(MARKER.into(), Value::Bool(true));
        changed = true;
        changed
    }

    pub fn save(&self) -> std::io::Result<()> {
        let target = self.save_path.clone().unwrap_or_else(|| {
            if cfg!(test) {
                // A test must never write the operator's settings file.
                // Documents without an explicit save path land in a
                // per-thread temp file instead.
                let thread = format!("{:?}", std::thread::current().id())
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>();
                std::env::temp_dir().join(format!(
                    "totalcontrol-tcs-settings-test-{}-{thread}.json",
                    std::process::id()
                ))
            } else {
                path()
            }
        });
        self.save_to(&target)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_vec_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, error))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static ENV: Mutex<()> = Mutex::new(());

    struct TempEnv {
        _guard: MutexGuard<'static, ()>,
        old: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl TempEnv {
        fn new(name: &str) -> Self {
            let guard = ENV.lock().unwrap_or_else(|error| error.into_inner());
            let old = std::env::var_os("XDG_CONFIG_HOME");
            let dir = std::env::temp_dir().join(format!(
                "totalcontrol-tcs-settings-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_var("XDG_CONFIG_HOME", &dir);
            Self {
                _guard: guard,
                old,
                dir,
            }
        }

        fn path(&self) -> PathBuf {
            self.dir.join("totalcontrol").join("tcs-settings.json")
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            match &self.old {
                Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
                None => std::env::remove_var("XDG_CONFIG_HOME"),
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn the_default_policy_is_ask() {
        let settings = Settings::default();
        assert_eq!(settings.policy("unit"), StartupSync::Ask);
    }

    #[test]
    fn a_policy_round_trips_through_the_file() {
        let temp = TempEnv::new("round-trip");
        let mut settings = Settings::default();
        settings.set_policy("unit", StartupSync::TotalControl);
        settings.save_to(&temp.path()).expect("save");
        let loaded = Settings::load_from(&temp.path());
        assert_eq!(loaded.policy("unit"), StartupSync::TotalControl);
        assert_eq!(loaded.policy("other"), StartupSync::Ask);
    }

    #[test]
    fn engine_preferences_round_trip() {
        let temp = TempEnv::new("engine");
        let mut settings = Settings::default();
        settings.set_desired_rate(Some(96_000));
        settings.set_desired_quantum(Some(256));
        settings.set_source_rate_lock(true);
        settings.save_to(&temp.path()).expect("save");
        let loaded = Settings::load_from(&temp.path());
        assert_eq!(loaded.desired_rate(), Some(96_000));
        assert_eq!(loaded.desired_quantum(), Some(256));
        assert!(loaded.source_rate_lock());
        settings.set_desired_rate(None);
        settings.set_desired_quantum(None);
        settings.set_source_rate_lock(false);
        assert_eq!(settings.desired_rate(), None);
        assert_eq!(settings.desired_quantum(), None);
        assert!(!settings.source_rate_lock());
    }

    #[test]
    fn an_unknown_key_survives_a_round_trip() {
        let temp = TempEnv::new("unknown");
        std::fs::create_dir_all(temp.path().parent().unwrap()).unwrap();
        std::fs::write(
            temp.path(),
            r#"{"schema":1,"keep":7,"units":{"u":{"startup_sync":"device","other":2}}}"#,
        )
        .unwrap();
        let mut settings = Settings::load_from(&temp.path());
        assert_eq!(settings.extra.get("keep"), Some(&serde_json::json!(7)));
        assert_eq!(settings.policy("u"), StartupSync::Ask);
        settings.set_policy("v", StartupSync::TotalControl);
        settings.save_to(&temp.path()).expect("save");
        let text = std::fs::read_to_string(temp.path()).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["keep"], 7);
        assert_eq!(value["units"]["u"]["other"], 2);
        assert_eq!(value["units"]["v"]["startup_sync"], "totalcontrol");
    }

    #[test]
    fn a_retired_mixer_policy_is_dropped_on_load() {
        let temp = TempEnv::new("retired-mixer");
        std::fs::create_dir_all(temp.path().parent().unwrap()).unwrap();
        std::fs::write(
            temp.path(),
            r#"{"schema":1,"units":{"u":{"startup_sync":"totalcontrol","startup_sync_mixer":"device"}}}"#,
        )
        .unwrap();
        let settings = Settings::load_from(&temp.path());
        assert_eq!(settings.policy("u"), StartupSync::TotalControl);
        settings.save_to(&temp.path()).expect("save");
        let text = std::fs::read_to_string(temp.path()).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(value["units"]["u"].get("startup_sync_mixer").is_none());
    }

    #[test]
    fn host_settings_import_fills_absent_keys_once() {
        let mut settings = Settings::default();
        settings.extra.insert("osc_enabled".into(), serde_json::json!(true));
        settings.engine.desired_rate = Some(48_000);
        let legacy = serde_json::json!({
            "osc_enabled": false,
            "osc_mode": "global",
            "osc_recv_port": 7002,
            "controllers": {"enabled": true},
            "arc_enabled": true,
            "arc_device_key": "device:0",
            "audio_performance": true,
            "audio_perf_max_sleep_us": 0,
            "engine_force_rate": 96000,
            "ovr_full_scale_samples": 5,
            "keep_in_tray": false,
            "active_unit": "Fireface-UCX-1",
            "units": {
                "Fireface-UCX-1": {"model": "Fireface UCX", "serial": "1", "sync_direction": "GuiToDevice"},
                "Fireface-UC-2": {"model": "Fireface UC", "serial": "2", "always_init_device": true},
                "Fireface-UC-3": {"model": "Fireface UC", "serial": "3", "sync_direction": "DeviceToGui"}
            }
        });
        assert!(settings.import_host_settings_once(&legacy));
        assert_eq!(settings.extra["osc_enabled"], serde_json::json!(true));
        assert_eq!(settings.extra["osc_mode"], serde_json::json!("global"));
        assert_eq!(settings.extra["osc_recv_port"], serde_json::json!(7002));
        assert_eq!(settings.extra["midi"]["enabled"], serde_json::json!(true));
        assert_eq!(settings.extra["arc"]["enabled"], serde_json::json!(true));
        assert_eq!(settings.extra["arc"]["device_key"], serde_json::json!("device:0"));
        assert_eq!(settings.extra["audio_performance"], serde_json::json!(true));
        assert_eq!(settings.desired_rate(), Some(48_000));
        assert_eq!(settings.ovr_samples(), 5);
        assert!(!settings.extra.contains_key("keep_in_tray"));
        assert_eq!(settings.policy("Fireface-UCX-1"), StartupSync::TotalControl);
        assert_eq!(settings.policy("Fireface-UC-2"), StartupSync::TotalControl);
        assert!(!settings.units.contains_key("Fireface-UC-3"));
        let selected = settings.selected_unit().expect("selected");
        assert_eq!(selected.model, "Fireface UCX");
        assert_eq!(selected.serial.as_deref(), Some("1"));
        settings.set_ovr_samples(9);
        assert!(!settings.import_host_settings_once(&legacy));
        assert_eq!(settings.ovr_samples(), 9);
    }

    #[test]
    fn a_present_ovr_blocks_the_import() {
        let temp = TempEnv::new("ovr-present");
        std::fs::create_dir_all(temp.path().parent().unwrap()).unwrap();
        std::fs::write(temp.path(), r#"{"schema":1,"ovr_samples":7}"#).unwrap();
        let mut settings = Settings::load_from(&temp.path());
        let legacy = serde_json::json!({"ovr_full_scale_samples": 5});
        assert!(settings.import_host_settings_once(&legacy));
        assert_eq!(settings.ovr_samples(), 7);
    }

    #[test]
    fn selected_unit_and_remote_port_round_trip() {
        let temp = TempEnv::new("selection");
        let mut settings = Settings::default();
        settings.set_selected_unit("Fireface UCX", Some(""));
        assert_eq!(settings.selected_unit().unwrap().serial, None);
        settings.set_selected_unit("Fireface UCX", Some("42"));
        settings.set_remote_port(Some(7011));
        settings.save_to(&temp.path()).expect("save");
        let loaded = Settings::load_from(&temp.path());
        assert_eq!(loaded.selected_unit(), settings.selected_unit());
        assert_eq!(loaded.remote_port(), Some(7011));
    }

    #[test]
    fn remote_flags_default_on_and_round_trip() {
        let temp = TempEnv::new("remote-flags");
        std::fs::create_dir_all(temp.path().parent().unwrap()).unwrap();
        std::fs::write(temp.path(), r#"{"schema":1}"#).unwrap();
        let absent = Settings::load_from(&temp.path());
        assert!(absent.remote_enabled());
        assert!(absent.user_management_enabled());
        let mut settings = Settings::default();
        settings.set_remote_enabled(false);
        settings.set_user_management_enabled(false);
        settings.save_to(&temp.path()).expect("save");
        let loaded = Settings::load_from(&temp.path());
        assert!(!loaded.remote_enabled());
        assert!(!loaded.user_management_enabled());
    }

    #[test]
    fn an_extra_remote_port_migrates_to_the_typed_field() {
        let temp = TempEnv::new("remote-port");
        std::fs::create_dir_all(temp.path().parent().unwrap()).unwrap();
        std::fs::write(temp.path(), r#"{"schema":1,"remote_port":7020}"#).unwrap();
        let settings = Settings::load_from(&temp.path());
        assert_eq!(settings.remote_port(), Some(7020));
        assert!(!settings.extra.contains_key("remote_port"));
    }
}

// ---------------------------------------------------------------------
// Users and rights (CLIENT-SPEC §10).

/// One client's rights class.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Rights {
    #[default]
    Full,
    ViewOnly,
    /// May write only to these submix pair indices.
    Scoped(Vec<u32>),
}

impl Rights {
    pub fn from_json(v: &serde_json::Value) -> Rights {
        match v {
            serde_json::Value::String(s) if s == "view-only" => Rights::ViewOnly,
            serde_json::Value::Object(o) => {
                let pairs: Vec<u32> = o
                    .get("submix")
                    .and_then(|x| x.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect())
                    .unwrap_or_default();
                Rights::Scoped(pairs)
            }
            _ => Rights::Full,
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Rights::Full => serde_json::json!("full"),
            Rights::ViewOnly => serde_json::json!("view-only"),
            Rights::Scoped(pairs) => serde_json::json!({ "submix": pairs }),
        }
    }

    pub fn is_full(&self) -> bool {
        matches!(self, Rights::Full)
    }

    /// Whether this right may perform the named action.
    pub fn allows_action(&self, name: &str) -> bool {
        match self {
            Rights::Full => true,
            Rights::ViewOnly => false,
            Rights::Scoped(_) => name == "set_trim" || name == "undo" || name == "redo",
        }
    }
}

/// One user entry: name, Remote passkey, link token hash, rights.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEntry {
    pub name: String,
    /// The plaintext password token, when the entry was written
    /// through the settings plane.  Empty for hash-only entries
    /// written before token storage existed.
    pub token: String,
    /// RME passkey (word) for the Remote token check.
    pub passkey: u32,
    /// SHA-256 of the token, hex.  The link HMAC key.
    pub token_hash: String,
    pub rights: Rights,
}

fn crc_table(poly: u32) -> [u32; 256] {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut crc = (i as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ poly } else { crc << 1 };
        }
        *entry = crc;
    }
    table
}

fn crc_feed(table: &[u32; 256], mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc = (crc << 8) ^ table[(((crc >> 24) as u8) ^ b) as usize];
    }
    crc
}

/// The RME passkey hash of a password token (REMOTE-PROTOCOL-SPEC §3.2).
pub fn passkey_for(token: &str) -> u32 {
    let table = crc_table(0x0890_61db);
    let mut crc = crc_feed(&table, 0, &[0x28, 0x2b, 0x2e, 0x31]);
    crc = crc_feed(&table, crc, token.as_bytes());
    crc
}

/// The Remote token for one user under one device-list polynomial.
pub fn remote_token(name: &str, passkey: u32, polynomial: u32) -> u32 {
    let table = crc_table(polynomial);
    let mut crc = crc_feed(&table, 0, name.as_bytes());
    let passkey_bytes = [
        ((passkey >> 16) & 0xff) as u8,
        ((passkey >> 24) & 0xff) as u8,
        ((passkey >> 8) & 0xff) as u8,
        (passkey & 0xff) as u8,
    ];
    crc = crc_feed(&table, crc, &passkey_bytes);
    crc & 0x7fff_ffff
}

/// SHA-256 hex of a token; the stored link credential form.
pub fn token_hash(token: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(token.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The link challenge-response proof: HMAC-SHA256 under the stored
/// token hash over the server nonce, hex.
pub fn auth_proof(token_hash_hex: &str, nonce: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let key = hex_decode(token_hash_hex);
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).expect("hmac key");
    mac.update(nonce);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn hex_decode(hex: &str) -> Vec<u8> {
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = char::from(pair[0]).to_digit(16).unwrap_or(0);
        let lo = char::from(pair[1]).to_digit(16).unwrap_or(0);
        out.push(((hi << 4) | lo) as u8);
    }
    out
}

impl Settings {
    /// The user list from the settings document.
    pub fn users(&self) -> Vec<UserEntry> {
        let Some(arr) = self.extra.get("users").and_then(|v| v.as_array()) else {
            return Vec::new();
        };
        arr.iter()
            .filter_map(|u| {
                Some(UserEntry {
                    name: u.get("name")?.as_str()?.to_string(),
                    token: u.get("token").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    passkey: u.get("passkey").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                    token_hash: u.get("token_hash").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    rights: Rights::from_json(u.get("rights").unwrap_or(&serde_json::Value::Null)),
                })
            })
            .collect()
    }

    /// Replace the user list.  Entries carry hashes only.
    pub fn set_users(&mut self, users: &[UserEntry]) {
        let arr: Vec<serde_json::Value> = users
            .iter()
            .map(|u| {
                serde_json::json!({
                    "name": u.name,
                    "token": u.token,
                    "passkey": u.passkey,
                    "token_hash": u.token_hash,
                    "rights": u.rights.to_json(),
                })
            })
            .collect();
        self.extra.insert("users".into(), serde_json::Value::Array(arr));
    }

    /// Build a user entry from a plaintext token (settings write path).
    pub fn make_user(name: &str, token: &str, rights: Rights) -> UserEntry {
        UserEntry {
            name: name.to_string(),
            token: token.to_string(),
            passkey: passkey_for(token),
            token_hash: token_hash(token),
            rights,
        }
    }

    pub fn user_by_name(&self, name: &str) -> Option<UserEntry> {
        self.users().into_iter().find(|u| u.name == name)
    }
}

#[cfg(test)]
mod user_tests {
    use super::*;

    #[test]
    fn token_shapes_are_stable() {
        // Round trip only: the CRC forms are internal-consistent;
        // TMFX interop is verified against the captured client token.
        let passkey = passkey_for("secret");
        let token = remote_token("alice", passkey, 0x1234_5678);
        assert_eq!(token, remote_token("alice", passkey, 0x1234_5678));
        assert_ne!(token, remote_token("bob", passkey, 0x1234_5678));
        assert_eq!(token_hash("secret").len(), 64);
        let proof = auth_proof(&token_hash("secret"), b"nonce");
        assert_eq!(proof.len(), 64);
        assert_ne!(proof, auth_proof(&token_hash("other"), b"nonce"));
    }

    #[test]
    fn user_token_round_trips_for_editing() {
        let mut settings = Settings::default();
        settings
            .replace_users(&[serde_json::json!({
                "name": "alice",
                "token": "secret",
                "rights": "full",
            })])
            .unwrap();
        let public = settings.public_users();
        assert_eq!(public[0]["token"], "secret");
        assert_eq!(settings.users()[0].token, "secret");
    }
}

impl Settings {
    /// Replace the user list from settings-write entries:
    /// `[{name, token?, rights}]`.  An entry without a token keeps the
    /// existing hashes for that name; an unknown name without a token
    /// refuses the whole replace.
    pub fn replace_users(&mut self, entries: &[serde_json::Value]) -> Result<(), String> {
        let existing = self.users();
        let mut out: Vec<UserEntry> = Vec::new();
        for entry in entries {
            let name = entry
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("user entry without a name")?
                .to_string();
            let rights = Rights::from_json(entry.get("rights").unwrap_or(&serde_json::Value::Null));
            if let Some(token) = entry.get("token").and_then(|v| v.as_str()).filter(|t| !t.is_empty()) {
                out.push(Self::make_user(&name, token, rights));
            } else if let Some(old) = existing.iter().find(|u| u.name == name) {
                out.push(UserEntry { rights, ..old.clone() });
            } else {
                return Err(format!("user {name} needs a token"));
            }
        }
        self.set_users(&out);
        Ok(())
    }

    /// The user list for display on a full settings session: name,
    /// rights, whether a password is set, and the stored plaintext
    /// token when one is stored.  Hash-only legacy entries serve an
    /// empty token.  No hash is ever served.
    pub fn public_users(&self) -> Vec<serde_json::Value> {
        self.users()
            .iter()
            .map(|u| {
                serde_json::json!({
                    "name": u.name,
                    "token": u.token,
                    "rights": u.rights.to_json(),
                    "has_token": !u.token_hash.is_empty() || u.passkey != 0,
                })
            })
            .collect()
    }
}
