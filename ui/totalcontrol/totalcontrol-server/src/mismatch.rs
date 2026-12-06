//! Startup mismatch: the pre-connect comparison and the pending question.
//!
//! TCS compares the unit's captured pre-connect state with the TCS-state it
//! loaded.  A difference publishes a pending question.  The tray presents it;
//! the answer returns through the settings socket and the open transition
//! applies it before the unit is advertised.
//!
//! The comparison itself is owned here so every start and switch path uses
//! the same decoded view.  The UCX comparison is decoded from the binary
//! dump by `totalcontrol_core::fireface::UcxDump`; the host keeps no second
//! copy of the device values.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};

use serde_json::json;

use totalcontrol_core::fireface::device::Model;
use totalcontrol_core::fireface::UcxDump;
use totalcontrol_core::{MockDevice, RmeDevice, Scene};

use crate::backend::Backend;
use crate::core_backend::CoreBackend;

/// The two comparison groups, in the order TotalMix FX offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Channel and FX settings (first dialog).
    ChannelFx,
    /// Hardware-input mixer sends (second dialog).
    Mixer,
}

impl Group {
    pub fn id(self) -> &'static str {
        match self {
            Self::ChannelFx => "channel_fx",
            Self::Mixer => "mixer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ChannelFx => "Channel and FX settings",
            Self::Mixer => "Mixer state",
        }
    }
}

/// One decoded difference.
#[derive(Clone, Debug)]
pub struct Item {
    pub group: Group,
    pub text: String,
}

/// One pending startup question.
#[derive(Clone, Debug)]
pub struct Pending {
    pub model: String,
    pub serial: String,
    pub unit_key: String,
    pub items: Vec<Item>,
    /// A post-write difference or a failed answer, shown with the question.
    pub error: Option<String>,
    /// The chosen answer is being applied; the buttons are disabled.
    pub applying: bool,
    answer: Option<Answer>,
}

impl Pending {
    pub fn new(
        model: String,
        serial: String,
        unit_key: String,
        items: Vec<Item>,
    ) -> Self {
        Self {
            model,
            serial,
            unit_key,
            items,
            error: None,
            applying: false,
            answer: None,
        }
    }

    /// The settings-socket shape.  `answer` is internal and never sent.
    pub fn to_json(&self) -> serde_json::Value {
        let groups: Vec<serde_json::Value> = [Group::ChannelFx, Group::Mixer]
            .into_iter()
            .filter_map(|group| {
                let items: Vec<&str> = self
                    .items
                    .iter()
                    .filter(|item| item.group == group)
                    .map(|item| item.text.as_str())
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some(json!({
                        "id": group.id(),
                        "label": group.label(),
                        "items": items,
                    }))
                }
            })
            .collect();
        json!({
            "model": self.model,
            "serial": self.serial,
            "unit": self.unit_key,
            "groups": groups,
            "error": self.error,
            "applying": self.applying,
        })
    }
}

/// The answer to a pending question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Write TCS-state to the unit.
    TotalControl,
    /// Adopt the unit's decoded values into TCS-state.
    Device,
    /// Write TCS-state and store the per-unit policy.
    AlwaysTotalControl,
}

impl Answer {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "totalcontrol" => Some(Self::TotalControl),
            "device" => Some(Self::Device),
            "always" | "always_totalcontrol" => Some(Self::AlwaysTotalControl),
            _ => None,
        }
    }
}

/// The published pending question, shared by the open transition and the
/// settings socket.
pub struct Slot {
    inner: Mutex<Option<Pending>>,
    wake: Condvar,
}

