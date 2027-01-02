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
    /// Whether closing the GUI window keeps the tray process running.
    /// `None` while the default (keep) applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_in_tray: Option<bool>,
    /// Whether the GUI window shows. `None` while the default (show)
    /// applies. The GUI process runs regardless while TCS runs on
    /// this host; this preference governs visibility only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_gui: Option<bool>,
    /// The retired run-at-start preference, read once and migrated
    /// into `show_gui` on load. Never written back.
    #[serde(default, skip_serializing)]
    pub run_gui: Option<bool>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            model: None,
            serial: None,
            port: None,
            keep_in_tray: None,
            show_gui: None,
            run_gui: None,
        }
    }
}

/// Fold the retired run-at-start preference into the show preference.
fn migrate(mut config: Config) -> Config {
    if config.show_gui.is_none() {
        config.show_gui = config.run_gui;
    }
    config.run_gui = None;
    config
}

/// Whether the GUI window shows: the saved choice, default on.
pub fn show_gui_enabled(config: &Config) -> bool {
    config.show_gui.or(config.run_gui).unwrap_or(true)
}

/// Remember whether the GUI window shows, keeping the rest.
pub fn save_show_gui(show: bool) -> Result<(), String> {
    let mut config = load();
    config.show_gui = Some(show);
    config.run_gui = None;
    save(&config)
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
                return migrate(config);
            }
        }
    }
    Config::default()
}

pub fn load_from(path: &Path) -> Config {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .map(migrate)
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
    fn a_run_gui_choice_migrates_to_the_show_choice() {
        // The retired run-at-start key folds into show_gui on load
        // and is never written back.
        let config: Config =
            serde_json::from_str(r#"{"model":"Fireface UCX","run_gui":false}"#).expect("parse");
        assert!(!super::show_gui_enabled(&config));
        let config = super::migrate(config);
        assert_eq!(config.show_gui, Some(false));
        assert_eq!(config.run_gui, None);
        let text = serde_json::to_string(&config).unwrap();
        assert!(text.contains("\"show_gui\":false"), "{text}");
        assert!(!text.contains("run_gui"), "{text}");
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
    fn the_document_carries_an_optional_keep_in_tray() {
        let config: Config =
            serde_json::from_str(r#"{"model":"Fireface UCX","keep_in_tray":false}"#).expect("parse");
        assert_eq!(config.keep_in_tray, Some(false));
        let empty: Config = serde_json::from_str("{}").expect("parse empty");
        assert_eq!(empty.keep_in_tray, None);
        let text = serde_json::to_string(&empty).unwrap();
        assert!(!text.contains("keep_in_tray"), "{text}");
    }

    #[test]
    fn the_gui_shows_by_default_and_the_choice_round_trips() {
        let empty: Config = serde_json::from_str("{}").expect("parse empty");
        assert!(super::show_gui_enabled(&empty));
        let config: Config =
            serde_json::from_str(r#"{"model":"Fireface UCX","show_gui":false}"#).expect("parse");
        assert!(!super::show_gui_enabled(&config));
        let on = Config {
            show_gui: Some(true),
            ..Config::default()
        };
        let text = serde_json::to_string(&on).unwrap();
        assert!(text.contains("\"show_gui\":true"), "{text}");
        let text = serde_json::to_string(&empty).unwrap();
        assert!(!text.contains("show_gui"), "{text}");
    }

    #[test]
    fn the_document_is_tray_json() {
        if let Some(path) = super::path() {
            assert!(path.ends_with("totalcontrol/tray.json"), "{path:?}");
        }
    }
}
