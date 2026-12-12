//! TCS settings: the per-unit startup policy and its persistence.
//!
//! TCS settings are the operational store that changes how TCS behaves.
//! They are not TCS-state (the unit's mixer) and not GUI config.  The file
//! lives at `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json`; writes are
//! atomic through a sibling temporary file.
//!
//! Only the per-unit startup policy is implemented here.  The remaining TCS
//! settings move from `host-settings.json` in the store-split work.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The current TCS settings schema.
pub const SCHEMA: u32 = 1;

/// How TCS answers the startup comparison for one unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupSync {
    /// Compare and ask when the decoded state differs.
    #[default]
    Ask,
    /// Adopt the unit's state without asking.
    Device,
    /// Write TCS-state without asking.
    #[serde(rename = "totalcontrol")]
    TotalControl,
}

impl StartupSync {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Device => "device",
            Self::TotalControl => "totalcontrol",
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

/// The TCS settings document.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "schema")]
    pub schema: u32,
    #[serde(default)]
    pub units: BTreeMap<String, UnitSettings>,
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
}

fn default_ovr_samples() -> u32 {
    3
}

fn schema() -> u32 {
    SCHEMA
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            units: BTreeMap::new(),
            engine: EngineSettings::default(),
            ovr_samples: default_ovr_samples(),
            extra: Map::new(),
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
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn policy(&self, unit_key: &str) -> StartupSync {
        self.units
            .get(unit_key)
            .map(|unit| unit.startup_sync)
            .unwrap_or_default()
    }

    pub fn set_policy(&mut self, unit_key: &str, policy: StartupSync) {
        self.units
            .entry(unit_key.to_string())
            .or_default()
            .startup_sync = policy;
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

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&path())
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
        assert_eq!(settings.policy("u"), StartupSync::Device);
        settings.set_policy("v", StartupSync::TotalControl);
        settings.save_to(&temp.path()).expect("save");
        let text = std::fs::read_to_string(temp.path()).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["keep"], 7);
        assert_eq!(value["units"]["u"]["other"], 2);
        assert_eq!(value["units"]["v"]["startup_sync"], "totalcontrol");
    }
}
