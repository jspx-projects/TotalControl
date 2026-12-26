//! The one place where output numbering is translated.
//!
//! Three numberings exist for output pairs and channels:
//!
//! - **Internal**: scene arrays. Pair 0 is the first pair in the
//!   device profile's internal order (Phones on the UCX).
//! - **Display**: the wire order. Pair 0 is AN 1/2 on the UCX.
//! - **Destination block**: the physical matrix block in a cell
//!   key, `2 + display channel`. Destination 0 is the Main bus.
//!
//! Wire assignment values (block-3 `0x0011`..`0x0016`) are base
//! display channels, not pairs.
//!
//! Every conversion between these numberings goes through
//! [`DisplayOrder`]. Call sites never re-derive a permutation.

/// The pseudo-pair selecting the Main bus (destination 0) instead of
/// a hardware output pair. Used as a send destination argument on
/// both sides of the link.
pub const MAIN_PAIR: usize = usize::MAX;

/// Display-pair to internal-pair permutation for one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOrder {
    /// `pairs[display_pair] = internal_pair`.
    pairs: Vec<usize>,
}

impl DisplayOrder {
    pub fn from_pairs(pairs: Vec<usize>) -> Self {
        DisplayOrder { pairs }
    }

    /// The display order of a served model name.
    pub fn for_model(model: &str) -> Self {
        DisplayOrder::from_pairs(crate::project::display_order(model))
    }

    /// The display order for one served unit, resolved by profile id
    /// when the peer served one.
    pub fn for_profile(
        profile: Option<totalcontrol_core::profile::ProfileId>,
        model: &str,
    ) -> Self {
        DisplayOrder::from_pairs(crate::project::display_order_for(profile, model))
    }

    /// The permutation itself: `pairs()[display_pair] = internal_pair`.
    pub fn pairs(&self) -> &[usize] {
        &self.pairs
    }

    /// Display pair to internal pair.
    pub fn internal_pair(&self, display_pair: usize) -> usize {
        self.pairs.get(display_pair).copied().unwrap_or(display_pair)
    }

    /// Internal pair to display pair.
    pub fn display_pair(&self, internal_pair: usize) -> usize {
        self.pairs
            .iter()
            .position(|&p| p == internal_pair)
            .unwrap_or(internal_pair)
    }

    /// Display channel to internal channel.
    pub fn internal_channel(&self, display_channel: usize) -> usize {
        self.internal_pair(display_channel / 2) * 2 + display_channel % 2
    }

    /// Internal channel to display channel.
    pub fn display_channel(&self, internal_channel: usize) -> usize {
        self.display_pair(internal_channel / 2) * 2 + internal_channel % 2
    }

    /// Internal pair and side to the physical destination block
    /// (0-based; the wire destination byte is this plus 2). The
    /// Main pseudo-pair maps to block 0 of the Main row's pair,
    /// whose wire record is built by `main_cell_record` instead:
    /// callers must special-case [`MAIN_PAIR`] before using this.
    pub fn dest_block(&self, internal_pair: usize, side: usize) -> usize {
        if internal_pair == MAIN_PAIR {
            return side.min(1);
        }
        self.display_pair(internal_pair) * 2 + side.min(1)
    }

    /// Internal pair to the wire assignment value: the base display
    /// channel, or -1 for no assignment.
    pub fn assignment_wire(&self, internal_pair: Option<usize>) -> f32 {
        match internal_pair {
            Some(pair) if pair != MAIN_PAIR => {
                self.display_channel(pair * 2) as f32
            }
            _ => -1.0,
        }
    }

    /// Wire assignment value (base display channel) to the internal
    /// pair. Negative values carry no assignment.
    pub fn assignment_pair(&self, wire: f32) -> Option<usize> {
        if wire < 0.0 {
            None
        } else {
            Some(self.internal_channel(wire.round() as usize) / 2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ucx_permutation_round_trips() {
        // UCX display order: AN, AN, AN, Phones, then the rest.
        let order = DisplayOrder::for_model("Fireface UCX");
        for display in 0..9 {
            let internal = order.internal_pair(display);
            assert_eq!(order.display_pair(internal), display);
            assert_eq!(order.internal_channel(display * 2), internal * 2);
            assert_eq!(order.display_channel(internal * 2), display * 2);
        }
        // Display pair 3 is Phones, internal pair 0.
        assert_eq!(order.internal_pair(3), 0);
        assert_eq!(order.display_pair(0), 3);
        assert_eq!(order.dest_block(0, 1), 7);
        // Assignments travel as base display channels.
        assert_eq!(order.assignment_wire(Some(0)), 6.0);
        assert_eq!(order.assignment_pair(6.0), Some(0));
        assert_eq!(order.assignment_pair(-1.0), None);
        assert_eq!(order.assignment_wire(None), -1.0);
    }
}
