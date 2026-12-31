//! Startup mismatch: the pre-connect comparison and the pending question.
//!
//! TCS compares the unit's captured pre-connect state with the TCS-state it
//! loaded.  A difference publishes a pending question.  The tray presents it;
//! the answer returns through the settings socket and the open transition
//! applies it before the unit is advertised.
//!
//! The comparison itself is owned here so every start and switch path uses
//! the same decoded view.  The dump comparison is decoded from the binary
//! dump; the host keeps no second
//! copy of the device values.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};

use serde_json::json;

use totalcontrol_core::fireface::device::ReadableState;
use totalcontrol_core::profile::{DumpDecoder, ProfileId};
use totalcontrol_core::fireface::{DecodedDump, UcxDump};
use totalcontrol_core::{MockDevice, RmeDevice, Scene};

use crate::backend::Backend;
use crate::core_backend::CoreBackend;

/// The comparison groups, in the order TotalMix FX offers them. The UC
/// offers only the device-settings group; it has no mixer readback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Channel and FX settings (first dialog).
    ChannelFx,
    /// Hardware-input mixer sends (second dialog).
    Mixer,
    /// UC device settings: options word plus switches and references.
    DeviceSettings,
}

impl Group {
    pub fn id(self) -> &'static str {
        match self {
            Self::ChannelFx => "channel_fx",
            Self::Mixer => "mixer",
            Self::DeviceSettings => "device_settings",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ChannelFx => "Channel and FX settings",
            Self::Mixer => "Mixer state",
            Self::DeviceSettings => "Device settings",
        }
    }
}

/// One decoded difference.
#[derive(Clone, Debug)]
pub struct Item {
    pub group: Group,
    pub text: String,
}

/// Record every difference to the log, not only the count. Each item text
/// carries the device and TotalControl values; keeping them makes a
/// recurring startup mismatch analysable after the fact. Every start and
/// switch path logs through this one helper.
pub fn log_items(group: Group, items: &[String]) {
    for item in items {
        log::info!("startup mismatch item [{}]: {item}", group.id());
    }
}

/// One pending startup question.
#[derive(Clone, Debug)]
pub struct Pending {
    /// Instance generation assigned by `Slot::publish`. An answer is
    /// accepted only for the generation it was read from, so a slow
    /// answerer cannot answer the next group's question by accident.
    pub generation: u64,
    pub model: String,
    pub serial: String,
    pub unit_key: String,
    /// The group this question covers (all items share it; `None` only
    /// for an empty synthetic question). Always-answers persist the
    /// policy for this group.
    pub group: Option<Group>,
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
        let group = items.first().map(|item| item.group);
        Self {
            generation: 0,
            model,
            serial,
            unit_key,
            group,
            items,
            error: None,
            applying: false,
            answer: None,
        }
    }

    /// The settings-socket shape.  `answer` is internal and never sent.
    pub fn to_json(&self) -> serde_json::Value {
        let groups: Vec<serde_json::Value> =
            [Group::ChannelFx, Group::Mixer, Group::DeviceSettings]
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
    inner: Mutex<SlotState>,
    wake: Condvar,
}

struct SlotState {
    pending: Option<Pending>,
    next_generation: u64,
}

