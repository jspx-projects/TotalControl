//! The device layer: the one place that owns the model and the meters.
//!
//! Every front-end reaches the device through this trait.  The first
//! implementation serves a captured blob; a later one wraps
//! `totalcontrol_core::RmeDevice`.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::meter;
use crate::record::{
    decode_records, encode_records, f32_value, value_f32, Key, Record, Value, SEQUENCE_KEY,
    SESSION_ID_KEY,
};
use crate::state_map::channel_key;

/// The other channel of a stereo pair for a channel link record.
///
/// A link write carries the property and the channel; the host writes both
/// channels of the pair, as TotalMix FX and the device do.  Without the
/// mirror the client keeps the pair linked even after an unlink write.
fn link_pair(key: Key) -> Option<Key> {
    let property = u16::from_le_bytes([key[0], key[1]]);
    if property != 0 {
        return None;
    }
    let element = u16::from_le_bytes([key[2], key[3]]);
    let block = ((element >> 12) & 0x7) as u8;
    if block > 2 {
        return None;
    }
    let channel = ((element >> 4) & 0xff) as u8;
    let other = if channel % 2 == 0 {
        channel.saturating_add(1)
    } else {
        channel.saturating_sub(1)
    };
    Some(channel_key(block, other, 0, 0))
}

/// The device behind the server.
pub trait Backend: Send {
    /// The complete state, as one blob of records.
    fn blob(&self) -> Vec<u8>;

    /// Recompute derived rows from the current working cells
    /// before a snapshot is served.  Seeding runs before the
    /// device dump lands, so derived rows can hold seed
    /// fallbacks until the first poll recomputes them; a client
    /// that connects before any poll (no TM heartbeat yet) must
    /// still receive the derived values.
    fn refresh_derived(&mut self) {}

    /// Whether the unit speaks the current (15-name) reverb
    /// generation. See
    /// `totalcontrol_core::presets::reverb_fifteen_name_generation`.
    fn reverb_fifteen_name(&self) -> bool {
        true
    }

    /// The served unit's firmware version word, when the
    /// backend's device reports one. Global OSC feedback gates
    /// read their capability mask at this word; an unreported
    /// word resolves above every threshold, as in
    /// `totalcontrol_core::profile::ProfileId::capability_mask`.
    fn firmware_version(&self) -> Option<u32> {
        None
    }

    /// Seed model levels from the pre-connect dump (output fader
    /// levels, input gains) before a saved-state load.  The dump is
    /// the ground truth at connect for fields the load does not
    /// carry.  The load then establishes the chosen state over the
    /// seeded model; seeding after the load would overwrite the
    /// chosen levels with pre-write dump values.
    fn reseed_dump_volumes(&mut self) {}

    /// The state for one `?t=all` fetch, with that fetch's session id.
    ///
    /// The block-5 subcommand 0 record carries the state-session id; its low
    /// 16 bits are the UDP nonce.  The id belongs to the fetch, not to the
    /// model, so the HTTP handler substitutes it without touching the model.
    fn blob_with_session_id(&self, session_id: u32) -> Vec<u8> {
        let mut blob = self.blob();
        set_session_id(&mut blob, session_id);
        blob
    }

    /// Whether the backend still holds a live device handle.
    ///
    /// A record backend has no device handle and stays present.  A device
    /// backend reports the transport's handle state.
    fn device_present(&self) -> bool {
        true
    }

    /// Set the ResetBalPan host preference.
    ///
    /// The preference is host state, not a Remote record.  The differential
    /// harness sets it on the model endpoint to match the reference host.
    fn set_reset_balance_pan(&mut self, _on: bool) {}

    /// Set the LinkRev host preference (FX-send follow on a
    /// Main-display recompute).  The preference is host state, not a
    /// Remote record.
    fn set_link_rev(&mut self, _on: bool) {}

    /// Set the LinkRevMain host preference (FX-send follow on a
    /// Main-row write).  The preference is host state, not a Remote
    /// record.
    fn set_link_rev_main(&mut self, _on: bool) {}

