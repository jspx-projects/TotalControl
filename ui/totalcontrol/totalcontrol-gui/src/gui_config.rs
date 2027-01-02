//! Per-unit GUI config (`.tcgui`): presentation state only.
//!
//! One file per unit key, owned by the GUI. It carries the view state,
//! window geometry, the VU release override, the last file-dialog folder
//! and the snapshot recall preferences. It carries no mixer state.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use totalcontrol_core::ChannelId;

use crate::app::{RoutingMode, RowMode, View};
use crate::widgets::strip::FlyoutKind;

pub const EXTENSION: &str = "tcgui";

/// The current `.tcgui` format version. Files written before
/// versioning carry no `format_version` field; they read as
/// version 1.
pub const FORMAT_VERSION: u32 = 2;

/// The version a missing `format_version` field reads as. This
/// stays 1 forever: a file without the field predates every
/// versioned format change.
fn default_format_version() -> u32 {
    1
}

fn default_scale() -> f32 {
    1.0
}

fn default_dialog_text_size() -> f32 {
    14.0
}

/// The presentation half of GUI config: everything a window shows and
/// remembers, nothing the mixer owns.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiView {
    pub view: View,
    pub row_mode: RowMode,
    pub sidebar_open: bool,
    pub panels_open: [bool; 4],
    pub fx_panel: bool,
    pub ui_scale: f32,
    pub sel_out: usize,
    pub sel_out_side: usize,
    /// TotalMix routing view (Submix/Free) and the Free-mode targets.
    pub routing_mode: RoutingMode,
    pub free_target: HashMap<usize, usize>,
    /// True when `free_target` values are destination elements
    /// (internal output channel, side included). Files without the
    /// marker store pair indices and migrate on load.
    pub free_targets_are_elements: bool,
    pub quick_channel: ChannelId,
    pub show_original_names: bool,
    /// The numeric strength readout follows RMS instead of peak.
    pub meter_readout_rms: bool,
    /// Meters read the post-effects tap instead of the standard tap.
    pub meter_post_fx: bool,
    pub matrix_mono: bool,
    pub active_layout: Option<usize>,
    pub collapsed: HashSet<ChannelId>,
    /// Assigned strip colours (Channel Layout dialog, index into
    /// `theme::ASSIGNED_COLOUR_NAMES`), as channel/value pairs.
    pub channel_colours: Vec<(ChannelId, u8)>,
    /// Per-channel controller visibility masks (Channel Layout dialog),
    /// as channel/value pairs: bit n set means the channel is visible
    /// to controller slot n. The slot bits interleave the domains:
    /// even bits 0, 2, 4, 6 are MIDI Controller 1..4 and odd bits
    /// 1, 3, 5, 7 are OSC Controller 1..4; bits 8..9 carry no column
    /// and stay set. Absent means the default all-visible mask.
    /// Format version 1 stored the blocked numbering (MIDI in bits
    /// 0..3, OSC in bits 4..7); the version-2 migration step in
    /// [`migrate`] permutes each stored mask to this numbering.
    /// When linked, the TCS-state document is authoritative and
    /// this copy is the standalone document and the first-link
    /// seed source (CONTROLLER-SPEC §9.1).
    pub channel_visibility: Vec<(ChannelId, u16)>,
    /// Open channel panels and flyouts.
    pub flyouts: Vec<(ChannelId, FlyoutKind)>,
    /// Focused strip and the anchor of the current multi-selection.
    pub focus_channel: Option<ChannelId>,
    pub select_anchor: Option<ChannelId>,
    /// Window position and fullscreen state, separately from its size.
    pub window_position: Option<(i32, i32)>,
    pub fullscreen: bool,
    /// Page scroll offset, in logical pixels.
    pub scroll: (f32, f32),
    /// Each mixer row's horizontal scroll offset, in logical pixels,
    /// indexed by `MixerRow::index`.
    pub row_scroll: [f32; 3],
}

