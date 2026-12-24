//! Controller configuration types and the session unit cache.
//!
//! The GUI is a TCS client: operational settings (OSC, MIDI controllers,
//! ARC, engine, OVR, startup policy, audio performance) live in TCS
//! settings and arrive over the link.  Nothing in this module is
//! persisted.  `HostSettings` here is only the in-memory cache of which
//! unit is active this session and where its current workspace file is;
//! the type name is kept because the controller types below share the
//! module.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::prefs::SyncDirection;

/// Full-scale samples that trigger OVR, as exposed by TotalMix FX.
pub const OVR_SAMPLES_MIN: u8 = 1;
pub const OVR_SAMPLES_MAX: u8 = 9;
/// The OVR trigger count before TCS reports its stored value.
pub const OVR_SAMPLES_DEFAULT: u8 = 3;

/// One unit's session record.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UnitSettings {
    /// Canonical model name of the unit.
    pub model: String,
    /// Serial number when the backend exposes one.
    pub serial: Option<String>,
    /// The unit's current workspace, relative to the data directory when
    /// the default location is used.
    pub current_workspace: Option<PathBuf>,
    pub sync_direction: Option<SyncDirection>,
    pub always_init_device: bool,
}

/// One controller option value: a checkbox boolean or a choice string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ControllerValue {
    Bool(bool),
    Choice(String),
}

/// One device's controller choice: input and output enable plus the
/// protocol id. The key is `device:<i>` for the open unit's ports and
/// `<card_id>:<i>` for a separate USB card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceChoice {
    pub input: bool,
    pub output: bool,
    pub protocol: String,
}

/// The generic MIDI controller settings (Settings > MIDI and OSC, MIDI
/// part). Option values are keyed by protocol id and option key;
/// assignments by protocol id and control id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerSettings {
    /// Master enable of the MIDI part.
    pub enabled: bool,
    pub show_log: bool,
    pub devices: BTreeMap<String, DeviceChoice>,
    pub values: BTreeMap<String, BTreeMap<String, ControllerValue>>,
    pub assignments: BTreeMap<String, BTreeMap<String, String>>,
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

/// The session unit cache: the active unit key and per-unit records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostSettings {
    /// Key in `units` for the active unit.
    pub active_unit: Option<String>,
    pub units: BTreeMap<String, UnitSettings>,
}

impl HostSettings {
    /// The unit key named by `active_unit`, when it exists.
    pub fn active(&self) -> Option<(&str, &UnitSettings)> {
        let key = self.active_unit.as_deref()?;
        self.units
            .get_key_value(key)
            .map(|(key, unit)| (key.as_str(), unit))
    }

    /// Remember a connected unit and make it active.
    pub fn set_active(&mut self, key: &str, model: &str, serial: Option<&str>) {
        self.active_unit = Some(key.to_string());
        self.upsert_unit(key, model, serial);
    }

    /// Update one unit's identity without changing the active preference.
    /// A fallback unit must not replace the unit the user last selected.
    pub fn upsert_unit(&mut self, key: &str, model: &str, serial: Option<&str>) {
        let unit = self.units.entry(key.to_string()).or_default();
        unit.model = model.to_string();
        unit.serial = serial.map(str::to_string);
    }

    pub fn current_workspace(&self, key: &str) -> Option<PathBuf> {
        self.units
            .get(key)
            .and_then(|unit| unit.current_workspace.clone())
    }

    pub fn set_current_workspace(&mut self, key: &str, path: PathBuf) {
        self.units
            .entry(key.to_string())
            .or_default()
            .current_workspace = Some(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controller_settings_round_trip() {
        let mut settings = ControllerSettings::default();
        settings.enabled = true;
        settings.devices.insert(
            "device:0".into(),
            DeviceChoice { input: true, output: true, protocol: "mackie_control".into() },
        );
        settings.values.entry("mackie_control".into()).or_default().insert(
            "full_lcd".into(),
            ControllerValue::Bool(false),
        );
        settings.assignments.entry("rme_arc_usb".into()).or_default().insert(
            "key1".into(),
            "dim".into(),
        );
        let json = serde_json::to_string(&settings).unwrap();
        let loaded: ControllerSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, settings);
        // An older page without the controllers block keeps the defaults.
        let legacy: ControllerSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy, ControllerSettings::default());
    }

    #[test]
    fn the_active_unit_and_its_workspace_are_remembered() {
        let mut settings = HostSettings::default();
        settings.set_active("Fireface-UCX-1", "Fireface UCX", Some("1"));
        settings.set_current_workspace("Fireface-UCX-1", PathBuf::from("current.tcws"));
        assert_eq!(settings.active().unwrap().0, "Fireface-UCX-1");
        assert_eq!(
            settings.current_workspace("Fireface-UCX-1"),
            Some(PathBuf::from("current.tcws"))
        );
    }

    #[test]
    fn upsert_unit_does_not_change_the_active_preference() {
        let mut settings = HostSettings::default();
        settings.set_active("Fireface-UCX-1", "Fireface UCX", Some("1"));
        settings.upsert_unit("Fireface-UC-2", "Fireface UC", Some("2"));
        assert_eq!(settings.active_unit.as_deref(), Some("Fireface-UCX-1"));
        assert!(settings.units.contains_key("Fireface-UC-2"));
    }
}