    /// Wait until every queued control write has reached the device.
    ///
    /// A backend with an asynchronous writer reports when the device holds
    /// the state the model already serves.
    fn flush_writes(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// The state to persist, including host-only state that is not served to
    /// a client.  Defaults to the served blob.
    fn persist(&self) -> Vec<u8> {
        self.blob()
    }

    /// The durable live-state document.
    ///
    /// The default keeps the record blob.  A backend with a typed model
    /// overrides this and accepts both the typed document and the legacy blob
    /// through [`Self::load_live_state`].
    fn persist_live_state(&self) -> Vec<u8> {
        self.persist()
    }

    /// A cheap counter that changes when the durable state changes.
    ///
    /// The state saver reads this before it takes a snapshot.  `None` means
    /// the backend cannot count changes, so the saver snapshots it on every
    /// check.
    fn live_state_generation(&self) -> Option<u64> {
        None
    }

    /// Snapshot the durable live state for off-lock encoding.
    ///
    /// The default encodes immediately.  A typed backend returns an owned
    /// snapshot so the JSON encoding can run after the backend lock is
    /// released.
    fn live_state_snapshot(&self) -> crate::live_state::Snapshot {
        crate::live_state::Snapshot::Bytes(self.persist_live_state())
    }

    /// Load a durable live-state document.
    ///
    /// The default reads the legacy record blob.
    fn load_live_state(&mut self, data: &[u8]) -> Result<Vec<Record>, String> {
        Ok(self.load_state(&decode_records(data)))
    }

    /// Load a typed document with a unit snapshot for fields introduced
    /// after the document version.  A backend without that distinction
    /// ignores the seed.
    fn load_live_state_seeded(
        &mut self,
        data: &[u8],
        seed: Option<&crate::mixer_model::MixerState>,
    ) -> Result<Vec<Record>, String> {
        let _ = seed;
        self.load_live_state(data)
    }

    /// The first record a load could not apply, if any.
    ///
    /// A caller checks this after `load_live_state` and must not save or serve
    /// the load as clean when it is set.
    fn load_failure(&self) -> Option<Key> {
        None
    }

    /// Apply a scene and report how far it reached.
    ///
    /// A backend without a typed scene path rejects the request.
    fn apply_scene(
        &mut self,
        _data: &[u8],
    ) -> Result<crate::core_backend::SceneApplyReport, String> {
        Err("scene apply is not supported by this backend".to_string())
    }

    /// Set one monitor path level through the assigned output pair.
    fn set_monitor_level(
        &mut self,
        _path: crate::mixer_model::PathId,
        _db: f32,
    ) -> crate::mixer_model::WriteOutcome {
        crate::mixer_model::WriteOutcome::Rejected
    }

    /// Set one monitor path mute through the assigned output pair.
    fn set_monitor_mute(
        &mut self,
        _path: crate::mixer_model::PathId,
        _on: bool,
    ) -> crate::mixer_model::WriteOutcome {
        crate::mixer_model::WriteOutcome::Rejected
    }

    /// Open a gesture (or one-shot change) for journal grouping.
    /// Called under the backend lock immediately before the batch it
    /// describes applies.  `origin` distinguishes concurrent sessions.
    fn journal_begin(&mut self, _origin: u64, _gesture: Option<u64>) {}

    /// Open the journal time window for one set from a surface without
    /// gesture identifiers (Remote, OSC, MIDI). Sets inside the window
    /// coalesce into one journal entry, matching TotalMix's 400 ms
    /// undo grouping. Called under the backend lock immediately before
    /// the set applies.
    fn journal_begin_windowed(&mut self) {}

    /// Close any open gesture (timeout or session close).
    fn journal_close_gesture(&mut self) {}

    /// Seed the undo stack with the pre-choice startup document.
    ///
    /// The startup load's own journal entry snapshots the fresh backend,
    /// so an unseeded first undo would restore factory state instead of
    /// the saved TCS-state the mismatch choice was made against. The
    /// seed replaces that top entry: one undo after an adoption returns
    /// to the pre-choice document, and redo replays the adoption.
    fn journal_seed_startup(&mut self, _document: &[u8]) {}

    /// Seed the undo stack with several startup documents, oldest first.
    ///
    /// The UCX dialog answers two groups in sequence. Each answer is its
    /// own undo step: the first undo reverts the mixer answer, the next
    /// reverts the channel answer. The default seeds only the first
    /// document, as `journal_seed_startup` does.
    fn journal_seed_startup_groups(&mut self, documents: &[&[u8]]) {
        if let Some(first) = documents.first() {
            self.journal_seed_startup(first);
        }
    }

    /// Undo the newest journal entry.  Returns the records the restore
    /// changed, for journal fan-out to clients.
    fn undo_journal(&mut self) -> Result<Vec<Record>, String> {
        Err("undo is not supported by this backend".into())
    }

    /// Redo the newest undone entry.
    fn redo_journal(&mut self) -> Result<Vec<Record>, String> {
        Err("redo is not supported by this backend".into())
    }

    /// The number of entries available to undo and to redo. A client
    /// dims its Undo/Redo controls on these depths. A backend without a
    /// journal reports zero in both directions.
    fn journal_depths(&self) -> (usize, usize) {
        (0, 0)
    }

    /// Replace one group's membership.  Members are (family, mono index)
    /// with family 0 input, 1 playback, 2 output.  `dest` is the wire
    /// destination row added source members' bits are written to
    /// (None = backend's current submix destination).  Returns changed
    /// records.
    fn group_set_members(
        &mut self,
        _kind: &str,
        _slot: u8,
        _members: &[(u8, u16)],
        _dest: Option<usize>,
        _all_destinations: bool,
    ) -> Result<Vec<Record>, String> {
        Err("group membership is not supported by this backend".into())
    }

    /// Store the Control Room Recall amount without recalling; the
    /// returned records are the served-state diff.
    fn set_recall_amount(&mut self, _db: f32) -> Result<Vec<Record>, String> {
        Err("recall amount is not supported by this backend".into())
    }

    /// Replace the free (shift-click) fader group membership and gate;
    /// members are (family, mono index, wire dest or -1 for the
    /// backend's current submix dest).  The returned records are the
    /// served-state diff.
    fn set_global_fader_group(
        &mut self,
        _members: &[(u8, u16, i32)],
        _on: bool,
        _dest: Option<usize>,
    ) -> Result<Vec<Record>, String> {
        Err("global fader group is not supported by this backend".into())
    }

    /// Store one layout slot from an explicit hidden-channel list
    /// (family, index pairs); the returned records are the diff.
    fn layout_store_with_hide(
        &mut self,
        _slot: u8,
        _hidden: &[(u8, u16)],
    ) -> Result<Vec<Record>, String> {
        Err("layout store is not supported by this backend".into())
    }

    /// Set one channel's trim (changes no record by itself on some
    /// channels; the returned records are the served-state diff).
    fn set_trim_value(
        &mut self,
        _block: u8,
        _index: usize,
        _db: f32,
    ) -> Result<Vec<Record>, String> {
        Err("trim is not supported by this backend".into())
    }

    /// The host-only channel trims that differ from zero, as
    /// (block, internal channel index, dB). Trim has no wire property;
    /// it travels to TC GUIs on the status plane.
    fn channel_trims(&self) -> Vec<(u8, usize, f32)> {
        Vec::new()
    }

    /// The remembered preset-menu selections, as
    /// (family, sub, block, channel, zero-based slot). Sub 0 is the
    /// Recall list, sub 1 the Factory list. TCS-state: recorded when
    /// a preset action applies, served to every GUI on the status
    /// plane so the reopened list highlights the same pick.
    fn preset_selected(&self) -> Vec<(u8, u8, u8, usize, usize)> {
        Vec::new()
    }

    /// Forget one channel's remembered selections in one preset
    /// family (a preset Reset). The default keeps nothing to forget.
    fn clear_preset_selection(&mut self, _family: u8, _block: u8, _channel: usize) {}

    /// The per-channel controller-visibility masks as
    /// (block, channel, mask) entries — block 0 input, 1 playback,
    /// 2 output — or `None` while no GUI has published a document.
    /// TCS-state: a linked GUI adopts the list on the status plane
    /// and edits publish back through the settings plane.
    fn channel_visibility(&self) -> Option<Vec<(u8, usize, u16)>> {
        None
    }

    /// Replace the visibility document with `entries`. The default
    /// keeps nothing.
    fn set_channel_visibility(&mut self, _entries: &[(u8, usize, u16)]) {}

    /// The current surface window of every running TCS-side surface
    /// instance, as (instance key, window channels). Runtime state
    /// only: never persisted. Served on the status plane so a GUI
    /// paints the remote tint for windows TCS runs (§9.1).
    fn surface_windows(&self) -> Vec<(String, Vec<totalcontrol_core::ChannelId>)> {
        Vec::new()
    }

    /// Publish one instance's current window (`None` clears it: the
    /// instance stopped or went offline). The default keeps nothing.
    fn set_surface_window(
        &mut self,
        _key: &str,
        _window: Option<Vec<totalcontrol_core::ChannelId>>,
    ) {
    }

    /// The channels the served main hide state (`0x0030`) marks
    /// hidden. TCS controller instances filter their lists by it;
    /// a GUI filters by its own collapsed presentation instead.
    fn main_hidden_channels(&self) -> Vec<totalcontrol_core::ChannelId> {
        Vec::new()
    }

    /// Set the snapshot load flags for the next recall only:
    /// (Load Record/Play with Snapshot, Load Groups with Snapshot,
    /// Load Room EQs with Snapshot, Do not load level 0..3).
    /// These are per-recall parameters from the calling GUI, never
    /// persisted state. Record/Play and Groups default off, Room EQ
    /// defaults on, Do not load defaults off, as in the RME host.
    fn set_snapshot_recall_flags(
        &mut self,
        _load_rec_play_with_snapshot: bool,
        _load_groups_with_snapshot: bool,
        _load_room_eq_with_snapshot: bool,
        _do_not_load: u8,
    ) {
    }

    /// Virtual 5.1 surround sink request.
    fn surround_51(&self) -> bool {
        false
    }

    fn set_surround_51(&mut self, _on: bool) {}

    /// Group link flags per slot: (mute, solo, fader) linked.
    fn group_flags(&self) -> [(bool, bool, bool); 4] {
        [(false, false, false); 4]
    }

    /// The current snapshot slot (1-based), 0 when none is current.
    fn active_snapshot(&self) -> u8 {
        0
    }

    /// Whether the current mixer differs from the current snapshot
    /// slot under the default recall scope.  False when no slot is
    /// current or the current slot is empty.
    fn snapshot_dirty(&self) -> bool {
        false
    }

    /// Which layout slots hold a stored layout.  Slot presence on the
    /// server, not the served membership mask: a stored layout that
    /// hides no channel sets no mask bit, so the mask alone cannot
    /// tell a stored slot from an empty one.
    fn layout_occupied(&self) -> [bool; 6] {
        [false; 6]
    }

    /// The layout slot last recalled (1-based), 0 when no layout has
    /// been recalled this session.  Echoed on the status plane so a
    /// GUI's pending recall adopts only the hide set of the slot it
    /// asked for, never an earlier recall's set that lands late.
    fn active_layout(&self) -> u8 {
        0
    }

    /// The records that clear PFL on every channel that has it on.
    /// One master transition: the caller applies them as one batch,
    /// so the cancel is one journal entry for every client.
    fn pfl_cancel_records(&self) -> Vec<Record> {
        Vec::new()
    }

    /// Apply records and return the ones that actually changed, plus
    /// the served value of any written key whose served value differs
    /// from what was requested — a law that substituted the value or
    /// rejected the write leaves no diff record, and the writing
    /// client needs the served value to reconcile its provisional
    /// state. The added records are not state changes.
    fn apply(&mut self, records: &[Record]) -> Vec<Record>;

    /// Load a saved state into the model and return the records that
    /// changed.
    ///
    /// A saved state stores the *result* of Control Room actions (the
    /// monitor fader carries its restored level).  Replaying the actions
    /// would move the fader again, so a load keeps the level records and
    /// skips the actions that write a level.
    fn load_state(&mut self, records: &[Record]) -> Vec<Record> {
        self.apply(records)
    }

    /// Write the model's complete mixer to the device after a saved state
    /// has been loaded.  A device with a readable state writes nothing.
    /// Replay the whole primary cell store through the live write plan.
    ///
    /// A caller that adopts or writes a saved state checks the outcome; an
    /// unacknowledged write must not be compared as if it had landed.
    fn write_full_mixer(&mut self) -> crate::mixer_model::WriteOutcome {
        crate::mixer_model::WriteOutcome::Acked
    }

    /// Map a key the client sends onto the state key of the same parameter.
    ///
    /// The output fader is the one parameter whose client key differs from
    /// the state key; everything else is the identity.
    fn resolve(&self, key: Key) -> Key {
        key
    }

    /// Apply a client write, resolving each key first.
    fn apply_client(&mut self, records: &[Record]) -> Vec<Record> {
        let resolved: Vec<Record> = records
            .iter()
            .map(|(key, value)| (self.resolve(*key), *value))
            .collect();
        self.apply(&resolved)
    }

    /// The current meter words, one per slot.
    fn meters(&mut self) -> [u32; meter::SLOTS];

    /// The current meter words from the device's post-effects taps,
    /// same layout as [`Self::meters`] (playback unchanged).  `None`
    /// when the backend has no post-effects tap.
    fn meters_post_fx(&mut self) -> Option<[u32; meter::SLOTS]> {
        None
    }

    /// Records that changed on the device since the previous poll.
    ///
    /// Device-originated changes (the front panel, another controller) do
    /// not pass through [`Self::apply`], so the server asks for them and
    /// pushes a Remote delta.
    fn poll_changes(&mut self) -> Vec<Record> {
        Vec::new()
    }

    /// Request and collect the unit's pre-connect state, before any write.
    ///
    /// A backend without a requested state readback returns `None`.
    /// Capture the unit's pre-connect state.
    ///
    /// The pair is `(dump, complete)`.  `complete` is false when the dump
    /// ended on its timeout with a partial word set; a partial dump is never
    /// a comparison source.  The dump is the class-decoded capture: the
    /// packed classes carry their raw stream and matrix records, which a
    /// word map has already collapsed.
    fn capture_pre_connect(
        &mut self,
    ) -> Result<Option<(totalcontrol_core::fireface::DecodedDump, bool)>, String> {
        Ok(None)
    }

    /// Capture the unit's readable UC device settings (options word and
    /// switches/references) before any write. `None` when the backend
    /// has no such readback. A failed or short read is an error; callers
    /// must not compare from partial settings.
    fn capture_device_settings(
        &mut self,
    ) -> Result<Option<totalcontrol_core::fireface::device::ReadableState>, String> {
        Ok(None)
    }

    /// The device facts and audio settings the daemon's settings dialogs
    /// show.  `None` when the backend has no device behind it.
    fn audio_snapshot(&self) -> Option<serde_json::Value> {
        None
    }

    /// Apply one audio settings change and return the refreshed snapshot.
    /// A refused write leaves the device and the snapshot unchanged.
    fn apply_audio(
        &mut self,
        _change: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        Err("this backend has no device settings".into())
    }

    /// The available submixes for user-rights assignment: stored pair
    /// index and factory pair name, in TC display order.  Empty when
    /// the backend carries no served unit.
    fn submix_names(&self) -> Vec<(u32, String)> {
        Vec::new()
    }

    /// The profile of the served unit, when the backend carries one.
    /// TCS derives the ARC menu definition from it (CLIENT-SPEC §9.1).
    fn arc_profile_id(&self) -> Option<totalcontrol_core::profile::ProfileId> {
        None
    }

    /// The served unit's generation byte for capability gating.
    fn arc_generation(&self) -> u8 {
        0xff
    }

    /// Install the stored ARC assignments into the device executor.
    fn set_arc_assignments(&mut self, _config: &totalcontrol_core::program_keys::ProgramKeysConfig) {}
}

/// Put one fetch's state-session id into the block-5 subcommand 0 record.
///
/// The record is part of the served blob; the value is a binary32, small
/// enough to stay exact.  When the blob has no such record, append it.
pub fn set_session_id(blob: &mut Vec<u8>, session_id: u32) {
    for offset in (0..blob.len().saturating_sub(7)).step_by(8) {
        if blob[offset..offset + 4] == SESSION_ID_KEY {
            blob[offset + 4..offset + 8]
                .copy_from_slice(&f32_value(session_id as f32));
            return;
        }
    }
    blob.extend_from_slice(&SESSION_ID_KEY);
    blob.extend_from_slice(&f32_value(session_id as f32));
}

/// A backend that keeps the state in memory and serves what it is given.
///
/// It exists so the protocol can be exercised end to end before the device
/// layer is wired in, and it is the fixture for the tests.
pub struct BlobBackend {
    records: BTreeMap<Key, Value>,
    /// The state sequence of this server run.  A new run starts a new
    /// generation so a restarted server is a new UDP session to the client.
    sequence: u32,
    /// The captured blob in its original record order.  The Remote client
    /// builds its channel list from the order of the records, so a re-sorted
    /// blob leaves it with a broken layout.  The order is kept until a record
    /// changes; after that the model is re-encoded in key order.
    raw: Option<Vec<u8>>,
}

/// A fresh state sequence for this server run.
///
/// The client uses the low 16 bits as the UDP session nonce.  A restart with
/// the same captured blob must still produce a new nonce, otherwise the
/// client keeps the old session and never re-handshakes.
fn startup_sequence(base: u32) -> u32 {
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u32;
    base.wrapping_add(1 + (tick & 0xffff))
}

impl BlobBackend {
    /// An empty model.
    pub fn empty() -> Self {
        Self {
            records: BTreeMap::new(),
            sequence: 0,
            raw: None,
        }
    }