impl Default for GuiView {
    fn default() -> Self {
        Self {
            view: View::Quick,
            row_mode: RowMode::Three,
            sidebar_open: true,
            panels_open: [true; 4],
            fx_panel: true,
            ui_scale: default_scale(),
            sel_out: 0,
            sel_out_side: 0,
            routing_mode: RoutingMode::Submix,
            free_target: HashMap::new(),
            free_targets_are_elements: false,
            quick_channel: ChannelId::Input(0),
            show_original_names: false,
            meter_readout_rms: false,
            meter_post_fx: false,
            matrix_mono: false,
            active_layout: None,
            collapsed: HashSet::new(),
            channel_colours: Vec::new(),
            channel_visibility: Vec::new(),
            flyouts: Vec::new(),
            focus_channel: None,
            select_anchor: None,
            window_position: None,
            fullscreen: false,
            scroll: (0.0, 0.0),
            row_scroll: [0.0; 3],
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    /// `.tcgui` format version. Absent in files written before
    /// versioning, which read as version 1. A stored field whose
    /// meaning changes ships as a migration step in [`migrate`],
    /// never as a reinterpretation of this file's stored values.
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    pub view: GuiView,
    pub window_size: Option<(f32, f32)>,
    pub vu_release_db_s: Option<u32>,
    /// Peak-hold time override in seconds. `None` keeps the 2.0 s
    /// TotalMix default.
    pub peak_hold_s: Option<f32>,
    /// Sine RMS correction (+3 dB) on meter bars and the RMS numeric
    /// readout. Defaults on, as in TotalMix FX.
    #[serde(default = "default_true")]
    pub rms_plus_3db: bool,
    pub workspace_last_dir: Option<PathBuf>,
    pub load_rec_play_with_snapshot: bool,
    pub load_groups_with_snapshot: bool,
    /// Load Room EQs with Snapshot. Defaults on, as in TotalMix FX.
    #[serde(default = "default_true")]
    pub load_room_eq_with_snapshot: bool,
    /// Do not load on snapshot recall: 0 = load everything,
    /// 1 = keep Main level, 2 = keep Main+Phones levels,
    /// 3 = keep all Control Room settings.
    pub snapshot_do_not_load: u8,
    /// Mixer-window dialog text size in points (GUI-SPEC §16.11.1):
    /// the top bar and the mixer-hosted menus and modals. Defaults
    /// to 14.
    #[serde(default = "default_dialog_text_size")]
    pub dialog_text_size: f32,
    /// The settings window's own text size. `None` (files written
    /// before per-window sizes) seeds from `dialog_text_size`.
    #[serde(default)]
    pub settings_text_size: Option<f32>,
    /// The MIDI debug log window's own text size. `None` seeds from
    /// `dialog_text_size`.
    #[serde(default)]
    pub midi_log_text_size: Option<f32>,
    /// The OSC debug log window's own text size. `None` seeds from
    /// `dialog_text_size`.
    #[serde(default)]
    pub osc_log_text_size: Option<f32>,
    /// This host's host-domain controller pages (CONTROLLER-SPEC
    /// §2.1, §10): the pages attached to this host's own ports, run
    /// by the GUI on this host. `None` in files written before the
    /// store split; the first TCS adoption then preserves any
    /// host pages the TCS document still carries.
    #[serde(default)]
    pub controller_settings: Option<crate::host_settings::ControllerSettings>,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            view: GuiView::default(),
            window_size: None,
            vu_release_db_s: None,
            peak_hold_s: None,
            rms_plus_3db: true,
            workspace_last_dir: None,
            load_rec_play_with_snapshot: false,
            load_groups_with_snapshot: false,
            load_room_eq_with_snapshot: true,
            snapshot_do_not_load: 0,
            dialog_text_size: default_dialog_text_size(),
            settings_text_size: None,
            midi_log_text_size: None,
            osc_log_text_size: None,
            controller_settings: None,
        }
    }
}

/// Run the format migration steps in version order and mark
/// the config at [`FORMAT_VERSION`]. Each step rewrites the
/// stored values of one older version into the current meaning;
/// a step is added here when a stored field's meaning changes.
fn migrate(config: &mut GuiConfig) {
    while config.format_version < FORMAT_VERSION {
        match config.format_version {
            // Version 1 stored controller visibility masks in blocked
            // numbering (MIDI Controller 1..4 in bits 0..3, OSC
            // Controller 1..4 in bits 4..7). Version 2 stores the
            // interleaved numbering the reference leaf 0x31 uses
            // (MIDI k in bit 2(k-1), OSC k in bit 2(k-1)+1). The step
            // permutes each stored mask so every column keeps the
            // user's choice; bits 8 and above carry no column and
            // pass through unchanged.
            1 => {
                for (_, mask) in &mut config.view.channel_visibility {
                    let old = *mask;
                    let mut next = old & !0x00ffu16;
                    for k in 0..4u16 {
                        if old & (1u16 << k) != 0 {
                            next |= 1u16 << (2 * k);
                        }
                        if old & (1u16 << (4 + k)) != 0 {
                            next |= 1u16 << (2 * k + 1);
                        }
                    }
                    *mask = next;
                }
            }
            _ => {}
        }
        config.format_version += 1;
    }
}