impl Slot {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
            wake: Condvar::new(),
        }
    }

    /// Publish a new question.  Any previous answer is discarded.
    pub fn publish(&self, mut pending: Pending) {
        pending.answer = None;
        pending.applying = false;
        if let Ok(mut slot) = self.inner.lock() {
            *slot = Some(pending);
            self.wake.notify_all();
        }
    }

    /// The current question, for the settings answer.
    pub fn current(&self) -> Option<Pending> {
        self.inner.lock().ok().and_then(|slot| slot.clone())
    }

    pub fn is_pending(&self) -> bool {
        self.inner
            .lock()
            .map(|slot| slot.is_some())
            .unwrap_or(false)
    }

    /// Record the chosen answer.  The open transition wakes and applies it.
    pub fn answer(&self, answer: Answer) -> Result<(), String> {
        let mut slot = self
            .inner
            .lock()
            .map_err(|_| "the mismatch lock is poisoned".to_string())?;
        let Some(pending) = slot.as_mut() else {
            return Err("no startup mismatch is pending".into());
        };
        if pending.applying {
            return Err("the chosen state is being applied".into());
        }
        pending.answer = Some(answer);
        pending.applying = true;
        self.wake.notify_all();
        Ok(())
    }

    /// Wait for an answer, or return `None` when the question is cleared.
    pub fn wait_answer(&self, timeout: std::time::Duration) -> Option<Answer> {
        let mut slot = self.inner.lock().ok()?;
        loop {
            let pending = slot.as_ref()?;
            if let Some(answer) = pending.answer {
                let answer = answer;
                if let Some(pending) = slot.as_mut() {
                    pending.answer = None;
                }
                return Some(answer);
            }
            let (next, waited) = self.wake.wait_timeout(slot, timeout).ok()?;
            slot = next;
            if waited.timed_out() {
                return None;
            }
        }
    }

    /// Attach an error to the pending question and keep it open.
    pub fn fail(&self, error: String) {
        if let Ok(mut slot) = self.inner.lock() {
            if let Some(pending) = slot.as_mut() {
                pending.error = Some(error);
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut slot) = self.inner.lock() {
            *slot = None;
            self.wake.notify_all();
        }
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self::new()
    }
}

/// The decoded UCX comparison over one pre-connect dump.
///
/// The saved TCS-state is loaded into an offline mock of the same model, so
/// the comparison reads the saved values without touching the real unit.
pub struct UcxComparison {
    dump: UcxDump,
    base: Scene,
    backend: CoreBackend<MockDevice>,
    channel_device: Option<Scene>,
    mix_device: Option<Scene>,
    /// The unit's pre-load cell store.  A choice that does not include the
    /// mixer sends keeps these cells instead of writing the saved stale ones.
    device_cells: Option<Vec<crate::live_state::CellStoreDocument>>,
}

impl UcxComparison {
    /// Build the comparison from a saved TCS-state document.
    ///
    /// `state` may be a typed document or a legacy record blob.  An empty
    /// state starts from the factory model of the same unit.
    pub fn new(model: Model, state: &[u8]) -> Result<Self, String> {
        let mock = match model {
            Model::Ucx => MockDevice::open_ucx(),
            Model::Uc => MockDevice::open_uc(),
        }
        .map_err(|error| error.to_string())?;
        let mut backend = CoreBackend::new(mock);
        if !state.is_empty() {
            backend.load_live_state(state)?;
        }
        let base = backend.device().capture_scene();
        Ok(Self {
            dump: UcxDump::default(),
            base,
            backend,
            channel_device: None,
            mix_device: None,
            device_cells: None,
        })
    }

    /// Keep the unit's pre-load cell store for a non-mixer choice.
    pub fn with_device_state(mut self, state: &[u8]) -> Self {
        if let Ok(parsed) = crate::live_state::parse(state) {
            if let Some(host) = parsed.host {
                self.device_cells = Some(host.cells);
            }
        }
        self
    }

    /// Use a captured pre-connect dump.
    pub fn with_dump(mut self, words: HashMap<u16, u16>) -> Self {
        self.dump = UcxDump::new(words);
        self
    }

    /// Whether a dump is available.
    pub fn has_dump(&self) -> bool {
        !self.dump.words.is_empty()
    }

    /// The channel and FX differences, and the device scene they produce.
    pub fn channel_differences(&mut self) -> Vec<String> {
        let mut scene = self.base.clone();
        let items = self.dump.startup_differences_into(&mut scene);
        self.channel_device = Some(scene);
        items
    }

    /// Merge the channel/FX device values when the user chose the device.
    pub fn apply_channel_device(&mut self) {
        let Some(device) = self.channel_device.as_ref() else {
            return;
        };
        merge_channel_group(&mut self.base, device);
    }