    /// Load a state blob from disk.
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut raw = std::fs::read(path)?;
        let decoded = decode_records(&raw);
        let mut records = BTreeMap::new();
        for (key, value) in &decoded {
            records.insert(*key, *value);
        }
        // A captured blob carries the old combined record at subcommand 0.
        // The live format keeps the state sequence at subcommand 9 and gives
        // subcommand 0 to the per-fetch session id.
        let has_sequence = records.contains_key(&SEQUENCE_KEY);
        let base = if has_sequence {
            records.get(&SEQUENCE_KEY)
        } else {
            records.get(&SESSION_ID_KEY)
        }
        .map(value_f32)
        .unwrap_or(0.0) as u32;
        let sequence = startup_sequence(base);
        records.insert(SEQUENCE_KEY, f32_value(sequence as f32));
        records.insert(SESSION_ID_KEY, f32_value(0.0));

        // Rebuild the raw blob in its original record order.  Replacing the
        // old combined record in place keeps the channel order the client
        // builds its layout from.
        let mut migrated = Vec::with_capacity(raw.len() + 8);
        let mut wrote_sequence = false;
        for (key, value) in decoded {
            if key == SEQUENCE_KEY {
                migrated.extend_from_slice(&SEQUENCE_KEY);
                migrated.extend_from_slice(&f32_value(sequence as f32));
                wrote_sequence = true;
            } else if key == SESSION_ID_KEY && !has_sequence {
                migrated.extend_from_slice(&SEQUENCE_KEY);
                migrated.extend_from_slice(&f32_value(sequence as f32));
                wrote_sequence = true;
            } else {
                migrated.extend_from_slice(&key);
                migrated.extend_from_slice(&value);
            }
        }
        if !wrote_sequence {
            migrated.extend_from_slice(&SEQUENCE_KEY);
            migrated.extend_from_slice(&f32_value(sequence as f32));
        }
        set_session_id(&mut migrated, 0);
        raw = migrated;
        Ok(Self {
            records,
            sequence,
            raw: Some(raw),
        })
    }