pub fn load(path: &Path) -> Result<GuiConfig, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut config: GuiConfig = serde_json::from_str(&text)
        .map_err(|e| format!("Could not parse {}: {e}", path.display()))?;
    if config.format_version > FORMAT_VERSION {
        return Err(format!(
            "Could not parse {}: format version {} is newer than the supported version {}",
            path.display(),
            config.format_version,
            FORMAT_VERSION
        ));
    }
    migrate(&mut config);
    Ok(config)
}

pub fn save(path: &Path, config: &GuiConfig) -> Result<(), String> {
    let json = serde_json::to_string_pretty(config)
        .map_err(|e| format!("Could not serialise GUI config: {e}"))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    let tmp = path.with_extension("tcgui.tmp");
    std::fs::write(&tmp, json)
        .map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not replace {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_config_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "totalcontrol-gui-config-roundtrip-{}",
            std::process::id()
        ));
        let path = dir.join("current-test.tcgui");
        let mut config = GuiConfig::default();
        config.view.view = View::Matrix;
        config.window_size = Some((1280.0, 800.0));
        config.vu_release_db_s = Some(20);
        config.workspace_last_dir = Some(PathBuf::from("/tmp"));
        config.load_rec_play_with_snapshot = true;
        config.dialog_text_size = 18.0;
        save(&path, &config).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.view.view, View::Matrix);
        assert_eq!(loaded.window_size, Some((1280.0, 800.0)));
        assert_eq!(loaded.vu_release_db_s, Some(20));
        assert_eq!(loaded.dialog_text_size, 18.0);
        assert!(loaded.load_rec_play_with_snapshot);
        assert!(!loaded.load_groups_with_snapshot);
        assert_eq!(loaded.format_version, FORMAT_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unversioned_file_reads_as_version_1_and_migrates() {
        let dir = std::env::temp_dir().join(format!(
            "totalcontrol-gui-config-unversioned-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("unversioned-test.tcgui");
        std::fs::write(&path, "{}").unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.format_version, FORMAT_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_1_migration_permutes_visibility_masks_to_interleaved_bits() {
        // Version 1 blocked numbering: MIDI 1..4 in bits 0..3, OSC
        // 1..4 in bits 4..7. Version 2 interleaves: MIDI k in bit
        // 2(k-1), OSC k in bit 2(k-1)+1. Each column's choice is
        // preserved; bits 8..9 carry no column and pass through.
        let mut config = GuiConfig::default();
        config.format_version = 1;
        config.view.channel_visibility = vec![
            // MIDI 1 and OSC 1 set, every other column clear.
            (ChannelId::Input(0), 0b0001_0001u16 | 0x0300),
            (ChannelId::Input(2), 0x03ff),
        ];
        migrate(&mut config);
        assert_eq!(config.format_version, FORMAT_VERSION);
        let masks: std::collections::HashMap<_, _> =
            config.view.channel_visibility.iter().copied().collect();
        // MIDI1 -> bit0, OSC1 -> bit1, MIDI3 (bit2) clear stays at
        // bit4, OSC4 (bit7) clear stays at bit7.
        assert_eq!(masks[&ChannelId::Input(0)], 0b0000_0011u16 | 0x0300);
        assert_eq!(masks[&ChannelId::Input(2)], 0x03ff);
    }

    #[test]
    fn newer_format_version_is_refused() {
        let dir = std::env::temp_dir().join(format!(
            "totalcontrol-gui-config-future-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("future-test.tcgui");
        std::fs::write(&path, "{\"format_version\": 99}").unwrap();
        let err = load(&path).unwrap_err();
        assert!(err.contains("newer than the supported version"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
