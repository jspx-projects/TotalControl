//! Remote session pools, nonce keys and the shared change log.
//!
//! The host creates a Remote connection from the HTTP `?t=all` response:
//! one of ten state sessions, then one of thirty UDP session entries keyed by
//! client IPv4 address and nonce.  A UDP frame is accepted only when its key
//! matches a live entry.  The model is shared; the delta baseline and the
//! change-log cursor are per entry.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use log::warn;

use crate::record::{Key, Record, Value};
use crate::tcs_settings::Rights;

/// State sessions per device.
pub const STATE_SESSION_MAX: usize = 10;
/// UDP session entries per process.
pub const UDP_ENTRY_MAX: usize = 30;
/// A full-state fetch that sends no heartbeat keeps its state session for
/// 750 server ticks.
pub const STATE_SESSION_TICKS: u32 = 750;
/// A live heartbeat refreshes the state session countdown to 250 ticks.
pub const STATE_SESSION_LIVE_TICKS: u32 = 250;
/// A UDP entry is removed after 20 housekeeping ticks without a sent frame.
pub const UDP_ENTRY_TICKS: u32 = 20;
/// The host keeps 4096 changed-record descriptors.
pub const CHANGE_LOG_MAX: usize = 4096;
/// The server tick period; the housekeeping count runs every fifth tick.
pub const SERVER_TICK: std::time::Duration = std::time::Duration::from_millis(20);

/// How long a state fetch waits for the apply barrier before it reads the
/// model anyway.
///
/// The bound exists so a stopped worker cannot hold an HTTP request forever.
/// A worker that stopped completing jobs also stopped changing the model, so
/// the snapshot and the change-log cursor still agree.
const APPLY_BARRIER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct BarrierCounts {
    /// Sets the receive path accepted for the apply worker.
    accepted: u64,
    /// Accepted sets whose records are in the shared change log.
    logged: u64,
}

/// The apply barrier a full-state fetch uses to read a consistent model.
///
/// The receive path counts every set it accepts. The receive loop counts the
/// set again once its applied records are in the change log. A fetch reads
/// the accepted count, waits for the logged count to reach it, and only then
/// allocates its state session and takes the model snapshot. The session
/// cursor therefore starts after every record the snapshot already holds.
pub struct ApplyBarrier {
    counts: Mutex<BarrierCounts>,
    logged: Condvar,
}

impl Default for ApplyBarrier {
    fn default() -> Self {
        Self::new()
    }
}

impl ApplyBarrier {
    pub fn new() -> Self {
        Self {
            counts: Mutex::new(BarrierCounts::default()),
            logged: Condvar::new(),
        }
    }

    /// Count a set the receive path accepted for the apply worker.
    pub fn accept(&self) {
        if let Ok(mut counts) = self.counts.lock() {
            counts.accepted = counts.accepted.saturating_add(1);
        }
    }

    /// Count a set whose applied records are in the change log and wake a
    /// waiting fetch.
    pub fn complete(&self) {
        if let Ok(mut counts) = self.counts.lock() {
            counts.logged = counts.logged.saturating_add(1);
        }
        self.logged.notify_all();
    }

    /// Wait until every set accepted before this call is in the change log.
    ///
    /// Returns whether the barrier was reached before the timeout.
    pub fn wait(&self) -> bool {
        let target = match self.counts.lock() {
            Ok(counts) => counts.accepted,
            Err(_) => return false,
        };
        let deadline = Instant::now() + APPLY_BARRIER_TIMEOUT;
        let mut counts = match self.counts.lock() {
            Ok(counts) => counts,
            Err(_) => return false,
        };
        while counts.logged < target {
            let now = Instant::now();
            if now >= deadline {
                warn!(
                    "apply barrier not reached: {} of {} accepted set(s) logged",
                    counts.logged, target
                );
                return false;
            }
            let (next, _timeout) = match self.logged.wait_timeout(counts, deadline - now) {
                Ok(value) => value,
                Err(_) => return false,
            };
            counts = next;
        }
        true
    }
}

/// The identity of one UDP session: the client IPv4 address and the 16-bit
/// state-session id.  The UDP source port is not part of the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClientKey {
    pub ip: IpAddr,
    pub nonce: u16,
}

