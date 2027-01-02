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
}