impl Slot {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SlotState {
                pending: None,
                next_generation: 0,
            }),
            wake: Condvar::new(),
        }
    }

    /// Publish a new question with the next generation. Any previous
    /// answer is discarded. Answers naming an older generation are
    /// refused by `answer`.
    pub fn publish(&self, mut pending: Pending) {
        pending.answer = None;
        pending.applying = false;
        if let Ok(mut slot) = self.inner.lock() {
            slot.next_generation += 1;
            pending.generation = slot.next_generation;
            slot.pending = Some(pending);
            self.wake.notify_all();
        }
    }

    /// The current question, for the settings answer.
    pub fn current(&self) -> Option<Pending> {
        self.inner
            .lock()
            .ok()
            .and_then(|slot| slot.pending.clone())
    }

    pub fn is_pending(&self) -> bool {
        self.inner
            .lock()
            .map(|slot| slot.pending.is_some())
            .unwrap_or(false)
    }

    /// Record the chosen answer for one question generation. The open
    /// transition wakes and applies it. An answer naming a superseded
    /// generation is refused and changes nothing.
    pub fn answer(&self, answer: Answer, generation: u64) -> Result<(), String> {
        let mut slot = self
            .inner
            .lock()
            .map_err(|_| "the mismatch lock is poisoned".to_string())?;
        let Some(pending) = slot.pending.as_mut() else {
            return Err("no startup mismatch is pending".into());
        };
        if pending.generation != generation {
            return Err("the startup mismatch question has changed".into());
        }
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
            let pending = slot.pending.as_ref()?;
            if let Some(answer) = pending.answer {
                let answer = answer;
                if let Some(pending) = slot.pending.as_mut() {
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
            if let Some(pending) = slot.pending.as_mut() {
                pending.error = Some(error);
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut slot) = self.inner.lock() {
            slot.pending = None;
            self.wake.notify_all();
        }
    }
}

impl Default for Slot {
    fn default() -> Self {
        Self::new()
    }
}

/// The decoded word-dump comparison over one pre-connect dump.
///
/// The saved TCS-state is loaded into an offline mock of the same
/// profile, so the comparison reads the saved values without touching
/// the real unit.
pub struct DumpComparison {
    dump: UcxDump,
    /// The class-decoded dump for a packed profile.  `None` on the
    /// word-map (UCX-class) path, which compares through `dump`.
    decoded: Option<DecodedDump>,
    base: Scene,
    backend: CoreBackend<MockDevice>,
    channel_device: Option<Scene>,
    /// The user chose the device for the hardware-input mixer group.
    mixer_adopted: bool,
}

/// Where one comparison's dump source came from.
enum DumpSource {
    /// An address→value word map (the UCX class and the tests).
    Words(HashMap<u16, u16>),
    /// A class-decoded dump carrying its raw stream and matrix
    /// records (every word-dump class at a real unit).
    Decoded(DecodedDump),
}

impl DumpComparison {
    /// Build the comparison from a saved TCS-state document.
    ///
    /// `state` may be a typed document or a legacy record blob.  An empty
    /// state starts from the factory model of the same unit.
    pub fn new(profile: ProfileId, state: &[u8]) -> Result<Self, String> {
        Self::build(profile, state, None)
    }

    /// Build the comparison with the captured pre-connect dump.
    ///
    /// The dump is applied to the offline unit before the saved document.
    /// A field the document does not carry therefore keeps the unit value;
    /// a field the document carries keeps the saved value.
    pub fn new_with_dump(
        profile: ProfileId,
        state: &[u8],
        words: HashMap<u16, u16>,
    ) -> Result<Self, String> {
        Self::build(profile, state, Some(DumpSource::Words(words)))
    }

    /// Build the comparison with the captured class-decoded dump.
    ///
    /// The packed classes carry their matrix records here; a word map
    /// has already collapsed the level and pan halves that share an
    /// address, so the word-map constructor cannot serve them.
    pub fn new_with_decoded(
        profile: ProfileId,
        state: &[u8],
        decoded: DecodedDump,
    ) -> Result<Self, String> {
        Self::build(profile, state, Some(DumpSource::Decoded(decoded)))
    }

    fn build(
        profile: ProfileId,
        state: &[u8],
        source: Option<DumpSource>,
    ) -> Result<Self, String> {
        let mock = MockDevice::open_for_profile(profile).map_err(|error| error.to_string())?;
        let (dump, decoded) = match source {
            Some(DumpSource::Words(words)) => (UcxDump::new(words), None),
            Some(DumpSource::Decoded(decoded)) => {
                let dump = if decoded.decoder == DumpDecoder::UcxUfx {
                    decoded.ucx_dump()
                } else {
                    UcxDump::default()
                };
                (dump, Some(decoded))
            }
            None => (UcxDump::default(), None),
        };
        let has_dump = !dump.words.is_empty()
            || decoded
                .as_ref()
                .is_some_and(|decoded| !decoded.words.is_empty());
        let mut backend = CoreBackend::new(mock);
        let seed = if !has_dump || state.is_empty() {
            None
        } else {
            Some(match &decoded {
                Some(decoded) if decoded.decoder != DumpDecoder::UcxUfx => {
                    seed_mixer_decoded(profile, &mixer_view(decoded))?
                }
                _ => seed_mixer(profile, &dump)?,
            })
        };
        if !state.is_empty() {
            backend.load_live_state_seeded(state, seed.as_ref())?;
        } else if has_dump {
            let mut scene = backend.device().capture_scene();
            match &decoded {
                Some(decoded) if decoded.decoder != DumpDecoder::UcxUfx => {
                    mixer_view(decoded).apply_to_scene(&mut scene);
                }
                _ => {
                    dump.apply_to_scene(&mut scene);
                }
            }
            backend
                .apply_mixer_scene(&scene)
                .map_err(|error| error.to_string())?;
        }
        // A Main/Phones pair is linked by definition.  A saved split is
        // stale host state; normalize it before comparing or saving.
        backend.normalize_monitor_links();
        let mut base = backend.device().capture_scene();
        if let Some(decoded) = &decoded {
            if decoded.decoder != DumpDecoder::UcxUfx {
                // The packed host-only fields (pair links, the effect
                // block, output-mute enable) seed the base silently
                // under both answers, as on the UCX-class path.
                let mut host = base.clone();
                mixer_view(decoded).apply_to_scene(&mut host);
                base.settings.input_pair_link = host.settings.input_pair_link;
                base.settings.output_link = host.settings.output_link;
                base.settings.reverb = host.settings.reverb;
                base.settings.echo = host.settings.echo;
                base.settings.output_mute_enable = host.settings.output_mute_enable;
            } else if !dump.words.is_empty() {
                dump.seed_host_only(&mut base);
            }
        } else if !dump.words.is_empty() {
            dump.seed_host_only(&mut base);
        }
        Ok(Self {
            dump,
            decoded,
            base,
            backend,
            channel_device: None,
            mixer_adopted: false,
        })
    }

    /// Whether a dump is available.
    pub fn has_dump(&self) -> bool {
        !self.dump.words.is_empty()
            || self
                .decoded
                .as_ref()
                .is_some_and(|decoded| !decoded.words.is_empty())
    }

    /// The packed-classes decoder of this comparison, when the dump
    /// arrived decoded.  `None` on the word-map path.
    fn packed_decoder(&self) -> Option<DumpDecoder> {
        self.decoded.as_ref().map(|decoded| decoded.decoder)
    }

    /// The channel and FX differences, and the device scene they produce.
    pub fn channel_differences(&mut self) -> Vec<String> {
        if matches!(self.packed_decoder(), Some(decoder) if decoder != DumpDecoder::UcxUfx)
        {
            // The packed classes seed their channel fields from the
            // labeled records with no difference list (the decoder's
            // stated law); the mixer group below owns the packed
            // differences.  Record the device scene so a later channel
            // adoption merges from it.
            let scene = self.packed_device_scene();
            self.channel_device = Some(scene);
            return Vec::new();
        }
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

    /// The hardware-input mixer differences.  Run after the channel group is
    /// settled: the input link state decides how the device stores each send.
    ///
    /// The comparison runs over the typed cell store, not a scene round trip.
    /// The chosen channel values are first applied to the offline model so
    /// the link, trim and No-Trim predicates match the values the write path
    /// will use.
    pub fn mixer_differences(&mut self) -> Vec<String> {
        if let Some(decoder) = self.packed_decoder() {
            if decoder != DumpDecoder::UcxUfx {
                return self.packed_mixer_differences(decoder);
            }
        }
        self.apply_base_to_backend();
        self.backend.input_mix_differences(&self.dump)
    }

    /// Adopt the unit's hardware-input records when the user chose the device.
    pub fn apply_mixer_device(&mut self) {
        if let Some(decoder) = self.packed_decoder() {
            if decoder != DumpDecoder::UcxUfx {
                if packed_mixer_active(decoder) {
                    let device = self.packed_solved_device_scene(decoder);
                    merge_mixer_sends(&mut self.base, &device);
                    self.mixer_adopted = true;
                }
                return;
            }
        }
        self.apply_base_to_backend();
        self.backend.adopt_input_mix(&self.dump);
        self.mixer_adopted = true;
    }

    /// The device scene a packed dump seeds over the base: the labeled
    /// records and matrix records applied by the decoder's seeding law.
    /// A half with no matrix record leaves its base slot unchanged, so
    /// it compares equal by construction.
    fn packed_device_scene(&self) -> Scene {
        let mut scene = self.base.clone();
        if let Some(decoded) = &self.decoded {
            mixer_view(decoded).apply_to_scene(&mut scene);
        }
        scene
    }

    /// The packed device scene with the linked-pair solve applied.
    ///
    /// `apply_packed_records` collapses a linked UsbH19/Hm source pair
    /// to the even member's records, so the device scene alone cannot
    /// carry the pair solve.  For each linked pair the solve reads the
    /// decoded matrix records directly: at a linked destination the
    /// solved send sets both members' per-pair cell; at a split
    /// destination it sets the even member's cells (the per-pair cell
    /// at the even destination, the odd cell at the odd destination).
    /// An off solved send stores no pan.
    fn packed_solved_device_scene(&self, decoder: DumpDecoder) -> Scene {
        let mut scene = self.packed_device_scene();
        if !matches!(decoder, DumpDecoder::UsbH19 | DumpDecoder::Hm) {
            return scene;
        }
        let Some(decoded) = &self.decoded else {
            return scene;
        };
        let input_count = scene.inputs.len();
        for even in (0..input_count).step_by(2) {
            if even + 1 >= input_count || !input_pair_linked(&scene.settings, even) {
                continue;
            }
            let solved = packed_pair_solve(decoded, &scene, even, decoder);
            for (destination, send) in solved.iter().enumerate() {
                let Some(send) = send else {
                    continue;
                };
                let pair = destination / 2;
                let odd_destination = destination % 2 == 1;
                let destination_linked = scene
                    .settings
                    .output_link
                    .get(pair)
                    .copied()
                    .unwrap_or(true);
                let level = if send.level_db <= -65.0 {
                    0.0
                } else {
                    10f32.powf(send.level_db / 20.0)
                };
                let pan = (send.pan * 100.0).round().clamp(-100.0, 100.0) as i8;
                // An off solved send stores no pan.
                let store_pan = send.level_db > -65.0;
                if destination_linked {
                    if odd_destination {
                        continue;
                    }
                    for member in [even, even + 1] {
                        let input = &mut scene.inputs[member];
                        if pair < input.volumes.len() {
                            input.volumes[pair] = level;
                        }
                        if store_pan && pair < input.pans.len() {
                            input.pans[pair] = pan;
                        }
                        if pair < input.odd_volumes.len() {
                            input.odd_volumes[pair] = None;
                        }
                        if pair < input.odd_pans.len() {
                            input.odd_pans[pair] = None;
                        }
                    }
                } else {
                    let input = &mut scene.inputs[even];
                    if odd_destination {
                        if pair >= input.odd_volumes.len() {
                            input.odd_volumes.resize(pair + 1, None);
                        }
                        if pair >= input.odd_pans.len() {
                            input.odd_pans.resize(pair + 1, None);
                        }
                        input.odd_volumes[pair] = Some(level);
                        if store_pan {
                            input.odd_pans[pair] = Some(pan);
                        }
                    } else {
                        if pair < input.volumes.len() {
                            input.volumes[pair] = level;
                        }
                        if store_pan && pair < input.pans.len() {
                            input.pans[pair] = pan;
                        }
                    }
                }
            }
        }
        scene
    }

    /// The packed mixer differences: the device scene's sends against
    /// the base sends, per source and destination pair.
    ///
    /// The adoption law is the vendor matrix-cache reconcile's direct
    /// store (TOTALCONTROL-MIXER-STATE-SPEC §12.7): a level differs
    /// when the decibel delta exceeds 0.1 and the two levels are not
    /// both at or above 6.0 dB; a pan differs when the delta exceeds
    /// 0.01 and the device pan lies in -1..1.  A level at or below
    /// -65 dB is off.  For the UsbH19 and Hm classes a linked input
    /// pair is compared once, at its even member: the solved device
    /// scene carries the pair-solve send there (both members at a
    /// linked destination, the even member at a split destination),
    /// so the odd member reports no separate difference.
    fn packed_mixer_differences(&self, decoder: DumpDecoder) -> Vec<String> {
        if !packed_mixer_active(decoder) {
            return Vec::new();
        }
        let device = self.packed_solved_device_scene(decoder);
        let pair_solved = matches!(decoder, DumpDecoder::UsbH19 | DumpDecoder::Hm);
        let linked_input: Vec<bool> = (0..device.inputs.len())
            .map(|index| input_pair_linked(&device.settings, index))
            .collect();
        let mut out = Vec::new();
        for (index, (base, device)) in self
            .base
            .inputs
            .iter()
            .zip(device.inputs.iter())
            .enumerate()
        {
            if pair_solved && index % 2 == 1 && linked_input[index] {
                continue;
            }
            packed_send_differences(
                &format!("Input {}", index + 1),
                base,
                device,
                &mut out,
            );
        }
        for (index, (base, device)) in self
            .base
            .playbacks
            .iter()
            .zip(device.playbacks.iter())
            .enumerate()
        {
            packed_strip_differences(
                &format!("Playback {}", index + 1),
                &base.volumes,
                &base.pans,
                &base.odd_volumes,
                &base.odd_pans,
                &device.volumes,
                &device.pans,
                &device.odd_volumes,
                &device.odd_pans,
                &mut out,
            );
        }
        out
    }

    /// Apply the chosen channel scene to the offline model without touching
    /// the saved cell store.  The comparator reads link, trim and No-Trim
    /// predicates from the device model.
    fn apply_base_to_backend(&mut self) {
        let scene = self.base.clone();
        if self.backend.apply_mixer_scene(&scene).is_ok() {
            self.backend.refresh_state();
            self.backend.refresh_link_leaves();
        }
    }

    /// The final TCS-state document for the chosen values.
    ///
    /// The offline model already carries the saved host stores (cells,
    /// groups, layouts, labels and opaque records).  Only the mixer scene is
    /// replaced; the document is then applied through the normal typed load.
    pub fn document(&mut self) -> Result<Vec<u8>, String> {
        let scene = self.base.clone();
        self.backend
            .apply_mixer_scene(&scene)
            .map_err(|error| error.to_string())?;
        // The offline backend holds the saved cell leaves plus any adopted
        // mixer records.  Rebuild the model and the link leaves from the
        // applied scene so the chosen channel values win, while the cell
        // store carries the chosen mixer sends.
        self.backend.refresh_state();
        self.backend.refresh_link_leaves();
        // `refresh_state` rebuilds the model from the applied scene, which
        // does not carry the adopted hardware-input sends.  Put the adopted
        // cell store back into the served model before it is saved.
        if self.mixer_adopted {
            match self.packed_decoder() {
                Some(decoder) if decoder != DumpDecoder::UcxUfx => {
                    // The packed adoption lives in the base scene, which
                    // `apply_mixer_scene` just put on the offline device.
                    // Copy the adopted sends into the host cell store so
                    // the saved document carries them.  Every packed
                    // input is adopted: unlinked sources directly, a
                    // linked UsbH19/Hm pair by its solved sends.
                    let adopt_input: Vec<bool> = vec![true; self.base.inputs.len()];
                    self.backend.adopt_device_cells(&adopt_input, true);
                    self.backend.refresh_link_leaves();
                }
                _ => {
                    self.backend.resync_input_mix_state();
                    self.backend.refresh_link_leaves();
                }
            }
        }
        Ok(self.backend.persist_live_state())
    }

    /// The differences left after a chosen state was written.
    ///
    /// Both startup groups are checked, so a failed mixer adoption is never
    /// reported as a clean sync.
    pub fn remaining(&mut self) -> Vec<String> {
        let mut items = self.channel_differences();
        items.extend(self.mixer_differences());
        items
    }
}

/// The settings comparison over the captured device-settings snapshot.
///
/// This capture kind has no mixer readback: the mixer is host-owned and always
/// written from TCS-state. Only the device-settings group (options word,
/// switches, references) is readable on request, stored in the unit,
/// and compared. Front-panel gain and output-level moves drained at
/// open are device-originated changes: they are adopted into the base
/// scene before anything is compared or written, exactly as a live
/// front-panel event after the open would be.
pub struct SettingsComparison {
    device: ReadableState,
    base: Scene,
    backend: CoreBackend<MockDevice>,
}

impl SettingsComparison {
    pub fn new(
        profile: ProfileId,
        state: &[u8],
        device: ReadableState,
    ) -> Result<Self, String> {
        let mock = MockDevice::open_for_profile(profile).map_err(|error| error.to_string())?;
        let mut backend = CoreBackend::new(mock);
        if !state.is_empty() {
            backend
                .load_live_state_seeded(state, None)
                .map_err(|error| error.to_string())?;
        }
        backend.normalize_monitor_links();
        let mut base = backend.device().capture_scene();
        for &(idx, gain) in &device.input_gain {
            if let Some(input) = base.inputs.get_mut(idx) {
                input.gain = Some(gain);
            }
        }
        for &(idx, volume) in &device.output_volume {
            if let Some(output) = base.outputs.get_mut(idx) {
                output.volume = volume;
            }
        }
        Ok(Self {
            device,
            base,
            backend,
        })
    }

    /// The device-settings differences against the loaded document.
    pub fn differences(&self) -> Vec<String> {
        self.device.device_setting_differences(&self.base)
    }

    /// Adopt the captured switches and references into the base scene.
    /// The options fields are device-owned and never document-carried,
    /// so they are not adopted anywhere.
    pub fn apply_device(&mut self) {
        self.base.settings.line_out_ref = self.device.line_out_ref;
        self.base.settings.line_in_ref = self.device.line_in_ref;
        self.base.settings.phones_ref = self.device.phones_ref;
        for i in 0..2 {
            if let Some(input) = self.base.inputs.get_mut(i) {
                input.phantom = self.device.phantom[i];
            }
        }
        for (slot, i) in (2..4).enumerate() {
            if let Some(input) = self.base.inputs.get_mut(i) {
                input.pad = self.device.pad[slot];
                input.instrument = self.device.instrument[slot];
            }
        }
    }

    /// The chosen scene, for the post-write comparison.
    pub fn scene(&self) -> &Scene {
        &self.base
    }

    /// The final TCS-state document for the chosen values.
    pub fn document(&mut self) -> Result<Vec<u8>, String> {
        let scene = self.base.clone();
        self.backend
            .apply_mixer_scene(&scene)
            .map_err(|error| error.to_string())?;
        self.backend.refresh_state();
        self.backend.refresh_link_leaves();
        Ok(self.backend.persist_live_state())
    }
}

/// Project the unit state described by the dump into the mixer model.
fn seed_mixer(
    profile: ProfileId,
    dump: &UcxDump,
) -> Result<crate::mixer_model::MixerState, String> {
    let mock = MockDevice::open_for_profile(profile).map_err(|error| error.to_string())?;
    let mut backend = CoreBackend::new(mock);
    let mut scene = backend.device().capture_scene();
    dump.apply_to_scene(&mut scene);
    backend
        .apply_mixer_scene(&scene)
        .map_err(|error| error.to_string())?;
    let profile = &crate::mixer_profile::for_device(backend.device());
    Ok(crate::mixer_projection::project(backend.device(), profile))
}

/// Project the unit state a packed-class dump describes into the mixer
/// model.  The decoded dump seeds the scene from its labeled records,
/// matrix records included.
fn seed_mixer_decoded(
    profile: ProfileId,
    dump: &DecodedDump,
) -> Result<crate::mixer_model::MixerState, String> {
    let mock = MockDevice::open_for_profile(profile).map_err(|error| error.to_string())?;
    let mut backend = CoreBackend::new(mock);
    let mut scene = backend.device().capture_scene();
    dump.apply_to_scene(&mut scene);
    backend
        .apply_mixer_scene(&scene)
        .map_err(|error| error.to_string())?;
    let profile = &crate::mixer_profile::for_device(backend.device());
    Ok(crate::mixer_projection::project(backend.device(), profile))
}

/// The dump view the mixer model seeds and compares from.
///
fn mixer_view(decoded: &DecodedDump) -> DecodedDump {
    decoded.clone()
}

/// Whether the packed mixer group adopts sends for this decoder.  The
/// UfxP class stores matrix cells directly for every source.  The
/// UsbH19 and Hm classes store directly at an unlinked source and
/// solve a linked source pair (TOTALCONTROL-MIXER-STATE-SPEC §12.7).
fn packed_mixer_active(decoder: DumpDecoder) -> bool {
    matches!(
        decoder,
        DumpDecoder::UsbH19 | DumpDecoder::UfxP | DumpDecoder::Hm
    )
}

/// The vendor reconcile gain law for one matrix level in decibels:
/// at or above 6 dB the gain is 2.0, at or below -65 dB it is 0.
fn packed_gain(level_db: f32) -> f32 {
    if level_db >= 6.0 {
        2.0
    } else if level_db <= -65.0 {
        0.0
    } else {
        10f32.powf(level_db / 20.0)
    }
}

/// The equal-power side gains of one matrix record: the left side
/// carries `sin((1 - pan) * pi / 4)` of the gain, the right side
/// carries `sin((1 + pan) * pi / 4)` (the same sine at the
/// complementary angle).
fn packed_sides(level_db: f32, pan: f32) -> (f32, f32) {
    let gain = packed_gain(level_db);
    let quarter = std::f32::consts::FRAC_PI_4;
    (
        gain * ((1.0 - pan) * quarter).sin(),
        gain * ((1.0 + pan) * quarter).sin(),
    )
}

/// One solved send: a level in decibels and a pan in -1..1 (the
/// split-destination solve can return a pan outside that range,
/// exactly as the vendor reconcile stores it).
struct SolvedSend {
    level_db: f32,
    pan: f32,
}

/// The level and pan solved from two side gains: the level is the
/// doubled larger side, the balance is the side ratio signed toward
/// the larger side.  A non-positive larger side is off.
fn packed_solve_sides(side_a: f32, side_b: f32) -> SolvedSend {
    let (a, b) = (side_a * 2.0, side_b * 2.0);
    let larger = a.max(b);
    let pan = if larger <= 0.0 {
        0.0
    } else if a <= b {
        1.0 - a / b
    } else {
        b / a - 1.0
    };
    SolvedSend {
        level_db: if larger <= 0.0 {
            -300.0
        } else {
            20.0 * larger.log10()
        },
        pan,
    }
}

/// The solved sends of one linked UsbH19/Hm input pair, one entry per
/// output channel: the send the vendor pair solve stores into the
/// even source cell at that destination.
///
/// The solve is the vendor matrix-cache reconcile
/// (TOTALCONTROL-MIXER-STATE-SPEC §12.7).  Loop A averages a width
/// candidate over the linked destinations and replaces the stored
/// width when the average differs by more than 0.01.  Loop B solves
/// each destination from the two members' matrix records: at a
/// linked destination the cross sides enter (the even member's left
/// side and the odd member's right side when M/S processing is on;
/// with M/S off the sides divide by `1 + |width|`, and the second
/// side is the odd member's left side at a non-positive width); at
/// a split destination the raw gains enter (their sum and
/// difference with M/S on, four times the gains divided by
/// `1 + |width|` with M/S off and the sides swapped at a positive
/// width).  Absent records read at the class cache's initial
/// values: Hm level -65 dB and pan -1 (even) / +1 (odd), with an
/// absent even pan at a split destination reading both levels as
/// off; UsbH19 level 0 dB and pan 0.  The Hm width loop skips a
/// destination whose odd pan record is absent; the UsbH19 width
/// loop has no such guard.
fn packed_pair_solve(
    decoded: &DecodedDump,
    device: &Scene,
    even: usize,
    decoder: DumpDecoder,
) -> Vec<Option<SolvedSend>> {
    let odd = even + 1;
    let mut level_of: HashMap<(usize, usize), f32> = HashMap::new();
    let mut pan_of: HashMap<(usize, usize), f32> = HashMap::new();
    for record in &decoded.matrix {
        match record.half {
            totalcontrol_core::fireface::dump::MatrixHalf::Level => {
                level_of.insert((record.destination, record.source), record.scaled);
            }
            totalcontrol_core::fireface::dump::MatrixHalf::Pan => {
                pan_of.insert((record.destination, record.source), record.scaled);
            }
        }
    }
    let absent_level = match decoder {
        DumpDecoder::Hm => -65.0,
        _ => 0.0,
    };
    // A destination the dump never addressed carries no evidence.
    // Within an addressed destination a missing half reads at the
    // class cache's initial value.
    let sides = |destination: usize| -> Option<((f32, f32), (f32, f32), f32, f32)> {
        let addressed = level_of.contains_key(&(destination, even))
            || level_of.contains_key(&(destination, odd))
            || pan_of.contains_key(&(destination, even))
            || pan_of.contains_key(&(destination, odd));
        if !addressed {
            return None;
        }
        let level_even = level_of
            .get(&(destination, even))
            .copied()
            .unwrap_or(absent_level);
        let level_odd = level_of
            .get(&(destination, odd))
            .copied()
            .unwrap_or(absent_level);
        let (default_pan_even, default_pan_odd) = match decoder {
            DumpDecoder::Hm => (-1.0, 1.0),
            _ => (0.0, 0.0),
        };
        let pan_even = pan_of
            .get(&(destination, even))
            .copied()
            .unwrap_or(default_pan_even);
        let pan_odd = pan_of
            .get(&(destination, odd))
            .copied()
            .unwrap_or(default_pan_odd);
        Some((
            packed_sides(level_even, pan_even),
            packed_sides(level_odd, pan_odd),
            level_even,
            level_odd,
        ))
    };
    let destination_linked = |pair: usize| {
        device
            .settings
            .output_link
            .get(pair)
            .copied()
            .unwrap_or(true)
    };
    let stored_width = device
        .inputs
        .get(even)
        .map(|input| input.width)
        .unwrap_or(1.0);
    let ms_proc = device
        .inputs
        .get(even)
        .map(|input| input.ms_proc)
        .unwrap_or(false);
    // Loop A: the width candidates over the linked destinations.
    let output_count = device.outputs.len();
    let (mut width_sum, mut width_count) = (0.0f32, 0u32);
    for pair in 0..output_count / 2 {
        if !destination_linked(pair) {
            continue;
        }
        let Some(((left_even, right_even), (left_odd, right_odd), level_even, level_odd)) =
            sides(pair * 2)
        else {
            continue;
        };
        if level_even <= -65.0 && level_odd <= -65.0 {
            continue;
        }
        if decoder == DumpDecoder::Hm && pan_of.get(&(pair * 2, odd)).is_none() {
            continue;
        }
        let candidate = if ms_proc {
            if left_even <= right_even {
                if right_even <= 0.0 {
                    continue;
                }
                right_odd / right_even
            } else {
                if left_even <= 0.0 {
                    continue;
                }
                left_odd / left_even
            }
        } else {
            if left_even <= 0.0 || left_odd <= 0.0 || right_even <= 0.0 || right_odd <= 0.0 {
                continue;
            }
            if left_odd <= right_odd {
                let ratio = right_even / right_odd;
                (1.0 - ratio) / (ratio + 1.0)
            } else {
                let ratio = left_even / left_odd;
                (ratio - 1.0) / (ratio + 1.0)
            }
        };
        if (-1.0..=1.0).contains(&candidate) {
            width_sum += candidate;
            width_count += 1;
        }
    }
    let width = if width_count > 0 {
        let average = width_sum / width_count as f32;
        if (stored_width - average).abs() > 0.01 {
            average
        } else {
            stored_width
        }
    } else {
        stored_width
    };
    // Loop B: one solved send per output channel.
    let mut solved = Vec::with_capacity(output_count);
    for destination in 0..output_count {
        let pair = destination / 2;
        if destination % 2 == 0 && destination_linked(pair) {
            let Some(((left_even, _), (left_odd, right_odd), _, _)) = sides(destination) else {
                solved.push(None);
                continue;
            };
            solved.push(Some(if ms_proc {
                packed_solve_sides(left_even, right_odd)
            } else if width <= 0.0 {
                let divisor = 1.0 - width;
                packed_solve_sides(left_even / divisor, left_odd / divisor)
            } else {
                let divisor = 1.0 + width;
                packed_solve_sides(left_even / divisor, right_odd / divisor)
            }));
        } else if !destination_linked(pair) {
            let Some((_, _, mut level_even, mut level_odd)) = sides(destination) else {
                solved.push(None);
                continue;
            };
            if decoder == DumpDecoder::Hm && pan_of.get(&(destination, even)).is_none() {
                level_even = -65.0;
                level_odd = -65.0;
            }
            let gain_even = packed_gain(level_even);
            let gain_odd = packed_gain(level_odd);
            solved.push(Some(if ms_proc {
                packed_solve_sides(gain_even + gain_odd, gain_even - gain_odd)
            } else if width <= 0.0 {
                let scale = 4.0 / (1.0 - width);
                packed_solve_sides(gain_even * scale, gain_odd * scale)
            } else {
                let scale = 4.0 / (1.0 + width);
                packed_solve_sides(gain_odd * scale, gain_even * scale)
            }));
        } else {
            // The odd destination of a linked pair: the even
            // destination's solve already covers the pair.
            solved.push(solved[destination - 1].as_ref().map(|send| SolvedSend {
                level_db: send.level_db,
                pan: send.pan,
            }));
        }
    }
    solved
}

/// The linear volume of one slot in decibels.  A zero volume is off
/// and reads as -65 dB, the off encoding the packed reconcile adopts.
fn packed_level_db(volume: f32) -> f32 {
    if volume <= 0.0 {
        -65.0
    } else {
        20.0 * volume.log10()
    }
}

/// Append one source strip's packed send differences (per-pair slots
/// and, where the device scene carries them, odd-destination slots).
fn packed_send_differences(
    label: &str,
    base: &totalcontrol_core::InputChannel,
    device: &totalcontrol_core::InputChannel,
    out: &mut Vec<String>,
) {
    packed_strip_differences(
        label,
        &base.volumes,
        &base.pans,
        &base.odd_volumes,
        &base.odd_pans,
        &device.volumes,
        &device.pans,
        &device.odd_volumes,
        &device.odd_pans,
        out,
    );
}

// Playback strips carry the same send slots as input strips.
fn packed_strip_differences(
    label: &str,
    base_volumes: &[f32],
    base_pans: &[i8],
    base_odd_volumes: &[Option<f32>],
    base_odd_pans: &[Option<i8>],
    device_volumes: &[f32],
    device_pans: &[i8],
    device_odd_volumes: &[Option<f32>],
    device_odd_pans: &[Option<i8>],
    out: &mut Vec<String>,
) {
    // The vendor reconcile tolerances: 0.1 dB for level, 0.01 for pan.
    const LEVEL_TOLERANCE_DB: f32 = 0.1;
    const PAN_TOLERANCE: f32 = 0.01;
    let compare = |side: &str,
                   pair: usize,
                   base_level: f32,
                   device_level: f32,
                   base_pan: i8,
                   device_pan: i8,
                   out: &mut Vec<String>| {
        let base_db = packed_level_db(base_level);
        let device_db = packed_level_db(device_level);
        let level_differs = !((base_db >= 6.0 && device_db >= 6.0)
            || (base_db <= -65.0 && device_db <= -65.0))
            && (device_db - base_db).abs() > LEVEL_TOLERANCE_DB;
        let device_pan_f = f32::from(device_pan) / 100.0;
        let pan_differs = (-1.0..=1.0).contains(&device_pan_f)
            && (device_pan_f - f32::from(base_pan) / 100.0).abs() > PAN_TOLERANCE;
        if level_differs || pan_differs {
            out.push(format!(
                "{label} -> output pair {}{side}: device {:.1} dB / pan {:.2}, TotalControl {:.1} dB / pan {:.2}",
                pair + 1,
                device_db,
                device_pan_f,
                base_db,
                f32::from(base_pan) / 100.0,
            ));
        }
    };
    for pair in 0..device_volumes.len() {
        let Some(&base_volume) = base_volumes.get(pair) else {
            continue;
        };
        let base_pan = base_pans.get(pair).copied().unwrap_or(0);
        let device_pan = device_pans.get(pair).copied().unwrap_or(base_pan);
        compare("", pair, base_volume, device_volumes[pair], base_pan, device_pan, out);
        if let Some(Some(device_odd)) = device_odd_volumes.get(pair) {
            let base_odd = base_odd_volumes
                .get(pair)
                .copied()
                .flatten()
                .unwrap_or(base_volume);
            let base_odd_pan = base_odd_pans
                .get(pair)
                .copied()
                .flatten()
                .unwrap_or(base_pan);
            let device_odd_pan = device_odd_pans
                .get(pair)
                .copied()
                .flatten()
                .unwrap_or(device_pan);
            compare(
                " (odd)",
                pair,
                base_odd,
                *device_odd,
                base_odd_pan,
                device_odd_pan,
                out,
            );
        } else if let Some(Some(device_odd_pan)) = device_odd_pans.get(pair) {
            let base_odd_pan = base_odd_pans
                .get(pair)
                .copied()
                .flatten()
                .unwrap_or(base_pan);
            compare(
                " (odd)",
                pair,
                base_volumes[pair],
                device_volumes[pair],
                base_odd_pan,
                *device_odd_pan,
                out,
            );
        }
    }
}

/// Whether input `index` belongs to a linked pair in `settings`.
/// An unset pair entry reads as linked, the model's default.
fn input_pair_linked(settings: &totalcontrol_core::DeviceSettings, index: usize) -> bool {
    settings
        .input_pair_link
        .get(index / 2)
        .copied()
        .unwrap_or(true)
}

/// Merge the device scene's sends into the base scene (the mixer
/// group's adoption).  Channel fields keep the base values.  The
/// caller passes the solved packed device scene, so every source
/// adopts; playbacks always adopt.
fn merge_mixer_sends(base: &mut Scene, device: &Scene) {
    for (target, source) in base.inputs.iter_mut().zip(device.inputs.iter()) {
        target.volumes = source.volumes.clone();
        target.pans = source.pans.clone();
        target.odd_volumes = source.odd_volumes.clone();
        target.odd_pans = source.odd_pans.clone();
    }
    for (target, source) in base.playbacks.iter_mut().zip(device.playbacks.iter()) {
        target.volumes = source.volumes.clone();
        target.pans = source.pans.clone();
        target.odd_volumes = source.odd_volumes.clone();
        target.odd_pans = source.odd_pans.clone();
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
    fn a_stale_generation_answer_is_refused() {
        let slot = Slot::new();
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "key".into(),
            Vec::new(),
        ));
        let first = slot.current().expect("pending").generation;
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "key".into(),
            Vec::new(),
        ));
        let second = slot.current().expect("pending").generation;
        assert_ne!(first, second);
        assert!(slot.answer(Answer::AlwaysTotalControl, first).is_err());
        slot.answer(Answer::Device, second).expect("answer");
        assert_eq!(
            slot.wait_answer(std::time::Duration::from_millis(1)),
            Some(Answer::Device)
        );
    }

    #[test]
    fn an_answer_wakes_the_waiting_transition() {
        let slot = Slot::new();
        assert!(slot.answer(Answer::Device, 0).is_err());
        slot.publish(Pending::new(
            "Fireface UCX".into(),
            "unit".into(),
            "key".into(),
            Vec::new(),
        ));
        let generation = slot.current().expect("pending").generation;
        slot.answer(Answer::Device, generation).expect("answer");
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

    #[test]
    fn uc_comparison_adopts_device_settings_and_drained_gains() {
        let source = CoreBackend::new(MockDevice::open_uc().expect("mock"));
        let blob = source.persist_live_state();
        let saved_ref = source.device().settings().line_out_ref;
        let saved_pad = source.device().inputs()[2].pad;
        let device = ReadableState {
            from_word_dump: false,
            clock_source: "Optical".into(),
            line_out_ref: (saved_ref + 1) % 4,
            pad: [!saved_pad, false],
            input_gain: vec![(0, 30)],
            ..Default::default()
        };
        let mut comparison = SettingsComparison::new(ProfileId::UcPc, &blob, device).expect("comparison");
        // The drained gain is adopted at build: it is not a difference.
        assert_eq!(comparison.scene().inputs[0].gain, Some(30));
        let diffs = comparison.differences();
        let joined = diffs.join("\n");
        assert!(joined.contains("Line Out reference"), "{joined}");
        assert!(!joined.contains("Clock source"), "{joined}");
        assert!(!joined.contains("gain"), "{joined}");

        comparison.apply_device();
        assert_eq!(
            comparison.scene().settings.line_out_ref,
            (saved_ref + 1) % 4
        );
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_uc().expect("mock"));
        restored.load_live_state(&document).expect("load");
        assert_eq!(
            restored.device().settings().line_out_ref,
            (saved_ref + 1) % 4
        );
        assert_eq!(restored.device().inputs()[0].gain, Some(30));
        assert_eq!(restored.device().inputs()[2].pad, !saved_pad);
    }

    #[test]
    fn uc_comparison_without_differences_has_no_items() {
        let source = CoreBackend::new(MockDevice::open_uc().expect("mock"));
        let blob = source.persist_live_state();
        let device = source.device().readable_state();
        let comparison = SettingsComparison::new(ProfileId::UcPc, &blob, device).expect("comparison");
        assert!(comparison.differences().is_empty());
    }

    #[test]
    #[ignore = "needs a local TCS-state file in TOTALCONTROL_STATE_FILE"]
    fn a_local_state_loads_into_the_offline_model() {
        let path = std::env::var("TOTALCONTROL_STATE_FILE").expect("state file");
        let state = std::fs::read(path).expect("read state");
        let mut comparison =
            DumpComparison::new(ProfileId::UcxIf0, &state).expect("comparison");
        eprintln!(
            "input0 volumes {:?} pans {:?}",
            &comparison.base.inputs[0].volumes,
            &comparison.base.inputs[0].pans
        );
        let document = comparison.document().expect("document");
        assert!(document.starts_with(b"{"));
    }

    #[test]
    fn a_stale_opaque_link_does_not_report_a_startup_difference() {
        use crate::state_map::channel_key;

        let source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        let state = source.persist_live_state();
        let mut document: serde_json::Value =
            serde_json::from_slice(&state).expect("typed document");
        document["host"]["opaque"]
            .as_array_mut()
            .expect("opaque array")
            .push(serde_json::json!({
                "key": channel_key(2, 7, 0x0000, 0),
                "value": crate::record::f32_value(0.0),
            }));
        let state = serde_json::to_vec(&document).expect("encode");

        let mut words = HashMap::new();
        // The unit reports the Phones 7/8 pair linked.
        words.insert(0x1804, 1);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
        let items = comparison.channel_differences();
        assert!(
            !items.iter().any(|item| item.contains("Phones 7/8 link")),
            "a stale opaque link produced a false startup difference: {items:?}"
        );
    }

    #[test]
    fn the_effect_block_is_seeded_not_compared() {
        use crate::record::f32_value;
        use crate::serialize::block3_key;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.apply(&[(block3_key(0x002e), f32_value(300.0))]);
        let state = source.persist_live_state();

        let mut words = HashMap::new();
        words.insert(0x3c02, 200);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
        let items = comparison.channel_differences();
        assert!(
            !items.iter().any(|item| item.contains("Reverb")),
            "the effect block is seed-only: {items:?}"
        );
        assert_eq!(
            comparison.base.settings.reverb.as_ref().map(|r| r.pre_delay_ms),
            Some(200),
            "the base carries the device effect value under both answers"
        );
    }

    #[test]
    fn an_older_state_uses_the_device_effect_block_as_baseline() {
        let source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        let mut document: serde_json::Value =
            serde_json::from_slice(&source.persist_live_state()).expect("document");
        let fields = document["mixer"]["monitor"]["global"]["fields"]
            .as_object_mut()
            .expect("monitor fields");
        fields.retain(|key, _| {
            !key.starts_with("reverb_") && !key.starts_with("echo_")
        });
        // A document from before the effect fields were typed.
        document["defaults_version"] = serde_json::json!(1);
        let state = serde_json::to_vec(&document).expect("encode");

        let mut words = HashMap::new();
        words.insert(0x3c02, 200);
        words.insert(0x3c22, 25);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
        let items = comparison.channel_differences();
        assert!(
            !items.iter().any(|item| item.contains("Reverb")
                || item.contains("Echo")),
            "an older state invented an effect difference: {items:?}"
        );
    }

    #[test]
    fn a_current_version_state_keeps_its_effect_default() {
        let source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        let mut document: serde_json::Value =
            serde_json::from_slice(&source.persist_live_state()).expect("document");
        let fields = document["mixer"]["monitor"]["global"]["fields"]
            .as_object_mut()
            .expect("monitor fields");
        fields.retain(|key, _| {
            !key.starts_with("reverb_") && !key.starts_with("echo_")
        });
        let state = serde_json::to_vec(&document).expect("encode");

        let mut words = HashMap::new();
        words.insert(0x3c02, 200);
        let mut comparison =
            DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
                .expect("comparison");
        let items = comparison.channel_differences();
        assert!(
            !items.iter().any(|item| item.contains("Reverb")),
            "the effect block is seed-only: {items:?}"
        );
        assert_eq!(
            comparison.base.settings.reverb.as_ref().map(|r| r.pre_delay_ms),
            Some(200),
            "the absent field takes the device value silently: {items:?}"
        );
    }

    #[test]
    fn a_saved_gain_is_compared_with_the_decoded_dump() {
        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.device_mut().set_gain(0, 12).expect("set gain");
        let state = source.persist_live_state();
        let mut words = HashMap::new();
        // Device AN1 gain reads 0 dB; the saved state has 12 dB.
        words.insert(0x0007, 0);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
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
    fn a_linked_reference_level_choice_writes_both_members() {
        use totalcontrol_core::channel::InputLevel;

        let mut source = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        source.device_mut().set_input_pair_linked(2, true).unwrap();
        source
            .device_mut()
            .set_input_level(2, InputLevel::Plus4dBu)
            .unwrap();
        source
            .device_mut()
            .set_input_level(3, InputLevel::Plus4dBu)
            .unwrap();
        let state = source.persist_live_state();

        let mut words = HashMap::new();
        // AN3/4 is linked and the unit reports LoGain on both sides.
        words.insert(0x0202, 1);
        words.insert(0x0302, 1);
        words.insert(0x0208, InputLevel::LoGain.code());
        words.insert(0x0308, InputLevel::LoGain.code());

        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
        let items = comparison.channel_differences();
        assert_eq!(
            items
                .iter()
                .filter(|item| item.contains(" Level:"))
                .count(),
            1,
            "a linked pair has one visible level control: {items:?}"
        );
        assert!(items.iter().any(|item| item.contains("AN3 Level")), "{items:?}");

        // Keeping TCS-state writes the visible value to both device members.
        // The target starts with the unit's LoGain on both sides, so the
        // load must overwrite the hidden odd member as well as the even one.
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.device_mut().set_input_pair_linked(2, true).unwrap();
        restored
            .device_mut()
            .set_input_level(2, InputLevel::LoGain)
            .unwrap();
        restored
            .device_mut()
            .set_input_level(3, InputLevel::LoGain)
            .unwrap();
        restored.load_live_state(&document).expect("load");
        assert_eq!(
            restored.device().inputs()[2].level,
            Some(InputLevel::Plus4dBu)
        );
        assert_eq!(
            restored.device().inputs()[3].level,
            Some(InputLevel::Plus4dBu)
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
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &state, words)
            .expect("comparison");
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
    fn a_mixer_device_choice_adopts_the_unit_sends() {
        use crate::record::{decode_records, f32_value, value_f32};
        use crate::state_map::cell_key;
        use totalcontrol_core::fireface::protocol::ucx;

        let mut saved = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        saved
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("split the input pair");
        saved.apply(&[
            (cell_key(0, 2, 0, 0), f32_value(-6.0)),
            (cell_key(0, 2, 1, 0), f32_value(0.0)),
        ]);
        let saved = saved.persist_live_state();

        let mut words = HashMap::new();
        words.insert(0x12a0, ucx::fader_level(-180));
        words.insert(0x12a1, 0);
        let mut comparison = DumpComparison::new_with_dump(ProfileId::UcxIf0, &saved, words)
            .expect("comparison");
        let items = comparison.mixer_differences();
        assert!(
            items.iter().any(|item| item.contains("AN1 -> AN 1/2 send")),
            "{items:?}"
        );
        comparison.apply_mixer_device();
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_ucx().expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cell = decode_records(&restored.blob())
            .into_iter()
            .find(|(key, _)| *key == cell_key(0, 2, 0, 0))
            .map(|(_, value)| value_f32(&value));
        assert_eq!(
            cell,
            Some(-18.0),
            "the mixer choice must write the unit's send"
        );
    }

    fn packed_word(address: u16, value: u16) -> u32 {
        let mut word = (u32::from(address) << 16) | u32::from(value);
        if word.count_ones() % 2 == 0 {
            word |= 1 << 31;
        }
        word
    }

    #[test]
    fn a_packed_dump_led_sends_are_compared_and_adopted() {
        use totalcontrol_core::profile::StartupCapture;
        let profile = ProfileId::UcxIi;
        let StartupCapture::WordDump(spec) = profile.startup_capture() else {
            panic!("the UCX II profile carries a word dump");
        };
        let mut source =
            CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        // Use an unlinked source pair here so the direct law is the
        // one under test; the linked pair solve has its own case.
        source
            .device_mut()
            .set_input_pair_linked(0, false)
            .expect("unlink input pair 0");
        let state = source.persist_live_state();
        let scene = source.device().capture_scene();
        // One matrix cell: input 1 to output pair 1 at -6.0 dB, pan
        // +0.25.  Level and pan share the address and differ in the
        // value half bit, so only the raw stream carries both.
        let address = 0x2000;
        let stream = vec![
            packed_word(address, 0x7fc4),
            packed_word(address, 0x8000 | 25),
            packed_word(spec.completion_sentinel, 0x1204),
        ];
        let decoded = DecodedDump::decode_packed(
            spec.decoder,
            &stream,
            &spec,
            profile.tmfx_product(),
            scene.inputs.len(),
            scene.outputs.len(),
        );
        assert_eq!(decoded.matrix.len(), 2);
        let mut comparison =
            DumpComparison::new_with_decoded(profile, &state, decoded).expect("comparison");
        assert!(comparison.has_dump());
        assert!(
            comparison.channel_differences().is_empty(),
            "the packed channel group carries no differences"
        );
        let items = comparison.mixer_differences();
        assert!(
            items
                .iter()
                .any(|item| item.contains("Input 1 -> output pair 1")),
            "the packed send difference is reported: {items:?}"
        );
        comparison.apply_mixer_device();
        let adopted = 10f32.powf(-6.0 / 20.0);
        assert!(
            (comparison.base.inputs[0].volumes[0] - adopted).abs() < 0.001,
            "the adopted base carries the unit send: {:?}",
            comparison.base.inputs[0].volumes
        );
        assert_eq!(comparison.base.inputs[0].pans[0], 25);
        assert!(
            comparison.remaining().is_empty(),
            "the adopted state compares clean: {:?}",
            comparison.remaining()
        );
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cells: Vec<f32> = crate::record::decode_records(&restored.blob())
            .into_iter()
            .filter(|(key, _)| {
                key[0] == 0 && crate::state_map::cell_source_block(key).is_some()
            })
            .map(|(_, value)| crate::record::value_f32(&value))
            .collect();
        assert!(
            cells.iter().any(|level| (level + 6.0).abs() < 0.05),
            "the document carries the adopted -6 dB send; send cells: {cells:?}"
        );
    }

    fn linked_pair_dump(
        profile: ProfileId,
        state: &[u8],
        even_level: f32,
        odd_level: f32,
    ) -> DumpComparison {
        linked_pair_dump_odd(profile, state, even_level, odd_level, true)
    }

    fn linked_pair_dump_odd(
        profile: ProfileId,
        state: &[u8],
        even_level: f32,
        odd_level: f32,
        odd_present: bool,
    ) -> DumpComparison {
        use totalcontrol_core::fireface::dump::{MatrixHalf, MatrixRecord};
        let source = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        let scene = source.device().capture_scene();
        let decoder = match profile.startup_capture() {
            totalcontrol_core::profile::StartupCapture::WordDump(spec) => spec.decoder,
            _ => panic!("the profile carries a word dump"),
        };
        let record = |destination: usize, source: usize, half: MatrixHalf, scaled: f32| {
            MatrixRecord {
                destination,
                source,
                half,
                value: (scaled * 10.0) as i16,
                scaled,
            }
        };
        // One linked input pair (the mock default) to the linked
        // destination pair 0: the even member hard left, the odd
        // member hard right, so the pair solve reads both records.
        let decoded = DecodedDump {
            decoder,
            words: HashMap::from([(0x3cb6, 1)]),
            raw_stream: Vec::new(),
            records: Vec::new(),
            version: None,
            product: profile.tmfx_product(),
            input_count: scene.inputs.len(),
            output_count: scene.outputs.len(),
            complete: true,
            matrix: {
                let mut matrix = vec![
                    record(0, 0, MatrixHalf::Level, even_level),
                    record(0, 0, MatrixHalf::Pan, -1.0),
                ];
                if odd_present {
                    matrix.push(record(0, 1, MatrixHalf::Level, odd_level));
                    matrix.push(record(0, 1, MatrixHalf::Pan, 1.0));
                }
                matrix
            },
            matrix_overflow: false,
        };
        DumpComparison::new_with_decoded(profile, state, decoded).expect("comparison")
    }

    #[test]
    fn an_hm_dump_solves_a_linked_pair() {
        let profile = ProfileId::MadifaceXt;
        let source = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        let state = source.persist_live_state();
        // Both members at -12 dB, hard left/right: the cross sides are
        // equal, so the solve is -12 dB at pan 0 on both members.
        let mut comparison = linked_pair_dump(profile, &state, -12.0, -12.0);
        let items = comparison.mixer_differences();
        assert!(
            items.iter().any(|item| item.contains("Input 1 -> output pair 1")),
            "the solved send difference is reported once, at the even member: {items:?}"
        );
        assert!(
            !items.iter().any(|item| item.contains("Input 2 ->")),
            "the odd member of a solved pair reports no separate difference: {items:?}"
        );
        comparison.apply_mixer_device();
        let adopted = 10f32.powf(-12.0 / 20.0);
        for member in [&comparison.base.inputs[0], &comparison.base.inputs[1]] {
            assert!(
                (member.volumes[0] - adopted).abs() < 0.001,
                "both members carry the solved level: {:?}",
                member.volumes
            );
            assert_eq!(member.pans[0], 0, "both members carry the solved pan");
        }
        assert!(
            comparison.remaining().is_empty(),
            "the adopted state compares clean: {:?}",
            comparison.remaining()
        );
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cells: Vec<f32> = crate::record::decode_records(&restored.blob())
            .into_iter()
            .filter(|(key, _)| {
                key[0] == 0 && crate::state_map::cell_source_block(key).is_some()
            })
            .map(|(_, value)| crate::record::value_f32(&value))
            .collect();
        assert!(
            cells.iter().any(|level| (level + 12.0).abs() < 0.05),
            "the document carries the solved -12 dB send; send cells: {cells:?}"
        );
    }

    #[test]
    fn a_usbh19_dump_solves_a_linked_pair() {
        let profile = ProfileId::UcxIi;
        let source = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        let state = source.persist_live_state();
        // Even member 0 dB hard left, odd member at a quarter gain
        // (-12.0412 dB) hard right: the solved sides are 1.0 and 0.25
        // after doubling, so the solve is 0 dB at pan -0.75.
        let mut comparison = linked_pair_dump(profile, &state, 0.0, -12.0412);
        let items = comparison.mixer_differences();
        assert!(
            items.iter().any(|item| item.contains("Input 1 -> output pair 1")),
            "the solved send difference is reported: {items:?}"
        );
        comparison.apply_mixer_device();
        for member in [&comparison.base.inputs[0], &comparison.base.inputs[1]] {
            assert!(
                (member.volumes[0] - 1.0).abs() < 0.001,
                "both members carry the solved level: {:?}",
                member.volumes
            );
            assert_eq!(member.pans[0], -75, "both members carry the solved pan");
        }
        assert!(
            comparison.remaining().is_empty(),
            "the adopted state compares clean: {:?}",
            comparison.remaining()
        );
        let document = comparison.document().expect("document");
        let mut restored = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        restored.load_live_state(&document).expect("load");
        let cells: Vec<f32> = crate::record::decode_records(&restored.blob())
            .into_iter()
            .filter(|(key, _)| {
                key[0] == 0 && crate::state_map::cell_source_block(key).is_some()
            })
            .map(|(_, value)| crate::record::value_f32(&value))
            .collect();
        assert!(
            cells.iter().any(|level| level.abs() < 0.05),
            "the document carries the solved 0 dB send; send cells: {cells:?}"
        );
    }

    #[test]
    fn an_hm_dump_absent_odd_member_reads_off() {
        let profile = ProfileId::MadifaceXt;
        let source = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        let state = source.persist_live_state();
        // Only the even member's records are present (0 dB, hard
        // left).  The Hm cache reads the absent odd level as -65 dB
        // and the absent odd pan as +1: the odd sides are zero, so
        // the linked-destination solve is 0 dB at pan -1.
        let mut comparison = linked_pair_dump_odd(profile, &state, 0.0, 0.0, false);
        comparison.apply_mixer_device();
        for member in [&comparison.base.inputs[0], &comparison.base.inputs[1]] {
            assert!(
                (member.volumes[0] - 1.0).abs() < 0.001,
                "both members carry the solved level: {:?}",
                member.volumes
            );
            assert_eq!(member.pans[0], -100, "both members carry the solved pan");
        }
    }

    #[test]
    fn a_usbh19_dump_absent_odd_member_reads_zero() {
        let profile = ProfileId::UcxIi;
        let source = CoreBackend::new(MockDevice::open_for_profile(profile).expect("mock"));
        let state = source.persist_live_state();
        // Only the even member's records are present (0 dB, hard
        // left).  The UsbH19 cache is zero-initialised, so the
        // absent odd level reads 0 dB and the absent odd pan reads
        // 0: the odd right side is sin(pi/4), and the solve is
        // 0 dB at pan sin(pi/4) - 1.
        let mut comparison = linked_pair_dump_odd(profile, &state, 0.0, 0.0, false);
        comparison.apply_mixer_device();
        let expected_pan = ((std::f32::consts::FRAC_PI_4).sin() - 1.0) * 100.0;
        for member in [&comparison.base.inputs[0], &comparison.base.inputs[1]] {
            assert!(
                (member.volumes[0] - 1.0).abs() < 0.001,
                "both members carry the solved level: {:?}",
                member.volumes
            );
            assert!(
                (f32::from(member.pans[0]) - expected_pan).abs() < 1.0,
                "both members carry the solved pan {} (expected {expected_pan})",
                member.pans[0]
            );
        }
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
            DumpComparison::new(ProfileId::UcxIf0, &state).expect("comparison");
        // With no dump, both groups agree with the saved state.
        assert!(comparison.channel_differences().is_empty());
        assert!(comparison.mixer_differences().is_empty());
        let document = comparison.document().expect("document");
        assert!(document.starts_with(b"{"));
    }
}