/// What a `?t=all` fetch allocated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allocation {
    /// The state-session id; its low 16 bits are the UDP nonce.
    pub id: u16,
    /// Whether a UDP session entry was available for the client.
    pub udp: bool,
}

#[derive(Clone, Debug)]
struct StateSlot {
    id: u16,
    countdown: u32,
    rights: Rights,
}

#[derive(Clone, Debug)]
struct UdpSlot {
    key: ClientKey,
    countdown: u32,
    /// The next change-log index this session has not received.
    cursor: u64,
    rights: Rights,
}

/// Which session wrote one change-log record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginTag {
    /// An RME Remote UDP session, by nonce.
    Remote(u16),
    /// A native link session, by link session id.
    Link(u64),
    /// The OSC surfaces in TCS.
    Osc,
    /// The MIDI controller surfaces in TCS.
    Midi,
}

#[derive(Clone, Debug)]
struct Change {
    index: u64,
    key: [u8; 4],
    value: Value,
    /// The session that wrote the record; `None` for a device change.
    origin: Option<OriginTag>,
}

/// Why a delta could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangesError {
    /// The session is no longer live.
    Gone,
    /// The session fell further behind than the change-log ring.
    Lost,
}

/// Unix time in milliseconds, for correlating the env-gated trace hooks
/// across processes when measuring end-to-end lag.
fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// The pools and the shared change log.
pub struct RemoteSessions {
    state: [Option<StateSlot>; STATE_SESSION_MAX],
    udp: [Option<UdpSlot>; UDP_ENTRY_MAX],
    next_id: u16,
    changes: VecDeque<Change>,
    write_index: u64,
    /// Native link sessions: id -> next change-log index to deliver.
    links: std::collections::HashMap<u64, u64>,
    next_link: u64,
    ticks: u32,
    /// The served-device generation this table belongs to.
    epoch: u64,
}

impl Default for RemoteSessions {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteSessions {
    pub fn new() -> Self {
        Self {
            state: std::array::from_fn(|_| None),
            udp: std::array::from_fn(|_| None),
            next_id: 0,
            changes: VecDeque::new(),
            write_index: 0,
            links: std::collections::HashMap::new(),
            next_link: 1,
            ticks: 0,
            epoch: 0,
        }
    }

    /// The first state session whose UDP entry is gone.
    ///
    /// A fetch that never registers loses its UDP entry after the entry
    /// countdown.  Its state session is then dead weight: reusing it keeps a
    /// reconnecting client from filling all ten slots with abandoned
    /// fetches.
    fn abandoned_state(&self) -> Option<usize> {
        self.state.iter().position(|slot| {
            slot.as_ref().is_some_and(|state| {
                !self
                    .udp
                    .iter()
                    .flatten()
                    .any(|entry| entry.key.nonce == state.id)
            })
        })
    }

    /// Whether a state fetch can allocate a state session.
    pub fn has_state_room(&self) -> bool {
        self.state.iter().any(Option::is_none) || self.abandoned_state().is_some()
    }

    /// Allocate the state session for one `?t=all` fetch and, when the table
    /// has room, its UDP session entry for `ip`.
    ///
    /// `None` means all ten state sessions are occupied; the caller returns
    /// the empty `?t=all` body.
    pub fn allocate_state(&mut self, ip: IpAddr) -> Option<Allocation> {
        self.allocate_state_rights(ip, Rights::Full)
    }

    /// Allocate with the authenticated user's rights attached.
    pub fn allocate_state_rights(&mut self, ip: IpAddr, rights: Rights) -> Option<Allocation> {
        let slot = match self.state.iter().position(Option::is_none) {
            Some(slot) => slot,
            None => {
                let slot = self.abandoned_state()?;
                self.state[slot] = None;
                slot
            }
        };
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 2;
        }
        let id = self.next_id;
        self.state[slot] = Some(StateSlot {
            id,
            countdown: STATE_SESSION_TICKS,
            rights,
        });
        let key = ClientKey { ip, nonce: id };
        let udp = self.alloc_udp(key);
        Some(Allocation { id, udp })
    }

