//! Remote session pools, nonce keys and the shared change log.
//!
//! The host creates a Remote connection from the HTTP `?t=all` response:
//! one of ten state sessions, then one of thirty UDP session entries keyed by
//! client IPv4 address and nonce.  A UDP frame is accepted only when its key
//! matches a live entry.  The model is shared; the delta baseline and the
//! change-log cursor are per entry.

use std::collections::VecDeque;
use std::net::IpAddr;

use crate::record::{Record, Value};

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

#[derive(Clone, Copy, Debug)]
struct StateSlot {
    id: u16,
    countdown: u32,
}

#[derive(Clone, Copy, Debug)]
struct UdpSlot {
    key: ClientKey,
    countdown: u32,
    /// The next change-log index this session has not received.
    cursor: u64,
}

#[derive(Clone, Debug)]
struct Change {
    index: u64,
    key: [u8; 4],
    value: Value,
    /// The session that wrote the record; `None` for a device change.
    origin: Option<u16>,
}

/// Why a delta could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangesError {
    /// The session is no longer live.
    Gone,
    /// The session fell further behind than the change-log ring.
    Lost,
}

/// The pools and the shared change log.
pub struct RemoteSessions {
    state: [Option<StateSlot>; STATE_SESSION_MAX],
    udp: [Option<UdpSlot>; UDP_ENTRY_MAX],
    next_id: u16,
    changes: VecDeque<Change>,
    write_index: u64,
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
            state: [None; STATE_SESSION_MAX],
            udp: [None; UDP_ENTRY_MAX],
            next_id: 0,
            changes: VecDeque::new(),
            write_index: 0,
            ticks: 0,
            epoch: 0,
        }
    }

    /// Allocate the state session for one `?t=all` fetch and, when the table
    /// has room, its UDP session entry for `ip`.
    ///
    /// `None` means all ten state sessions are occupied; the caller returns
    /// the empty `?t=all` body.
    pub fn allocate_state(&mut self, ip: IpAddr) -> Option<Allocation> {
        let slot = self.state.iter().position(Option::is_none)?;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 2;
        }
        let id = self.next_id;
        self.state[slot] = Some(StateSlot {
            id,
            countdown: STATE_SESSION_TICKS,
        });
        let key = ClientKey { ip, nonce: id };
        let udp = self.alloc_udp(key);
        Some(Allocation { id, udp })
    }

    /// Add a UDP entry with an explicit nonce.  The state-session pools share
    /// the nonce; this is the test and recovery entry point.
    pub fn register_udp(&mut self, key: ClientKey) -> bool {
        if self.udp.iter().any(|slot| slot.is_some_and(|s| s.key == key)) {
            self.touch_udp(key);
            return true;
        }
        self.alloc_udp(key)
    }

    fn alloc_udp(&mut self, key: ClientKey) -> bool {
        let Some(slot) = self.udp.iter().position(Option::is_none) else {
            return false;
        };
        self.udp[slot] = Some(UdpSlot {
            key,
            countdown: UDP_ENTRY_TICKS,
            cursor: self.write_index,
        });
        true
    }

    /// Whether a UDP frame with this key belongs to a live session.
    pub fn contains(&self, key: ClientKey) -> bool {
        self.udp.iter().any(|slot| slot.is_some_and(|s| s.key == key))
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

    /// Append applied records to the shared change log.
    ///
    /// `origin` is the nonce of the session that wrote them; `None` marks a
    /// device-originated change.  The log keeps the host's apply order.
    pub fn record(&mut self, records: &[Record], origin: Option<u16>) {
        for (key, value) in records {
            let index = self.write_index;
            // The origin never reads its own parameter records.  When it is
            // caught up, advance its cursor with the record so a fast writer
            // cannot push itself out of the change-log ring.  A session with
            // an unread earlier change keeps its cursor and sees the record
            // only if another session wrote it.
            if let Some(origin) = origin {
                if let Some(slot) = self
                    .udp
                    .iter_mut()
                    .flatten()
                    .find(|slot| slot.key.nonce == origin)
                {
                    if slot.cursor == index {
                        slot.cursor = index + 1;
                    }
                }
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
        Ok(self
            .changes
            .iter()
            .filter(|change| change.index >= cursor && change.origin != Some(key.nonce))
            .map(|change| (change.key, change.value))
            .collect())
    }

    /// Drop a session's UDP entry.  Its state session follows its countdown.
    pub fn remove_udp(&mut self, key: ClientKey) {
        if let Some(slot) = self.udp.iter().position(|slot| slot.is_some_and(|s| s.key == key)) {
            self.udp[slot] = None;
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
        self.clear();
    }

    /// Clear the table for a test or a direct caller.
    pub fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.clear();
    }

    fn clear(&mut self) {
        self.state = [None; STATE_SESSION_MAX];
        self.udp = [None; UDP_ENTRY_MAX];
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
        sessions.record(&[record], Some(first.nonce));
        assert!(sessions.take_changes(first).unwrap().is_empty());
        assert_eq!(sessions.take_changes(second).unwrap(), vec![record]);
        assert!(sessions.take_changes(second).unwrap().is_empty());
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
            sessions.record(&[record], Some(key.nonce));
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
}
