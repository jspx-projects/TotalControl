//! Controller configuration types: the generic MIDI controller settings
//! both executors read. The serialized form is the TCS settings document
//! shape.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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

/// The number of independent MIDI controller settings pages (§9).
pub const MIDI_CONTROLLER_SLOTS: usize = 4;

/// One MIDI controller settings page (§9): the stored rows of one slot.
/// Port keys are persistence keys (`device:<i>` / `<card_id>:<i>`); an
/// empty key is `None`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlotChoice {
    pub in_use: bool,
    pub input_key: String,
    pub output_key: String,
    pub protocol: String,
}

/// Whether a persistence key names one of the served unit's own ports
/// (`device:<i>`): the device domain of CONTROLLER-SPEC §2.1. Every
/// other key (`<card_id>:<i>`) attaches to a host.
pub fn is_device_key(key: &str) -> bool {
    key.starts_with("device:")
}

impl SlotChoice {
    /// Whether this page belongs to the device domain: its input is
    /// one of the served unit's own ports. A page with no input key
    /// belongs to neither executor yet; the host projection carries
    /// it as a GUI-side preset.
    pub fn device_domain(&self) -> bool {
        is_device_key(&self.input_key)
    }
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
    /// The four MIDI controller settings pages (§9). Empty in a legacy
    /// document: the effective pages derive from `devices` until an
    /// edit materialises them ([`ControllerSettings::ensure_slots`]).
    pub slots: Vec<SlotChoice>,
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

    /// The storage key of one slot's option/assignment map (§9: options
    /// are stored per settings page, not per protocol).
    pub fn slot_scope(slot: usize, protocol: &str) -> String {
        format!("slot{slot}:{protocol}")
    }