    /// Add a UDP entry with an explicit nonce.  The state-session pools share
    /// the nonce; this is the test and recovery entry point.
    pub fn register_udp(&mut self, key: ClientKey) -> bool {
        if self.udp.iter().any(|slot| slot.as_ref().is_some_and(|s| s.key == key)) {
            self.touch_udp(key);
            return true;
        }
        self.alloc_udp(key)
    }

    fn alloc_udp(&mut self, key: ClientKey) -> bool {
        let Some(slot) = self.udp.iter().position(Option::is_none) else {
            return false;
        };
        let rights = self
            .state
            .iter()
            .flatten()
            .find(|state| state.id == key.nonce)
            .map(|state| state.rights.clone())
            .unwrap_or(Rights::Full);
        self.udp[slot] = Some(UdpSlot {
            key,
            countdown: UDP_ENTRY_TICKS,
            cursor: self.write_index,
            rights,
        });
        true
    }

    /// The rights of the session behind one UDP key (Full when the
    /// session is unknown or carries no authenticated user).
    pub fn udp_rights(&self, key: ClientKey) -> Rights {
        self.udp
            .iter()
            .flatten()
            .find(|slot| slot.key == key)
            .map(|slot| slot.rights.clone())
            .unwrap_or(Rights::Full)
    }

    /// Whether a UDP frame with this key belongs to a live session.
    pub fn contains(&self, key: ClientKey) -> bool {
        self.udp.iter().any(|slot| slot.as_ref().is_some_and(|s| s.key == key))
    }

    /// A frame is about to be sent to this session; clear its 2 s countdown.
    pub fn touch_udp(&mut self, key: ClientKey) {
        if let Some(slot) = self.udp.iter_mut().flatten().find(|slot| slot.key == key) {
            slot.countdown = UDP_ENTRY_TICKS;
        }
    }

    /// A heartbeat refreshes both the UDP entry and the state session.
    pub fn note_heartbeat(&mut self, key: ClientKey) {
        self.touch_udp(key);
        if let Some(slot) = self
            .state
            .iter_mut()
            .flatten()
            .find(|slot| slot.id == key.nonce)
        {
            slot.countdown = STATE_SESSION_LIVE_TICKS;
        }
    }

    /// Move one allocation's state session into the live countdown after a
    /// client confirms it with a heartbeat.
    pub fn note_frame(&mut self, key: ClientKey) {
        self.touch_udp(key);
    }

    fn trace_on() -> bool {
        static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *TRACE.get_or_init(|| std::env::var_os("TOTALCONTROL_LOG_REMOTE").is_some())
    }

    /// Append applied records to the shared change log.
    ///
    /// `origin` is the nonce of the session that wrote them; `None` marks a
    /// device-originated change.  The log keeps the host's apply order.
    pub fn record(&mut self, records: &[Record], origin: Option<OriginTag>) {
        for (key, value) in records {
            let index = self.write_index;
            // The origin never reads its own parameter records.  When it is
            // caught up, advance its cursor with the record so a fast writer
            // cannot push itself out of the change-log ring.  A session with
            // an unread earlier change keeps its cursor and sees the record
            // only if another session wrote it.
            match origin {
                Some(OriginTag::Remote(nonce)) => {
                    if let Some(slot) = self
                        .udp
                        .iter_mut()
                        .flatten()
                        .find(|slot| slot.key.nonce == nonce)
                    {
                        if slot.cursor == index {
                            slot.cursor = index + 1;
                        }
                    }
                }
                // Link origins carry no delivery state.
                Some(OriginTag::Osc)
                | Some(OriginTag::Midi)
                | Some(OriginTag::Link(_))
                | None => {}
            }
            if Self::trace_on() {
                eprintln!(
                    "remote log ts_ms={} idx={index} key={:02x?} origin={:?}",
                    unix_ms(),
                    key, origin
                );
            }
            self.changes.push_back(Change {
                index,
                key: *key,
                value: *value,
                origin,
            });
            self.write_index += 1;
        }
        while self.changes.len() > CHANGE_LOG_MAX {
            self.changes.pop_front();
        }
    }

