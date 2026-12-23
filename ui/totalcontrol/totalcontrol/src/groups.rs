//! Host control state for the channel groups.
//!
//! A group is host control state outside `MixerState`.  It stores membership
//! per kind and group, and the block-3 enable flags.  The mixer fields stay
//! the per-channel individual values; a group adds an override layer that the
//! device write path applies.  The served channel records carry the individual
//! values, and the protocol map carries the group flags.

use std::collections::BTreeSet;

use crate::live_state::{GroupDocument, GroupMemberDocument};
use crate::mixer_model::ChannelId;

/// Number of groups per kind.
pub const GROUP_COUNT: usize = 4;

/// Bit 12 of the fader property-2 mask: Fader Group 1.
pub const FADER_GROUP_BIT: u32 = 0x1000;

/// Bit 16 of the fader property-2 mask: the free (shift-click) group.
pub const FREE_FADER_BIT: u32 = 0x10000;

/// The fader property-2 bits that carry group membership.
pub const FADER_GROUP_MASK: u32 = 0x1f000;

/// The fader property-2 mask of one stored fader group.
pub const fn fader_group_bit(group: usize) -> u32 {
    FADER_GROUP_BIT << group
}

/// Every group-membership bit of the leaf flag word: mute bits
/// 1..4, solo bits 7..10, fader bits 12..15 and the free bit 16.
/// Bit 0 (individual mute), bit 6 (individual solo) and the
/// monitor/cue bits are not membership.
pub const GROUP_LEAF_MASK: u32 = 0x1e | 0x780 | 0xf000 | 0x1_0000;

/// The leaf flag bit of one group membership.
pub const fn group_bit(kind: GroupKind, group: usize) -> u32 {
    match kind {
        GroupKind::Mute => 1u32 << (group + 1),
        GroupKind::Solo => 1u32 << (group + 7),
        GroupKind::Fader => fader_group_bit(group),
    }
}

/// One group kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupKind {
    Mute,
    Solo,
    Fader,
}

impl GroupKind {
    pub const ALL: [Self; 3] = [Self::Mute, Self::Solo, Self::Fader];

    pub const fn index(self) -> usize {
        match self {
            Self::Mute => 0,
            Self::Solo => 1,
            Self::Fader => 2,
        }
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Mute),
            1 => Some(Self::Solo),
            2 => Some(Self::Fader),
            _ => None,
        }
    }

    /// The block-3 property that carries the group enable flag.
    pub const fn flag_property(self, group: usize) -> Option<u16> {
        if group >= GROUP_COUNT {
            return None;
        }
        match self {
            Self::Mute => Some(0x0003 + group as u16),
            Self::Solo => Some(0x0007 + group as u16),
            Self::Fader => Some(0x000b + group as u16),
        }
    }

    /// The group kind and zero-based group index of a block-3 flag property.
    pub fn from_flag_property(property: u16) -> Option<(Self, usize)> {
        match property {
            0x0003..=0x0006 => Some((Self::Mute, (property - 0x0003) as usize)),
            0x0007..=0x000a => Some((Self::Solo, (property - 0x0007) as usize)),
            0x000b..=0x000e => Some((Self::Fader, (property - 0x000b) as usize)),
            _ => None,
        }
    }
}

/// The group memberships and enable flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Groups {
    members: [[BTreeSet<ChannelId>; GROUP_COUNT]; 3],
    flags: [[bool; GROUP_COUNT]; 3],
    /// Block-3 0x000f, the Free FaderGroup flag.
    pub free_fader: bool,
    /// The shift-click global fader group.  It is level-only and per row.
    global_members: BTreeSet<ChannelId>,
    /// The global `F` master.  An empty group leaves it off.
    global_enabled: bool,
    /// Block-3 0x0001, the Mute Global master enable flag.  Engaged from
    /// the first frame; a press suspends the set, a second press re-applies it.
    mute_global_enabled: bool,
    /// The mute members held while the Mute Global master is suspended.
    /// While engaged the effective set is the channels currently muted.
    mute_global_members: BTreeSet<ChannelId>,
    /// Block-3 0x0002, the Solo Global master enable flag.
    solo_global_enabled: bool,
    /// The solo members held while the Solo Global master is suspended.
    solo_global_members: BTreeSet<ChannelId>,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            members: Default::default(),
            flags: Default::default(),
            free_fader: false,
            global_members: Default::default(),
            global_enabled: false,
            // The mute and solo masters are engaged from the first frame
            // (the host default block-3 table serves both at 1).
            mute_global_enabled: true,
            mute_global_members: Default::default(),
            solo_global_enabled: true,
            solo_global_members: Default::default(),
        }
    }
}

