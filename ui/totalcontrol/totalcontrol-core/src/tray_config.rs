//! The tray configuration.
//!
//! `$XDG_CONFIG_HOME/totalcontrol/tray.json` keeps the unit the tray served
//! last and the Remote listener port.  The tray writes the unit when a switch
//! succeeds; the settings application writes the port while no server is
//! connected.  Both surfaces read the same file.  A pre-rename
//! `totaldaemon.json` is read once and replaced on the next save.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The address TotalMix Remote reaches by default.
pub const DEFAULT_HOST: &str = "127.0.0.2";
/// The Remote listener port the server binds by default.
pub const DEFAULT_PORT: u16 = 7010;

/// The tray's per-user document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub serial: Option<String>,
    /// The Remote listener port the user chose; empty while the default
    /// applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Whether the tray opens the mixer GUI at startup.  Checked by
    /// default; the popup checkbox is the preference, remembered here.
    #[serde(default = "default_show_gui")]
    pub show_gui: bool,
}

fn default_show_gui() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Config {
            model: None,
            serial: None,
            port: None,
            show_gui: default_show_gui(),
        }
    }
}

fn directory() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("totalcontrol"))
}

/// `$XDG_CONFIG_HOME/totalcontrol/tray.json`.
pub fn path() -> Option<PathBuf> {
    directory().map(|dir| dir.join("tray.json"))
}

/// The pre-rename document, read for an upgrade and removed on next save.
fn legacy_path() -> Option<PathBuf> {
    directory().map(|dir| dir.join("totaldaemon.json"))
}

pub fn load() -> Config {
    for path in [path(), legacy_path()].into_iter().flatten() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(config) = serde_json::from_str(&text) {
                return config;
            }
        }
    }
    Config::default()
}

pub fn load_from(path: &Path) -> Config {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(config: &Config) -> Result<(), String> {
    let path = path().ok_or_else(|| "no configuration directory".to_string())?;
    save_to(config, &path)
}

pub fn save_to(config: &Config, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(config).map_err(|error| error.to_string())?;
    std::fs::write(target, text).map_err(|error| error.to_string())?;
    // The canonical document now holds everything the legacy one did.
    if path().as_deref() == Some(target) {
        if let Some(legacy) = legacy_path().filter(|legacy| legacy != target) {
            let _ = std::fs::remove_file(legacy);
        }
    }
    Ok(())
}

/// Remember the unit and keep the saved port.
pub fn save_selection(model: &str, serial: &str) -> Result<(), String> {
    let mut config = load();
    config.model = Some(model.into());
    config.serial = Some(serial.into());
    save(&config)
}

/// Remember the show-GUI preference.
pub fn save_show_gui(show: bool) -> Result<(), String> {
    let mut config = load();
    config.show_gui = show;
    save(&config)
}

/// Remember the port for the next daemon start.
pub fn save_port(port: u16) -> Result<(), String> {
    let mut config = load();
    config.port = Some(port);
    save(&config)
}

/// The listen host: the environment override, then the default.
pub fn host() -> String {
    std::env::var("TOTALCONTROL_HOST_IP")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_HOST.into())
}

/// The Remote port: the environment override, then the saved choice, then
/// the default.
pub fn port() -> u16 {
    std::env::var("TOTALCONTROL_PORT")
        .ok()
        .and_then(|value| parse_port(&value))
        .or(load().port)
        .unwrap_or(DEFAULT_PORT)
}

/// The address TotalMix Remote connects to.
pub fn endpoint() -> String {
    format!("{}:{}", host(), port())
}

/// A port a listener can bind: 1 through 65535.
pub fn parse_port(text: &str) -> Option<u16> {
    let port: u16 = text.trim().parse().ok()?;
    (port != 0).then_some(port)
}

#[cfg(test)]
mod tests {
    use super::{parse_port, Config};

    #[test]
    fn show_gui_defaults_on_and_round_trips() {
        let config = Config::default();
        assert!(config.show_gui);
        let text = serde_json::to_string(&config).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert!(back.show_gui);
        // Documents written before the field existed load checked.
        let legacy: Config = serde_json::from_str("{}").unwrap();
        assert!(legacy.show_gui);
    }

    #[test]
    fn a_port_is_one_through_six_five_five_three_five() {
        assert_eq!(parse_port("7010"), Some(7010));
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("65536"), None);
        assert_eq!(parse_port(""), None);
        assert_eq!(parse_port("70a0"), None);
    }

    #[test]
    fn the_document_carries_an_optional_port() {
        let config: Config =
            serde_json::from_str(r#"{"model":"Fireface UCX","serial":"x","port":7011}"#)
                .expect("parse");
        assert_eq!(config.model.as_deref(), Some("Fireface UCX"));
        assert_eq!(config.serial.as_deref(), Some("x"));
        assert_eq!(config.port, Some(7011));
        let empty: Config = serde_json::from_str("{}").expect("parse empty");
        assert_eq!(empty.port, None);
    }

    #[test]
    fn the_document_is_tray_json() {
        if let Some(path) = super::path() {
            assert!(path.ends_with("totalcontrol/tray.json"), "{path:?}");
        }
    }
}