    /// The hardware-input mixer differences, and the device scene they
    /// produce.  Run after the channel group is settled: the input link
    /// state decides how the device stores each send.
    pub fn mixer_differences(&mut self) -> Vec<String> {
        let mut scene = self.base.clone();
        let items = self.dump.mix_differences_into(&mut scene);
        self.mix_device = Some(scene);
        items
    }

    /// Merge the mixer device values when the user chose the device.
    pub fn apply_mixer_device(&mut self) {
        let Some(device) = self.mix_device.as_ref() else {
            return;
        };
        merge_mixer_group(&mut self.base, device);
    }

    /// The final TCS-state document for the chosen values.
    ///
    /// The offline model already carries the saved host stores (cells,
    /// groups, layouts, labels and opaque records).  Only the mixer scene is
    /// replaced; the document is then applied through the normal typed load.
    pub fn document(&mut self) -> Result<Vec<u8>, String> {
        let scene = self.base.clone();
        self.backend
            .device_mut()
            .apply_scene(&scene)
            .map_err(|error| error.to_string())?;
        // The offline backend still holds the saved cell leaves.  Rebuild the
        // model and the link leaves from the applied scene so the chosen
        // channel values win, but keep the saved cell store: the mixer-send
        // group is not offered yet, and the temporary mock has no device
        // cells to rebuild from.
        self.backend.refresh_state();
        self.backend.refresh_link_leaves();
        // The mixer-send group is not part of this choice.  Keep the unit's
        // pre-load cells so the written document does not silence a working
        // mix (or resurrect a stale one).
        if let Some(cells) = &self.device_cells {
            self.backend.replace_cells_from_documents(cells);
        }
        Ok(self.backend.persist_live_state())
    }

    /// The differences left after a chosen state was written.
    ///
    /// Only the channel/FX group is compared in the startup flow.  The
    /// hardware-input mixer group needs a direct typed-cell comparison before
    /// it can be offered; its decoder is kept for that work.
    pub fn remaining(&mut self) -> Vec<String> {
        self.channel_differences()
    }
}

/// Merge the channel/FX group.  The input sends belong to the mixer group
/// and keep the value the channel dialog started with.
fn merge_channel_group(base: &mut Scene, device: &Scene) {
    for (target, source) in base.inputs.iter_mut().zip(device.inputs.iter()) {
        let volumes = target.volumes.clone();
        let pans = target.pans.clone();
        let balance = target.balance.clone();
        *target = source.clone();
        target.volumes = volumes;
        target.pans = pans;
        target.balance = balance;
    }
    base.playbacks = device.playbacks.clone();
    base.outputs = device.outputs.clone();
    base.settings = device.settings.clone();
    base.matrix_overrides = device.matrix_overrides.clone();
}