impl Groups {
    pub fn members(&self, kind: GroupKind, group: usize) -> &BTreeSet<ChannelId> {
        &self.members[kind.index()][group]
    }

    /// Replace one group's membership.  The caller refreshes the device if
    /// the group is enabled.
    pub fn set_members(
        &mut self,
        kind: GroupKind,
        group: usize,
        members: BTreeSet<ChannelId>,
    ) {
        if group < GROUP_COUNT {
            self.members[kind.index()][group] = members;
        }
    }

    pub fn flag(&self, kind: GroupKind, group: usize) -> bool {
        group < GROUP_COUNT && self.flags[kind.index()][group]
    }

    pub fn set_flag(&mut self, kind: GroupKind, group: usize, on: bool) {
        if group < GROUP_COUNT {
            self.flags[kind.index()][group] = on;
        }
    }

    /// Whether an enabled group of `kind` contains the channel.
    pub fn override_on(&self, kind: GroupKind, channel: ChannelId) -> bool {
        let index = kind.index();
        (0..GROUP_COUNT).any(|group| {
            self.flags[index][group] && self.members[index][group].contains(&channel)
        })
    }

    pub fn mute_override(&self, channel: ChannelId) -> bool {
        self.override_on(GroupKind::Mute, channel)
    }

    pub fn solo_override(&self, channel: ChannelId) -> bool {
        self.override_on(GroupKind::Solo, channel)
    }

    /// The leaf bits of every enabled group of one kind.
    pub fn enabled_mask(&self, kind: GroupKind) -> u32 {
        let index = kind.index();
        (0..GROUP_COUNT)
            .filter(|&group| self.flags[index][group])
            .fold(0, |mask, group| mask | group_bit(kind, group))
    }

    /// The fader property-2 mask of every enabled stored fader group.
    ///
    /// The host excludes a cell from the free group while it belongs to an
    /// enabled stored group.
    pub fn enabled_fader_mask(&self) -> u32 {
        self.enabled_mask(GroupKind::Fader)
    }

    /// Set one channel's membership from a fader property-2 mask.
    ///
    /// Bits 12..15 are Fader Groups 1..4 and bit 16 is the free group.
    pub fn set_fader_mask(&mut self, channel: ChannelId, mask: u32) {
        for group in 0..GROUP_COUNT {
            self.set_fader_member(group, channel, mask & fader_group_bit(group) != 0);
        }
        self.set_global_member(channel, mask & FREE_FADER_BIT != 0);
    }

    /// Clear the four stored groups per kind.
    ///
    /// Total Reset clears the Groups card, including its memberships.  The
    /// shift-click quick group is not a stored group and keeps its members.
    pub fn clear_stored(&mut self) {
        self.members = Default::default();
        self.flags = Default::default();
    }

    /// Clear only the four stored groups' memberships, keeping their
    /// enable flags.  A total reset without the settings table (5003)
    /// clears memberships this way; the settings reset (5002) clears the
    /// flags too, through `clear_stored`.
    pub fn clear_stored_members(&mut self) {
        self.members = Default::default();
    }

    pub fn global_members(&self) -> &BTreeSet<ChannelId> {
        &self.global_members
    }

    pub fn global_enabled(&self) -> bool {
        self.global_enabled
    }

    pub fn set_global_members(&mut self, members: BTreeSet<ChannelId>) {
        self.global_members = members;
        if self.global_members.is_empty() {
            self.global_enabled = false;
        }
        self.free_fader = self.global_enabled;
    }

    /// Turn the global `F` master on or off.  Off deletes the free
    /// group: memberships are not kept for a later press.  The served
    /// `0x000f` record follows the requested state even with no
    /// members (the host default); effective engagement still needs
    /// at least one member.
    pub fn set_global_enabled(&mut self, on: bool) {
        if !on {
            self.global_members.clear();
        }
        self.free_fader = on;
        self.global_enabled = on && !self.global_members.is_empty();
    }