    /// One slot's option values: the per-slot map over the legacy
    /// per-protocol map, so an older document's choices seed every page.
    pub fn values_for_slot(
        &self,
        slot: usize,
        protocol: &str,
    ) -> BTreeMap<String, ControllerValue> {
        let mut values = self.values_for(protocol);
        if let Some(scoped) = self.values.get(&Self::slot_scope(slot, protocol)) {
            values.extend(scoped.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        values
    }

    /// One slot's key assignments, scoped like [`Self::values_for_slot`].
    pub fn assignments_for_slot(&self, slot: usize, protocol: &str) -> BTreeMap<String, String> {
        let mut assignments = self.assignments_for(protocol);
        if let Some(scoped) = self.assignments.get(&Self::slot_scope(slot, protocol)) {
            assignments.extend(scoped.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        assignments
    }

    /// The effective settings page of `slot`: the stored page when the
    /// document carries materialised slots, else the legacy page derived
    /// from the nth enabled device choice in key order.
    pub fn slot(&self, slot: usize) -> SlotChoice {
        if !self.slots.is_empty() {
            return self
                .slots
                .get(slot)
                .cloned()
                .unwrap_or_default();
        }
        let mut enabled = self
            .devices
            .iter()
            .filter(|(_, choice)| choice.input);
        match enabled.nth(slot) {
            Some((key, choice)) => SlotChoice {
                in_use: true,
                input_key: key.clone(),
                output_key: if choice.output { key.clone() } else { String::new() },
                protocol: choice.protocol.clone(),
            },
            None => SlotChoice::default(),
        }
    }

    /// All four effective settings pages.
    pub fn effective_slots(&self) -> [SlotChoice; MIDI_CONTROLLER_SLOTS] {
        std::array::from_fn(|slot| self.slot(slot))
    }

    /// Materialise the stored pages from the effective ones, so a slot
    /// edit survives independently of the legacy device map.
    pub fn ensure_slots(&mut self) {
        if self.slots.is_empty() {
            self.slots = self.effective_slots().to_vec();
        }
        self.slots.resize(MIDI_CONTROLLER_SLOTS, SlotChoice::default());
    }

    /// The projection of this document for one executor domain
    /// (CONTROLLER-SPEC §2.1, §10): pages of the other domain blanked,
    /// legacy device choices filtered by key domain, per-slot
    /// option/assignment maps kept for this domain's pages (the
    /// unscoped legacy maps ride in both projections, seeding every
    /// page through [`Self::values_for_slot`]). Pages are materialised
    /// in stored form so slot positions survive the split.
    fn domain_projection(&self, device_domain: bool) -> Self {
        let effective = self.effective_slots();
        let scoped_ok = |key: &str| match scoped_slot(key) {
            None => true,
            Some(slot) => effective
                .get(slot)
                .is_some_and(|page| page.device_domain() == device_domain),
        };
        Self {
            enabled: self.enabled,
            show_log: self.show_log,
            devices: self
                .devices
                .iter()
                .filter(|(key, _)| is_device_key(key) == device_domain)
                .map(|(key, choice)| (key.clone(), choice.clone()))
                .collect(),
            slots: effective
                .iter()
                .map(|page| {
                    if page.device_domain() == device_domain {
                        page.clone()
                    } else {
                        SlotChoice::default()
                    }
                })
                .collect(),
            values: self
                .values
                .iter()
                .filter(|(key, _)| scoped_ok(key))
                .map(|(key, map)| (key.clone(), map.clone()))
                .collect(),
            assignments: self
                .assignments
                .iter()
                .filter(|(key, _)| scoped_ok(key))
                .map(|(key, map)| (key.clone(), map.clone()))
                .collect(),
        }
    }

    /// The device-domain projection, stored in TCS settings (§10):
    /// only the served unit's own pages run in TCS.
    pub fn device_projection(&self) -> Self {
        self.domain_projection(true)
    }

    /// The host-domain projection, stored in the running GUI's GUI
    /// config (§10): only pages attached to that host's ports run in
    /// the GUI.
    pub fn host_projection(&self) -> Self {
        self.domain_projection(false)
    }

    /// Overlay the host-domain pages of `host` onto this document
    /// (the device-domain TCS document, CONTROLLER-SPEC §10). A host
    /// page the host document leaves empty keeps this document's page
    /// (a pre-split TCS document carried host pages; the first
    /// adoption preserves them as this GUI's host pages). The master
    /// flags (`enabled`, `show_log`) stay this document's.
    pub fn merge_host_projection(&mut self, host: &ControllerSettings) {
        let mine = self.effective_slots();
        let theirs = host.effective_slots();
        self.slots = (0..MIDI_CONTROLLER_SLOTS)
            .map(|slot| {
                if mine[slot].device_domain() {
                    mine[slot].clone()
                } else if theirs[slot].input_key.is_empty() && !theirs[slot].in_use {
                    mine[slot].clone()
                } else {
                    theirs[slot].clone()
                }
            })
            .collect();
        for (key, choice) in &host.devices {
            if !is_device_key(key) {
                self.devices.insert(key.clone(), choice.clone());
            }
        }
        for (key, map) in &host.values {
            if let Some(slot) = scoped_slot(key) {
                if slot < MIDI_CONTROLLER_SLOTS && !mine[slot].device_domain() {
                    self.values.insert(key.clone(), map.clone());
                }
            }
        }
        for (key, map) in &host.assignments {
            if let Some(slot) = scoped_slot(key) {
                if slot < MIDI_CONTROLLER_SLOTS && !mine[slot].device_domain() {
                    self.assignments.insert(key.clone(), map.clone());
                }
            }
        }
    }
}

/// The slot index of a per-slot storage key (`slot{n}:<protocol>`), or
/// `None` for an unscoped legacy key.
fn scoped_slot(key: &str) -> Option<usize> {
    let rest = key.strip_prefix("slot")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !rest[digits.len()..].starts_with(':') {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_devices_seed_the_slots_in_key_order() {
        let mut settings = ControllerSettings::default();
        settings.devices.insert(
            "device:1".into(),
            DeviceChoice { input: true, output: false, protocol: "mackie_control".into() },
        );
        settings.devices.insert(
            "device:0".into(),
            DeviceChoice { input: true, output: true, protocol: String::new() },
        );
        let slots = settings.effective_slots();
        assert_eq!(slots[0].input_key, "device:0");
        assert_eq!(slots[0].output_key, "device:0");
        assert!(slots[0].in_use);
        assert_eq!(slots[1].input_key, "device:1");
        assert_eq!(slots[1].output_key, "");
        assert!(!slots[2].in_use);
        // Materialising keeps the seed and pads to four pages.
        settings.ensure_slots();
        assert_eq!(settings.slots.len(), MIDI_CONTROLLER_SLOTS);
        assert_eq!(settings.slot(1).input_key, "device:1");
    }

    #[test]
    fn slot_scoped_values_overlay_the_protocol_values() {
        let mut settings = ControllerSettings::default();
        settings
            .values
            .entry("mackie_control".into())
            .or_default()
            .insert("full_lcd".into(), ControllerValue::Bool(true));
        settings
            .values
            .entry(ControllerSettings::slot_scope(2, "mackie_control"))
            .or_default()
            .insert("full_lcd".into(), ControllerValue::Bool(false));
        assert_eq!(
            settings.values_for_slot(0, "mackie_control")["full_lcd"],
            ControllerValue::Bool(true)
        );
        assert_eq!(
            settings.values_for_slot(2, "mackie_control")["full_lcd"],
            ControllerValue::Bool(false)
        );
    }

    #[test]
    fn projections_split_pages_by_domain_and_keep_slot_positions() {
        let mut settings = ControllerSettings { enabled: true, ..Default::default() };
        settings.slots = vec![
            SlotChoice { in_use: true, input_key: "device:0".into(), output_key: "device:0".into(), protocol: "mackie_control".into() },
            SlotChoice { in_use: true, input_key: "USB-MIDI:0".into(), output_key: String::new(), protocol: "generic_midi".into() },
            SlotChoice::default(),
            SlotChoice { in_use: true, input_key: "device:1".into(), output_key: String::new(), protocol: "mackie_control".into() },
        ];
        settings
            .values
            .entry(ControllerSettings::slot_scope(0, "mackie_control"))
            .or_default()
            .insert("a".into(), ControllerValue::Bool(true));
        settings
            .values
            .entry(ControllerSettings::slot_scope(1, "generic_midi"))
            .or_default()
            .insert("b".into(), ControllerValue::Choice("x".into()));
        settings
            .values
            .entry("mackie_control".into())
            .or_default()
            .insert("legacy".into(), ControllerValue::Bool(false));

        let device = settings.device_projection();
        assert_eq!(device.slot(0).input_key, "device:0");
        assert_eq!(device.slot(1), SlotChoice::default());
        assert_eq!(device.slot(3).input_key, "device:1");
        assert!(device.values.contains_key("slot0:mackie_control"));
        assert!(!device.values.contains_key("slot1:generic_midi"));
        // The unscoped legacy map rides in both projections.
        assert!(device.values.contains_key("mackie_control"));

        let host = settings.host_projection();
        assert_eq!(host.slot(0), SlotChoice::default());
        assert_eq!(host.slot(1).input_key, "USB-MIDI:0");
        assert!(host.values.contains_key("slot1:generic_midi"));
        assert!(!host.values.contains_key("slot0:mackie_control"));
        assert!(host.values.contains_key("mackie_control"));
        assert!(host.enabled);
    }

    #[test]
    fn merge_host_projection_overlays_host_pages_and_keeps_empty_ones() {
        let mut tcs = ControllerSettings { enabled: true, ..Default::default() };
        tcs.slots = vec![
            SlotChoice { in_use: true, input_key: "device:0".into(), output_key: String::new(), protocol: "mackie_control".into() },
            SlotChoice::default(),
            SlotChoice::default(),
            SlotChoice::default(),
        ];
        let mut host = ControllerSettings::default();
        host.slots = vec![
            SlotChoice { in_use: true, input_key: "device:9".into(), output_key: String::new(), protocol: "wrong".into() },
            SlotChoice { in_use: true, input_key: "USB-MIDI:0".into(), output_key: String::new(), protocol: "generic_midi".into() },
            SlotChoice::default(),
            SlotChoice::default(),
        ];
        tcs.merge_host_projection(&host);
        // The device page stays TCS's even when the host document
        // carries a device page at the same slot.
        assert_eq!(tcs.slot(0).input_key, "device:0");
        assert_eq!(tcs.slot(1).input_key, "USB-MIDI:0");

        // An empty host page keeps a pre-split TCS page (migration).
        let mut legacy = ControllerSettings::default();
        legacy.slots = vec![
            SlotChoice::default(),
            SlotChoice { in_use: true, input_key: "OldCard:0".into(), output_key: String::new(), protocol: "generic_midi".into() },
            SlotChoice::default(),
            SlotChoice::default(),
        ];
        let mut tcs2 = ControllerSettings::default();
        // Reuse: merge the empty host projection over the legacy doc.
        tcs2.merge_host_projection(&ControllerSettings::default());
        assert_eq!(tcs2.slot(1), SlotChoice::default());
        let mut tcs3 = legacy.clone();
        tcs3.merge_host_projection(&ControllerSettings::default());
        assert_eq!(tcs3.slot(1).input_key, "OldCard:0");
    }
}