/// Merge the mixer group: the hardware-input sends only.
fn merge_mixer_group(base: &mut Scene, device: &Scene) {
    for (target, source) in base.inputs.iter_mut().zip(device.inputs.iter()) {
        target.volumes = source.volumes.clone();
        target.pans = source.pans.clone();
        target.balance = source.balance.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_parses_and_rejects_an_unknown_choice() {
        assert_eq!(Answer::parse("totalcontrol"), Some(Answer::TotalControl));
        assert_eq!(Answer::parse("device"), Some(Answer::Device));
        assert_eq!(Answer::parse("always"), Some(Answer::AlwaysTotalControl));
        assert_eq!(Answer::parse("other"), None);
    }

    #[test]
    fn a_pending_question_groups_the_items_in_order() {
        let pending = Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "Fireface-UCX-unit".into(),
            vec![
                Item {
                    group: Group::Mixer,
                    text: "send".into(),
                },
                Item {
                    group: Group::ChannelFx,
                    text: "gain".into(),
                },
            ],
        );
        let json = pending.to_json();
        assert_eq!(json["groups"][0]["id"], "channel_fx");
        assert_eq!(json["groups"][0]["items"][0], "gain");
        assert_eq!(json["groups"][1]["id"], "mixer");
        assert_eq!(json["groups"][1]["items"][0], "send");
        assert!(json.get("answer").is_none());
    }

    #[test]
    fn an_answer_wakes_the_waiting_transition() {
        let slot = Slot::new();
        assert!(slot.answer(Answer::Device).is_err());
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "key".into(),
            Vec::new(),
        ));
        slot.answer(Answer::Device).expect("answer");
        assert_eq!(
            slot.wait_answer(std::time::Duration::from_millis(1)),
            Some(Answer::Device)
        );
        // The answer is consumed once.
        assert_eq!(
            slot.wait_answer(std::time::Duration::from_millis(1)),
            None
        );
        slot.clear();
        assert!(!slot.is_pending());
    }

    /// Recovery for a desk whose saved sends/links are stale: relink the
    /// Phones pair, restore the known unit sends, then rebuild the saved
    /// document from the unit's cells and the saved channels.
    ///
    /// Run with the server stopped and `TOTALCONTROL_STATE_FILE` set.
    #[test]
    #[ignore = "needs the UCX, the server stopped and TOTALCONTROL_STATE_FILE"]
    fn recover_local_scene_from_the_unit() {
        use totalcontrol_core::fireface::{Fireface, Model};
        use totalcontrol_core::{ChannelId, RmeDevice};
        let path = std::env::var("TOTALCONTROL_STATE_FILE").expect("state file");
        let saved = std::fs::read(&path).expect("read state");
        let mut device = Fireface::open_model(Some(Model::Ucx)).expect("open UCX");
        // Establish the real links before a link write, or the model's
        // default "linked" makes the write a no-op.
        device
            .begin_startup_state_dump(std::time::Duration::from_millis(2500))
            .expect("start dump");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while device.startup_dump_pending() && std::time::Instant::now() < deadline {
            device.poll_events().expect("poll");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        device.set_output_linked(0, true).expect("link phones");
        device
            .set_input_pair_linked(0, true)
            .expect("link input 1/2");
        let sends = [
            (0usize, 0usize, 0.0f32),
            (1, 0, 0.0),
            (0, 1, -32.6),
            (1, 1, -32.6),
            (0, 3, -5.2),
            (1, 3, -5.2),
            (4, 3, -34.4),
            (5, 3, -34.4),
            (10, 8, -44.0),
            (11, 8, -44.0),
        ];
        for (input, pair, db) in sends {
            device
                .set_volume(ChannelId::Input(input), pair, 10f32.powf(db / 20.0))
                .expect("send level");
            device.set_pan(ChannelId::Input(input), pair, 0).expect("send pan");
        }
        let backend = CoreBackend::new(device);
        let device_state = backend.persist_live_state();
        // The saved document's links are stale; take the unit's links from
        // the device document.  The sends are taken from the same document
        // through `with_device_state`.
        let mut saved_doc: serde_json::Value =
            serde_json::from_slice(&saved).expect("saved document");
        let device_doc: serde_json::Value =
            serde_json::from_slice(&device_state).expect("device document");
        if let (Some(saved_host), Some(device_host)) = (
            saved_doc.get_mut("host"),
            device_doc.get("host"),
        ) {
            if let Some(leaves) = device_host.get("link_leaves") {
                saved_host["link_leaves"] = leaves.clone();
            }
        }
        if let (Some(saved_channels), Some(device_channels)) = (
            saved_doc
                .get_mut("mixer")
                .and_then(|mixer| mixer.get_mut("channels")),
            device_doc
                .get("mixer")
                .and_then(|mixer| mixer.get("channels")),
        ) {
            for (key, device_channel) in device_channels.as_object().into_iter().flatten() {
                if let Some(link) = device_channel
                    .get("fields")
                    .and_then(|fields| fields.get("link"))
                {
                    if let Some(saved_channel) = saved_channels.get_mut(key) {
                        saved_channel["fields"]["link"] = link.clone();
                    }
                }
            }
        }
        let saved = serde_json::to_vec(&saved_doc).expect("serialize saved document");
        let mut comparison = UcxComparison::new(Model::Ucx, &saved)
            .expect("comparison")
            .with_device_state(&device_state);
        let document = comparison.document().expect("document");
        std::fs::write(&path, document).expect("write state");
    }

    #[test]
    #[ignore = "needs a local TCS-state file in TOTALCONTROL_STATE_FILE"]
    fn a_local_state_loads_into_the_offline_model() {
        let path = std::env::var("TOTALCONTROL_STATE_FILE").expect("state file");
        let state = std::fs::read(path).expect("read state");
        let mut comparison =
            UcxComparison::new(Model::Ucx, &state).expect("comparison");
        eprintln!(
            "input0 volumes {:?} pans {:?}",
            &comparison.base.inputs[0].volumes,
            &comparison.base.inputs[0].pans
        );
        let document = comparison.document().expect("document");
        assert!(document.starts_with(b"{"));
    }

    #[test]
    fn a_saved_gain_is_compared_with_the_decoded_dump() {
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.device_mut().set_gain(0, 12).expect("set gain");
        let state = source.persist_live_state();
        let mut words = HashMap::new();
        // Device AN1 gain reads 0 dB; the saved state has 12 dB.
        words.insert(0x0007, 0);
        let mut comparison = UcxComparison::new(Model::Ucx, &state)
            .expect("comparison")
            .with_dump(words);
        let items = comparison.channel_differences();
        assert!(
            items.iter().any(|item| item.contains("AN1 gain")),
            "{items:?}"
        );
        comparison.apply_channel_device();
        let document = comparison.document().expect("document");
        let mut restored =
            CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.load_live_state(&document).expect("load");
        assert_eq!(restored.device().inputs()[0].gain, Some(0));
    }

    #[test]
    fn a_channel_choice_keeps_the_units_live_mixer_cells() {
        use crate::record::{decode_records, f32_value, value_f32};
        use crate::state_map::cell_key;
        let mut saved = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        saved.device_mut().set_gain(0, 12).expect("set gain");
        let saved = saved.persist_live_state();

        let mut device = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        device.apply(&[(cell_key(0, 2, 0, 0), f32_value(-12.0))]);
        let device = device.persist_live_state();

        let mut words = HashMap::new();
        words.insert(0x0007, 0);
        let mut comparison = UcxComparison::new(Model::Ucx, &saved)
            .expect("comparison")
            .with_device_state(&device)
            .with_dump(words);
        assert!(!comparison.channel_differences().is_empty());
        comparison.apply_channel_device();
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cell = decode_records(&restored.blob())
            .into_iter()
            .find(|(key, _)| *key == cell_key(0, 2, 0, 0))
            .map(|(_, value)| value_f32(&value));
        assert_eq!(
            cell,
            Some(-12.0),
            "the channel choice must keep the unit's live sends"
        );
    }

    #[test]
    fn a_channel_choice_keeps_the_saved_mixer_cells() {
        use crate::record::{decode_records, f32_value, value_f32};
        use crate::state_map::cell_key;
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        // A saved send and a preamp gain that the dump will contradict.
        source.apply(&[(cell_key(0, 2, 0, 0), f32_value(-12.0))]);
        source.device_mut().set_gain(0, 12).expect("set gain");
        let state = source.persist_live_state();
        let mut words = HashMap::new();
        words.insert(0x0007, 0);
        let mut comparison = UcxComparison::new(Model::Ucx, &state)
            .expect("comparison")
            .with_dump(words);
        assert!(!comparison.channel_differences().is_empty());
        comparison.apply_channel_device();
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cell = decode_records(&restored.blob())
            .into_iter()
            .find(|(key, _)| *key == cell_key(0, 2, 0, 0))
            .map(|(_, value)| value_f32(&value));
        assert_eq!(
            cell,
            Some(-12.0),
            "the channel choice must not clear the saved sends"
        );
    }

    #[test]
    fn the_offline_model_starts_from_the_saved_state() {
        let mock = MockDevice::open_ucx().expect("mock");
        let mut source = CoreBackend::new(mock);
        source
            .device_mut()
            .set_gain(0, 12)
            .expect("set gain");
        let state = source.persist_live_state();
        let mut comparison =
            UcxComparison::new(Model::Ucx, &state).expect("comparison");
        // With no dump, both groups agree with the saved state.
        assert!(comparison.channel_differences().is_empty());
        assert!(comparison.mixer_differences().is_empty());
        let document = comparison.document().expect("document");
        assert!(document.starts_with(b"{"));
    }
}