    /// The number of records held.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the model holds no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

impl Backend for BlobBackend {
    fn blob(&self) -> Vec<u8> {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let records: Vec<Record> = self
            .records
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect();
        encode_records(&records)
    }

    fn apply(&mut self, records: &[Record]) -> Vec<Record> {
        let mut changed = Vec::new();
        for (key, value) in records {
            let mut keys = vec![*key];
            if let Some(other) = link_pair(*key) {
                keys.push(other);
            }
            for key in keys {
                match self.records.get(&key) {
                    Some(current) if current == value => {}
                    _ => {
                        self.records.insert(key, *value);
                        changed.push((key, *value));
                    }
                }
            }
        }
        if !changed.is_empty() {
            self.raw = None;
        }
        if !changed.is_empty() && self.records.contains_key(&SEQUENCE_KEY) {
            self.sequence = self.sequence.wrapping_add(1);
            self.records
                .insert(SEQUENCE_KEY, f32_value(self.sequence as f32));
        }
        changed
    }

    /// The client sends the output fader as `00 <channel + 2> <channel> 42`
    /// or `c2`; the state key of the same fader is `00 00 <channel> 42` or
    /// `c2`.  Match on the channel and let the group byte follow the record
    /// that exists.
    fn resolve(&self, key: Key) -> Key {
        if key[0] == 0 && key[1] != 0 && !self.records.contains_key(&key) {
            for kind in [0x42u8, 0xc2] {
                let candidate = [0, 0, key[2], kind];
                if self.records.contains_key(&candidate) {
                    return candidate;
                }
            }
        }
        key
    }