    /// Append the records one set produced.
    ///
    /// For a Remote origin, `direct` is the set's own parameter keys.
    /// A direct record is withheld from the session that wrote it.
    /// For a native link origin, every record reaches every session,
    /// including the origin: the link client confirms its own writes
    /// by the echo delta, and the server keeps no per-session origin
    /// state for delivery.
    pub fn record_apply(&mut self, records: &[Record], origin: u16, direct: &[Key]) {
        self.record_apply_tagged(records, OriginTag::Remote(origin), direct);
    }

    /// Append the records one link-session set produced.
    pub fn record_apply_link(&mut self, records: &[Record], link_id: u64, direct: &[Key]) {
        self.record_apply_tagged(records, OriginTag::Link(link_id), direct);
    }

    pub fn record_apply_tagged(&mut self, records: &[Record], origin: OriginTag, direct: &[Key]) {
        for record in records {
            // Direct-record withholding is Remote-wire behaviour only.
            // Link sessions receive the full echo.
            let origin = match origin {
                OriginTag::Remote(_) if direct.iter().any(|key| *key == record.0) => Some(origin),
                _ => None,
            };
            self.record(std::slice::from_ref(record), origin);
        }
    }

    /// The current change-log index (the link revision).
    pub fn current_index(&self) -> u64 {
        self.write_index
    }

    /// Open one native link session cursor at the current log end.
    /// Returns (session id, cursor = revision).
    pub fn link_open(&mut self) -> (u64, u64) {
        let id = self.next_link;
        self.next_link += 1;
        let cursor = self.write_index;
        self.links.insert(id, cursor);
        (id, cursor)
    }

    /// The records this link session has not received, in apply order.
    /// Returns (base, revision, records).
    pub fn link_take(&mut self, id: u64) -> Result<(u64, u64, Vec<Record>), ChangesError> {
        let Some(cursor) = self.links.get_mut(&id).copied() else {
            return Err(ChangesError::Gone);
        };
        if let Some(oldest) = self.changes.front() {
            if cursor < oldest.index {
                return Err(ChangesError::Lost);
            }
        }
        let base = cursor;
        let revision = self.write_index;
        if let Some(slot) = self.links.get_mut(&id) {
            *slot = revision;
        }
        Ok((
            base,
            revision,
            self.changes
                .iter()
                .filter(|c| c.index >= base)
                .map(|c| (c.key, c.value))
                .collect(),
        ))
    }

    /// Move one link session's cursor to the log end (after a resync
    /// snapshot).  Returns the new revision.
    pub fn link_resync(&mut self, id: u64) -> Option<u64> {
        let end = self.write_index;
        self.links.get_mut(&id).map(|slot| {
            *slot = end;
            end
        })
    }

    pub fn link_close(&mut self, id: u64) {
        self.links.remove(&id);
    }

    /// The records this session has not received, in apply order, with its
    /// own origin records omitted.
    ///
    /// The cursor advances even when the returned body is later rejected for
    /// size: the host closes the session in that case.
    pub fn take_changes(&mut self, key: ClientKey) -> Result<Vec<Record>, ChangesError> {
        let Some(slot) = self.udp.iter_mut().flatten().find(|slot| slot.key == key) else {
            return Err(ChangesError::Gone);
        };
        if let Some(oldest) = self.changes.front() {
            if slot.cursor < oldest.index {
                return Err(ChangesError::Lost);
            }
        }
        let cursor = slot.cursor;
        slot.cursor = self.write_index;
        let out: Vec<Record> = self
            .changes
            .iter()
            .filter(|change| change.index >= cursor && change.origin != Some(OriginTag::Remote(key.nonce)))
            .map(|change| (change.key, change.value))
            .collect();
        if Self::trace_on() {
            eprintln!(
                "remote drain nonce={} cursor={cursor} rev={} out={}",
                key.nonce,
                self.write_index,
                out.len()
            );
        }
        Ok(out)
    }

    /// Drop a session's UDP entry.  Its state session follows its countdown.
    pub fn remove_udp(&mut self, key: ClientKey) {
        if let Some(slot) = self.udp.iter().position(|slot| slot.as_ref().is_some_and(|s| s.key == key)) {
            self.udp[slot] = None;
        }
    }