    /// Shift-click one strip.  The first member turns the global master on;
    /// removing the last member turns it off.
    pub fn toggle_global_member(&mut self, channel: ChannelId) -> bool {
        let added = if self.global_members.remove(&channel) {
            if self.global_members.is_empty() {
                self.global_enabled = false;
            }
            false
        } else {
            self.global_members.insert(channel);
            self.global_enabled = true;
            true
        };
        self.free_fader = self.global_enabled;
        added
    }

    /// The Mute Global master enable flag (block-3 `0x0001`).
    pub fn mute_global_enabled(&self) -> bool {
        self.mute_global_enabled
    }

    /// The Solo Global master enable flag (block-3 `0x0002`).
    pub fn solo_global_enabled(&self) -> bool {
        self.solo_global_enabled
    }

    /// The mute members held while the master is suspended.
    pub fn mute_global_members(&self) -> &BTreeSet<ChannelId> {
        &self.mute_global_members
    }

    /// The solo members held while the master is suspended.
    pub fn solo_global_members(&self) -> &BTreeSet<ChannelId> {
        &self.solo_global_members
    }

    /// Set the Mute Global master flag and its held member set.  The
    /// caller fans the mute state out to the device; an empty set may
    /// stay engaged (the master can be switched off while empty).
    pub fn set_mute_global(&mut self, on: bool, members: BTreeSet<ChannelId>) {
        self.mute_global_enabled = on;
        self.mute_global_members = members;
    }

    /// Set the Solo Global master flag and its held member set.
    pub fn set_solo_global(&mut self, on: bool, members: BTreeSet<ChannelId>) {
        self.solo_global_enabled = on;
        self.solo_global_members = members;
    }

    /// Set one channel's membership in a stored fader group.
    ///
    /// The Remote client sends fader property 2 for every member: bits 12..15
    /// are Fader Groups 1..4.  The mask selects the group that follows a
    /// fader move; the block-3 flag (`0x000b`..`0x000e`) reports the group as
    /// enabled and excludes stored members from the free group.
    pub fn set_fader_member(&mut self, group: usize, channel: ChannelId, member: bool) {
        if group >= GROUP_COUNT {
            return;
        }
        let set = &mut self.members[GroupKind::Fader.index()][group];
        if member {
            set.insert(channel);
        } else {
            set.remove(&channel);
        }
    }

    /// Set one channel's quick-group membership from the client's group bit.
    ///
    /// The Remote client sends fader property 2 for every member: bit 16 is
    /// the free fader group.  The first member turns the global master on;
    /// removing the last member turns it off.
    pub fn set_global_member(&mut self, channel: ChannelId, member: bool) {
        if member {
            self.global_members.insert(channel);
            self.global_enabled = true;
        } else if self.global_members.remove(&channel) && self.global_members.is_empty() {
            self.global_enabled = false;
        }
        // The served free flag follows the master on every path, so
        // a property-2 write and a shift-click serve the same state.
        self.free_fader = self.global_enabled;
    }

    /// The other global members in the same row as `channel`.
    pub fn global_peers(
        &self,
        family: crate::mixer_model::Family,
        channel: ChannelId,
    ) -> BTreeSet<ChannelId> {
        if !self.global_enabled || !self.global_members.contains(&channel) {
            return BTreeSet::new();
        }
        self.global_members
            .iter()
            .copied()
            .filter(|member| member.family == family && *member != channel)
            .collect()
    }

    /// The block-3 group flag records.  A disabled group serves 0.
    /// The two global masters (`0x0001` mute, `0x0002` solo) ride here too,
    /// so the served flag follows the host master state for every client.
    pub fn block3_records(&self) -> Vec<(u16, f32)> {
        let mut records = Vec::with_capacity(15);
        records.push((0x0001, if self.mute_global_enabled { 1.0 } else { 0.0 }));
        records.push((0x0002, if self.solo_global_enabled { 1.0 } else { 0.0 }));
        for kind in GroupKind::ALL {
            for group in 0..GROUP_COUNT {
                if let Some(property) = kind.flag_property(group) {
                    records.push((property, if self.flag(kind, group) { 1.0 } else { 0.0 }));
                }
            }
        }
        records.push((0x000f, if self.free_fader { 1.0 } else { 0.0 }));
        records
    }