    fn meters(&mut self) -> [u32; meter::SLOTS] {
        [0; meter::SLOTS]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::f32_value;

    fn backend() -> BlobBackend {
        let mut backend = BlobBackend::empty();
        backend.apply(&[
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
            ([0x21, 0, 0, 0x30], f32_value(7.0)),
        ]);
        backend
    }

    #[test]
    fn apply_reports_only_real_changes() {
        let mut backend = backend();
        let changed = backend.apply(&[
            ([0x11, 0, 0, 0xb0], f32_value(3.0)),
            ([0x11, 0, 0, 0xb0], f32_value(4.0)),
        ]);
        assert_eq!(changed, vec![([0x11, 0, 0, 0xb0], f32_value(4.0))]);
    }

    #[test]
    fn blob_holds_every_record_in_key_order() {
        let backend = backend();
        let blob = backend.blob();
        assert_eq!(blob.len(), 16);
        let records = decode_records(&blob);
        assert_eq!(records[0].0, [0x11, 0, 0, 0xb0]);
        assert_eq!(records[1].0, [0x21, 0, 0, 0x30]);
    }

    #[test]
    fn a_new_key_is_added() {
        let mut backend = backend();
        let changed = backend.apply(&[([0x12, 0, 0, 0xb0], f32_value(5.0))]);
        assert_eq!(changed.len(), 1);
        assert_eq!(backend.len(), 3);
    }

    #[test]
    fn the_client_fader_key_maps_onto_the_state_key() {
        let mut backend = backend();
        backend.apply(&[([0, 0, 8, 0x42], f32_value(-6.0))]);
        // The client sends channel 8 as `00 0a 08 42`.
        let changed = backend.apply_client(&[([0, 0x0a, 8, 0x42], f32_value(-7.0))]);
        assert_eq!(changed, vec![([0, 0, 8, 0x42], f32_value(-7.0))]);
    }

    #[test]
    fn a_client_key_without_a_record_stays_as_it_is() {
        let backend = backend();
        let key = [0, 0x0a, 8, 0x42];
        assert_eq!(backend.resolve(key), key);
    }

    #[test]
    fn a_change_bumps_the_state_sequence() {
        let mut backend = BlobBackend::empty();
        backend.apply(&[(SEQUENCE_KEY, f32_value(5.0))]);
        let before = backend.sequence;
        backend.apply(&[([0x11, 0, 0, 0xb0], f32_value(1.0))]);
        assert_eq!(backend.sequence, before.wrapping_add(1));
    }

    #[test]
    fn each_state_fetch_gets_its_own_session_id_and_keeps_the_sequence() {
        let mut backend = BlobBackend::empty();
        backend.apply(&[([0x11, 0, 0, 0xb0], f32_value(3.0))]);
        backend.apply(&[(SEQUENCE_KEY, f32_value(41.0))]);
        let sequence = backend.sequence;

        let first = decode_records(&backend.blob_with_session_id(7));
        let second = decode_records(&backend.blob_with_session_id(8));
        let value = |records: &[Record], key: Key| {
            records
                .iter()
                .find(|(candidate, _)| *candidate == key)
                .map(|(_, value)| value_f32(value))
        };
        assert_eq!(value(&first, SESSION_ID_KEY), Some(7.0));
        assert_eq!(value(&second, SESSION_ID_KEY), Some(8.0));
        assert_eq!(value(&first, SEQUENCE_KEY), Some(sequence as f32));
        assert_eq!(value(&second, SEQUENCE_KEY), Some(sequence as f32));
    }

    #[test]
    fn a_link_write_reaches_both_channels() {
        let left = channel_key(2, 8, 0, 0);
        let right = channel_key(2, 9, 0, 0);
        assert_eq!(left, [0, 0, 0x80, 0xa0]);
        assert_eq!(right, [0, 0, 0x90, 0x20]);
        let mut backend = BlobBackend::empty();
        backend.apply(&[(left, f32_value(1.0)), (right, f32_value(1.0))]);
        let changed = backend.apply(&[(left, f32_value(0.0))]);
        assert!(changed.contains(&(left, f32_value(0.0))));
        assert!(changed.contains(&(right, f32_value(0.0))));
    }
}