    /// Move a session's cursor to the end of the change log after a
    /// full-state resync.
    ///
    /// Returns whether the session is still live.  The caller builds the
    /// resync body from the model; every record in it is already at the end
    /// of the log, so the session must not receive those records again.
    pub fn skip_to_end(&mut self, key: ClientKey) -> bool {
        let end = self.write_index;
        if let Some(slot) = self.udp.iter_mut().flatten().find(|slot| slot.key == key) {
            slot.cursor = end;
            true
        } else {
            false
        }
    }

    /// Clear every session and the change log for a new served device.
    ///
    /// The epoch makes the reset idempotent: the settings thread and the UDP
    /// loop both observe the switch, and the second observation must not wipe
    /// a session that a state fetch already created for the new device.
    pub fn reset_for(&mut self, epoch: u64) {
        if self.epoch == epoch {
            return;
        }
        self.epoch = epoch;
        self.clear();        self.links.clear();
    }

    /// Clear the table for a test or a direct caller.
    pub fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.clear();
    }

    /// Drop every Remote state session and UDP entry.
    ///
    /// Native link sessions and the shared change log stay intact.
    /// A dropped Remote client must fetch state again before its sets
    /// are accepted.
    pub fn drop_remote_sessions(&mut self) {
        self.state = std::array::from_fn(|_| None);
        self.udp = std::array::from_fn(|_| None);
    }

    fn clear(&mut self) {
        self.state = std::array::from_fn(|_| None);
        self.udp = std::array::from_fn(|_| None);
        self.next_id = 0;
        self.changes.clear();
        self.write_index = 0;
        self.ticks = 0;
    }

    /// Advance the server tick.  The housekeeping count runs every fifth
    /// tick, matching the host's 100 ms timer.
    ///
    /// Returns true when a state session or UDP entry expired, so the caller
    /// can save the state and drop the local session.
    pub fn tick(&mut self) -> bool {
        self.ticks = self.ticks.wrapping_add(1);
        let mut expired = false;
        for slot in &mut self.state {
            let Some(state) = slot else { continue };
            if state.countdown == 0 {
                *slot = None;
                expired = true;
            } else {
                state.countdown -= 1;
            }
        }
        if self.ticks % 5 == 0 {
            for slot in &mut self.udp {
                let Some(entry) = slot else { continue };
                if entry.countdown == 0 {
                    *slot = None;
                    expired = true;
                } else {
                    entry.countdown -= 1;
                }
            }
        }
        expired
    }

    #[cfg(test)]
    pub fn state_count(&self) -> usize {
        self.state.iter().filter(|slot| slot.is_some()).count()
    }

    /// The distinct client addresses with a live UDP session.
    pub fn client_ips(&self) -> Vec<IpAddr> {
        let mut ips: Vec<IpAddr> = self
            .udp
            .iter()
            .flatten()
            .map(|slot| slot.key.ip)
            .collect();
        ips.sort();
        ips.dedup();
        ips
    }

    #[cfg(test)]
    pub fn udp_count(&self) -> usize {
        self.udp.iter().filter(|slot| slot.is_some()).count()
    }

    #[cfg(test)]
    pub fn write_index(&self) -> u64 {
        self.write_index
    }
}

