//! The one channel-list filter every controller executor applies
//! when it builds a surface's strip list (CONTROLLER-SPEC §9.1):
//! a linked pair is one strip unless stereo-to-mono mapping is on,
//! a main-hidden channel is in no controller's list, and a channel
//! whose visibility-mask bit for the instance's slot is clear is
//! in that instance's list only when the bit is set.
//!
//! The executors differ only in their inputs: the GUI passes its
//! collapsed presentation as the main-hidden predicate and its
//! workspace masks; TCS passes the served hide state and the
//! TCS-state masks. The linked-pair law is the same everywhere.

use std::collections::BTreeMap;

use crate::ChannelId;

/// The default per-channel visibility mask: every slot visible.
/// Bits 8 and 9 carry no column and stay set; bits 0..7 are the
/// interleaved slot bits (MIDI Controller 1..4 on even bits, OSC
/// Controller 1..4 on odd bits).
pub const VISIBILITY_DEFAULT: u16 = 0x03ff;

/// The mask bit of MIDI controller slot page `slot` (0-based).
pub fn slot_bit(slot: usize) -> u8 {
    (2 * slot) as u8
}

/// The mask bit of OSC controller slot `slot` (0-based).
pub fn osc_slot_bit(slot: usize) -> u8 {
    (2 * slot + 1) as u8
}

/// The block number a mask entry is keyed by: 0 input, 1 playback,
/// 2 output (the status-plane block law).
pub fn block_of(cid: ChannelId) -> (u8, usize) {
    match cid {
        ChannelId::Input(i) => (0, i),
        ChannelId::Playback(i) => (1, i),
        ChannelId::Output(i) => (2, i),
    }
}

/// The stored visibility mask of `cid`, or the all-visible default.
///
/// Masks are stored per channel. A linked pair is one strip named by
/// its even representative, so the odd sibling reads the
/// representative's entry while the pair is linked; a split pair's
/// channels carry independent masks and no fallback applies.
pub fn visibility_mask_for(
    masks: &BTreeMap<(u8, usize), u16>,
    cid: ChannelId,
    pair_linked: bool,
) -> u16 {
    let (block, idx) = block_of(cid);
    masks
        .get(&(block, idx))
        .or_else(|| {
            if pair_linked {
                masks.get(&(block, idx & !1))
            } else {
                None
            }
        })
        .copied()
        .unwrap_or(VISIBILITY_DEFAULT)
}

/// Whether `mask` shows `cid` to the slot behind `bit`.
pub fn visible_to_bit(mask: u16, bit: u8) -> bool {
    mask & (1u16 << bit) != 0
}

/// The strip list of one row: [`count`] channels in order, a linked
/// pair collapsing to its left channel unless `stereo_to_mono`,
/// main-hidden channels removed, and channels the slot predicate
/// rejects removed. The predicates receive the pair
/// representative, matching how masks and hide states are stored.
pub fn row_strips(
    count: usize,
    channel: impl Fn(usize) -> ChannelId,
    pair_linked: &dyn Fn(ChannelId) -> bool,
    main_hidden: &dyn Fn(ChannelId) -> bool,
    slot_visible: &dyn Fn(ChannelId) -> bool,
    stereo_to_mono: bool,
) -> Vec<ChannelId> {
    let mut strips = Vec::new();
    let mut idx = 0;
    while idx < count {
        let cid = channel(idx);
        if !main_hidden(cid) && slot_visible(cid) {
            strips.push(cid);
        }
        if !stereo_to_mono && pair_linked(cid) && idx + 1 < count {
            idx += 2;
        } else {
            idx += 1;
        }
    }
    strips
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(i: usize) -> ChannelId {
        ChannelId::Input(i)
    }

    #[test]
    fn linked_pair_is_one_strip_unless_stereo_to_mono() {
        let linked = |cid: ChannelId| matches!(cid, ChannelId::Input(i) if i < 2);
        let none = |_: ChannelId| false;
        let all = |_: ChannelId| true;
        let strips = row_strips(4, inputs, &linked, &none, &all, false);
        assert_eq!(strips, vec![inputs(0), inputs(2), inputs(3)]);
        let strips = row_strips(4, inputs, &linked, &none, &all, true);
        assert_eq!(strips.len(), 4);
    }

    #[test]
    fn main_hidden_and_slot_bits_remove_strips() {
        let linked = |_: ChannelId| false;
        let hidden = |cid: ChannelId| cid == inputs(1);
        let masks: BTreeMap<(u8, usize), u16> =
            [((0, 2), VISIBILITY_DEFAULT & !0b10)].into_iter().collect();
        let slot1 =
            |cid: ChannelId| visible_to_bit(visibility_mask_for(&masks, cid, false), osc_slot_bit(0));
        let strips = row_strips(4, inputs, &linked, &hidden, &slot1, false);
        // The pair is split here: channel 2's mask is its own, and
        // channel 3 keeps the default and stays.
        assert_eq!(strips, vec![inputs(0), inputs(3)]);
        // MIDI slot 1 (bit 0) still sees channel 2.
        let slot0 =
            |cid: ChannelId| visible_to_bit(visibility_mask_for(&masks, cid, false), slot_bit(0));
        let strips = row_strips(4, inputs, &linked, &hidden, &slot0, false);
        assert_eq!(strips, vec![inputs(0), inputs(2), inputs(3)]);
    }

    #[test]
    fn linked_pair_odd_sibling_reads_the_representative_mask() {
        let masks: BTreeMap<(u8, usize), u16> = [((1, 0), 0x0300)].into_iter().collect();
        // Linked: channel 1 is the representative's strip pair.
        assert_eq!(visibility_mask_for(&masks, ChannelId::Playback(1), true), 0x0300);
        assert!(!visible_to_bit(
            visibility_mask_for(&masks, ChannelId::Playback(1), true),
            slot_bit(0)
        ));
        // Split: channel 1 carries its own (default) mask.
        assert_eq!(
            visibility_mask_for(&masks, ChannelId::Playback(1), false),
            VISIBILITY_DEFAULT
        );
        assert_eq!(
            visibility_mask_for(&masks, ChannelId::Playback(2), true),
            VISIBILITY_DEFAULT
        );
    }
}