    pub fn to_documents(&self) -> Vec<GroupDocument> {
        let mut documents = Vec::new();
        for kind in GroupKind::ALL {
            for group in 0..GROUP_COUNT {
                let members = self.members[kind.index()][group]
                    .iter()
                    .map(|channel| GroupMemberDocument {
                        family: match channel.family {
                            crate::mixer_model::Family::Input => 0,
                            crate::mixer_model::Family::Playback => 1,
                            crate::mixer_model::Family::Output => 2,
                        },
                        port: channel.port.0,
                        lane: channel.lane,
                    })
                    .collect();
                documents.push(GroupDocument {
                    kind: kind.index() as u8,
                    group: group as u8,
                    enabled: self.flag(kind, group),
                    members,
                });
            }
        }
        documents
    }

    pub fn from_documents(documents: &[GroupDocument]) -> Self {
        let mut groups = Self::default();
        for document in documents {
            let Some(kind) = GroupKind::from_index(document.kind as usize) else {
                continue;
            };
            let group = document.group as usize;
            if group >= GROUP_COUNT {
                continue;
            }
            groups.set_flag(kind, group, document.enabled);
            let members = document
                .members
                .iter()
                .filter_map(|member| {
                    let family = match member.family {
                        0 => crate::mixer_model::Family::Input,
                        1 => crate::mixer_model::Family::Playback,
                        2 => crate::mixer_model::Family::Output,
                        _ => return None,
                    };
                    Some(ChannelId::new(family, member.port, member.lane))
                })
                .collect();
            groups.set_members(kind, group, members);
        }
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer_model::Family;

    #[test]
    fn flag_properties_map_to_the_three_group_kinds() {
        assert_eq!(
            GroupKind::from_flag_property(0x0003),
            Some((GroupKind::Mute, 0))
        );
        assert_eq!(
            GroupKind::from_flag_property(0x0007),
            Some((GroupKind::Solo, 0))
        );
        assert_eq!(
            GroupKind::from_flag_property(0x000b),
            Some((GroupKind::Fader, 0))
        );
        assert_eq!(
            GroupKind::from_flag_property(0x000e),
            Some((GroupKind::Fader, 3))
        );
        assert_eq!(GroupKind::from_flag_property(0x000f), None);
    }

    #[test]
    fn an_enabled_group_overrides_only_its_members() {
        let a = ChannelId::new(Family::Input, 0, 0);
        let b = ChannelId::new(Family::Input, 0, 1);
        let mut groups = Groups::default();
        groups.set_members(GroupKind::Mute, 0, BTreeSet::from([a]));
        assert!(!groups.mute_override(a));
        groups.set_flag(GroupKind::Mute, 0, true);
        assert!(groups.mute_override(a));
        assert!(!groups.mute_override(b));
        assert!(!groups.solo_override(a));
    }

    #[test]
    fn the_documents_round_trip() {
        let a = ChannelId::new(Family::Playback, 3, 1);
        let mut groups = Groups::default();
        groups.set_members(GroupKind::Solo, 2, BTreeSet::from([a]));
        groups.set_flag(GroupKind::Solo, 2, true);
        let restored = Groups::from_documents(&groups.to_documents());
        assert_eq!(restored, groups);
    }

    fn free_flag(groups: &Groups) -> f32 {
        groups
            .block3_records()
            .into_iter()
            .find(|(property, _)| *property == 0x000f)
            .map(|(_, value)| value)
            .expect("the free-group flag record")
    }

    #[test]
    fn the_free_group_flag_follows_the_global_master() {
        let member = ChannelId::new(Family::Output, 4, 0);
        let mut groups = Groups::default();
        assert_eq!(free_flag(&groups), 0.0);

        groups.toggle_global_member(member);
        assert!(groups.global_enabled());
        assert_eq!(free_flag(&groups), 1.0);

        groups.set_global_enabled(false);
        assert!(!groups.global_enabled());
        assert_eq!(free_flag(&groups), 0.0);
        assert!(
            groups.global_members().is_empty(),
            "F off deletes the free group; nothing is kept"
        );

        groups.set_global_enabled(true);
        assert_eq!(
            free_flag(&groups),
            1.0,
            "the served record follows the request, even empty"
        );
        assert!(!groups.global_enabled(), "but engagement needs a member");

        groups.set_global_members(BTreeSet::new());
        assert!(!groups.global_enabled());
        assert_eq!(free_flag(&groups), 0.0);
    }
}