/// Run the 20 ms server tick until `stop` is set.
pub fn spawn_ticker(
    sessions: std::sync::Arc<std::sync::Mutex<RemoteSessions>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("remote-session-tick".into())
        .spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(SERVER_TICK);
                if let Ok(mut sessions) = sessions.lock() {
                    sessions.tick();
                }
            }
        })
        .expect("spawn the Remote session tick")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ip: &str, nonce: u16) -> ClientKey {
        ClientKey {
            ip: ip.parse().unwrap(),
            nonce,
        }
    }

    #[test]
    fn a_fetch_allocates_a_state_session_and_a_udp_entry() {
        let mut sessions = RemoteSessions::new();
        let first = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let second = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(sessions.state_count(), 2);
        assert_eq!(sessions.udp_count(), 2);
        assert!(sessions.contains(key("127.0.0.2", first.id)));
        assert!(sessions.contains(key("127.0.0.2", second.id)));
    }

    #[test]
    fn the_eleventh_fetch_has_no_state_session() {
        let mut sessions = RemoteSessions::new();
        for _ in 0..STATE_SESSION_MAX {
            assert!(sessions.allocate_state("127.0.0.2".parse().unwrap()).is_some());
        }
        assert!(sessions.allocate_state("127.0.0.2".parse().unwrap()).is_none());
        assert_eq!(sessions.state_count(), STATE_SESSION_MAX);
    }

    #[test]
    fn an_abandoned_state_session_is_reused() {
        let mut sessions = RemoteSessions::new();
        let ip = "127.0.0.2".parse().unwrap();
        for _ in 0..STATE_SESSION_MAX {
            assert!(sessions.allocate_state(ip).is_some());
        }
        assert!(sessions.allocate_state(ip).is_none());
        // A fetch that never registers loses its UDP entry.  The state
        // session it held is then abandoned and may be reused.
        for _ in 0..((UDP_ENTRY_TICKS + 1) * 5) {
            sessions.tick();
        }
        assert_eq!(sessions.udp_count(), 0);
        assert!(sessions.has_state_room());
        let reused = sessions.allocate_state(ip).expect("reuse an abandoned slot");
        assert_eq!(sessions.state_count(), STATE_SESSION_MAX);
        assert_eq!(sessions.udp_count(), 1);
        assert!(sessions.contains(key("127.0.0.2", reused.id)));
    }

    #[test]
    fn an_expired_state_session_returns_to_the_pool() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        for _ in 0..=STATE_SESSION_TICKS {
            sessions.tick();
        }
        assert_eq!(sessions.state_count(), 0);
        assert!(sessions.allocate_state("127.0.0.2".parse().unwrap()).is_some());
        assert_ne!(
            sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap().id,
            allocation.id
        );
    }

    #[test]
    fn a_heartbeat_keeps_the_state_session_alive() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let key = key("127.0.0.2", allocation.id);
        for _ in 0..STATE_SESSION_TICKS {
            sessions.tick();
            sessions.note_heartbeat(key);
        }
        assert_eq!(sessions.state_count(), 1);
    }

    #[test]
    fn a_frame_is_accepted_only_for_a_live_entry() {
        let mut sessions = RemoteSessions::new();
        assert!(!sessions.contains(key("127.0.0.2", 7)));
        assert!(sessions.register_udp(key("127.0.0.2", 7)));
        assert!(sessions.contains(key("127.0.0.2", 7)));
        assert!(!sessions.contains(key("127.0.0.3", 7)));
        assert!(!sessions.contains(key("127.0.0.2", 8)));
    }

    #[test]
    fn the_thirty_first_udp_entry_is_refused() {
        let mut sessions = RemoteSessions::new();
        for nonce in 1..=UDP_ENTRY_MAX as u16 {
            assert!(sessions.register_udp(key("127.0.0.2", nonce)));
        }
        assert!(!sessions.register_udp(key("127.0.0.2", 31)));
        assert_eq!(sessions.udp_count(), UDP_ENTRY_MAX);
    }

    #[test]
    fn a_udp_entry_expires_after_two_seconds_without_a_sent_frame() {
        let mut sessions = RemoteSessions::new();
        sessions.register_udp(key("127.0.0.2", 7));
        // Twenty housekeeping ticks at five server ticks each; the entry is
        // freed on the tick after its countdown reaches zero.
        for _ in 0..((UDP_ENTRY_TICKS + 1) * 5) {
            sessions.tick();
        }
        assert!(!sessions.contains(key("127.0.0.2", 7)));
    }

    #[test]
    fn a_sent_frame_refreshes_the_udp_entry() {
        let mut sessions = RemoteSessions::new();
        let key = key("127.0.0.2", 7);
        sessions.register_udp(key);
        for _ in 0..(UDP_ENTRY_TICKS * 5 - 1) {
            sessions.tick();
        }
        sessions.note_frame(key);
        for _ in 0..(UDP_ENTRY_TICKS * 5 - 1) {
            sessions.tick();
        }
        assert!(sessions.contains(key));
    }

    #[test]
    fn a_change_reaches_every_other_session_once() {
        let mut sessions = RemoteSessions::new();
        let first = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let second = sessions.allocate_state("127.0.0.3".parse().unwrap()).unwrap();
        let first = key("127.0.0.2", first.id);
        let second = key("127.0.0.3", second.id);
        let record = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        sessions.record(&[record], Some(OriginTag::Remote(first.nonce)));
        assert!(sessions.take_changes(first).unwrap().is_empty());
        assert_eq!(sessions.take_changes(second).unwrap(), vec![record]);
        assert!(sessions.take_changes(second).unwrap().is_empty());
    }

    #[test]
    fn a_derived_record_reaches_the_session_that_wrote_the_set() {
        let mut sessions = RemoteSessions::new();
        let first = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let second = sessions.allocate_state("127.0.0.3".parse().unwrap()).unwrap();
        let first = key("127.0.0.2", first.id);
        let second = key("127.0.0.3", second.id);
        // The set writes MainChannel; the transition derives the pair link.
        let written = ([0x11, 0, 0, 0xb0], 4.0f32.to_le_bytes());
        let derived = ([0x00, 0, 0x40, 0x20], 1.0f32.to_le_bytes());
        sessions.record_apply(&[written, derived], first.nonce, &[written.0]);
        // The writer's own record is withheld; the derived link is not.
        assert_eq!(sessions.take_changes(first).unwrap(), vec![derived]);
        assert_eq!(
            sessions.take_changes(second).unwrap(),
            vec![written, derived]
        );
    }

    #[test]
    fn a_device_change_reaches_every_session() {
        let mut sessions = RemoteSessions::new();
        let first = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let second = sessions.allocate_state("127.0.0.3".parse().unwrap()).unwrap();
        let record = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        sessions.record(&[record], None);
        assert_eq!(
            sessions.take_changes(key("127.0.0.2", first.id)).unwrap(),
            vec![record]
        );
        assert_eq!(
            sessions.take_changes(key("127.0.0.3", second.id)).unwrap(),
            vec![record]
        );
    }

    #[test]
    fn a_new_session_receives_only_changes_after_its_fetch() {
        let mut sessions = RemoteSessions::new();
        let old = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        sessions.record(&[old], None);
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let new = ([0x21, 0, 0, 0xc0], 2.0f32.to_le_bytes());
        sessions.record(&[new], None);
        assert_eq!(
            sessions.take_changes(key("127.0.0.2", allocation.id)).unwrap(),
            vec![new]
        );
    }

    #[test]
    fn changes_keep_the_apply_order() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let first = ([0x31, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        let second = ([0x11, 0, 0, 0xc0], 2.0f32.to_le_bytes());
        sessions.record(&[first], None);
        sessions.record(&[second], None);
        assert_eq!(
            sessions.take_changes(key("127.0.0.2", allocation.id)).unwrap(),
            vec![first, second]
        );
    }

    #[test]
    fn a_fast_writer_does_not_push_itself_out_of_the_ring() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let key = key("127.0.0.2", allocation.id);
        let record = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        for _ in 0..(CHANGE_LOG_MAX * 2) {
            sessions.record(&[record], Some(OriginTag::Remote(key.nonce)));
        }
        assert_eq!(sessions.take_changes(key).unwrap(), Vec::new());
    }

    #[test]
    fn a_session_that_fell_behind_the_ring_is_lost() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let record = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        for _ in 0..=CHANGE_LOG_MAX {
            sessions.record(&[record], None);
        }
        assert_eq!(
            sessions.take_changes(key("127.0.0.2", allocation.id)),
            Err(ChangesError::Lost)
        );
    }

    #[test]
    fn a_link_originator_receives_its_direct_and_derived_records() {
        let mut sessions = RemoteSessions::new();
        let (writer, _) = sessions.link_open();
        let (reader, _) = sessions.link_open();
        let written = ([0x11, 0, 0, 0xb0], 4.0f32.to_le_bytes());
        let derived = ([0x00, 0, 0x40, 0x20], 1.0f32.to_le_bytes());
        sessions.record_apply_link(&[written, derived], writer, &[written.0]);
        let (_, _, mine) = sessions.link_take(writer).unwrap();
        let (_, _, theirs) = sessions.link_take(reader).unwrap();
        assert_eq!(mine, vec![written, derived]);
        assert_eq!(theirs, vec![written, derived]);
    }

    #[test]
    fn a_resync_moves_the_cursor_to_the_end() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        let client = key("127.0.0.2", allocation.id);
        let record = ([0x11, 0, 0, 0xc0], 1.0f32.to_le_bytes());
        for _ in 0..=CHANGE_LOG_MAX {
            sessions.record(&[record], None);
        }
        assert_eq!(sessions.take_changes(client), Err(ChangesError::Lost));
        assert!(sessions.skip_to_end(client));
        assert_eq!(sessions.take_changes(client), Ok(Vec::new()));
        assert!(!sessions.skip_to_end(key("127.0.0.3", 7)));
    }

    #[test]
    fn reset_clears_the_pools_and_the_log() {
        let mut sessions = RemoteSessions::new();
        let allocation = sessions.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        sessions.record(&[([0x11, 0, 0, 0xc0], [0; 4])], None);
        sessions.reset();
        assert_eq!(sessions.state_count(), 0);
        assert_eq!(sessions.udp_count(), 0);
        assert_eq!(sessions.write_index(), 0);
        assert!(!sessions.contains(key("127.0.0.2", allocation.id)));
    }

    #[test]
    fn the_barrier_returns_when_no_set_is_pending() {
        let barrier = ApplyBarrier::new();
        assert!(barrier.wait());
    }

    #[test]
    fn a_fetch_waits_for_the_apply_barrier() {
        use std::sync::mpsc::channel;
        use std::sync::Arc;

        let barrier = Arc::new(ApplyBarrier::new());
        barrier.accept();
        barrier.accept();
        barrier.complete();

        let (started_tx, started_rx) = channel();
        let worker_barrier = Arc::clone(&barrier);
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            // The second accepted set is still being applied when the fetch
            // asks for the barrier.
            std::thread::sleep(Duration::from_millis(30));
            worker_barrier.complete();
        });
        started_rx.recv().unwrap();

        let started = Instant::now();
        assert!(barrier.wait());
        assert!(
            started.elapsed() >= Duration::from_millis(20),
            "the barrier returned before the accepted set was logged"
        );
        worker.join().unwrap();
    }

    #[test]
    fn a_session_allocated_after_the_barrier_keeps_the_whole_backlog() {
        use std::sync::mpsc::channel;
        use std::sync::Arc;

        let barrier = Arc::new(ApplyBarrier::new());
        let remote = Arc::new(Mutex::new(RemoteSessions::new()));
        let accepted = 8;
        for _ in 0..accepted {
            barrier.accept();
        }

        let (started_tx, started_rx) = channel();
        let worker_barrier = Arc::clone(&barrier);
        let worker_remote = Arc::clone(&remote);
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            // Every accepted set logs more than a full ring together, which
            // is the backlog that used to close a newly connected session.
            let records: Vec<Record> = (0..(CHANGE_LOG_MAX / accepted + 1))
                .map(|index| {
                    (
                        [
                            (index & 0xff) as u8,
                            ((index >> 8) & 0xff) as u8,
                            0,
                            0xb0,
                        ],
                        1.0f32.to_le_bytes(),
                    )
                })
                .collect();
            for _ in 0..accepted {
                if let Ok(mut remote) = worker_remote.lock() {
                    remote.record(&records, None);
                }
                worker_barrier.complete();
            }
        });
        started_rx.recv().unwrap();

        assert!(barrier.wait());
        worker.join().unwrap();

        let mut remote = remote.lock().unwrap();
        let allocation = remote.allocate_state("127.0.0.2".parse().unwrap()).unwrap();
        assert_eq!(
            remote.take_changes(key("127.0.0.2", allocation.id)),
            Ok(Vec::new()),
            "the state snapshot already holds the backlog"
        );
    }
}
