//! Key construction for the Remote state records.
//!
//! Every key is computable from the parameter: a channel record and an output
//! fader use one formula, a mixer cell uses another.  See
//! `docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md` §4.11.

use crate::record::Key;

/// The two-bit block index inside an element or key.
pub const BLOCK_INPUT: u8 = 0;
pub const BLOCK_PLAYBACK: u8 = 1;
pub const BLOCK_OUTPUT: u8 = 2;
pub const BLOCK_FADER: u8 = 4;

/// Number of set bits of `value`, modulo two.
pub fn parity(value: u16) -> u8 {
    (value.count_ones() & 1) as u8
}

/// The group constant of a block.
fn block_constant(block: u8) -> u8 {
    match block {
        BLOCK_INPUT | BLOCK_FADER => 1,
        _ => 0,
    }
}

/// The record group of a channel record or an output fader.
pub fn group(block: u8, channel: u8, property: u16) -> u8 {
    block_constant(block) ^ parity(channel as u16) ^ parity(property)
}

/// The key of a channel record: `<property> <element>`.
///
/// `element` is `group << 15 | block << 12 | channel << 4 | kind`.
pub fn channel_key(block: u8, channel: u8, property: u16, kind: u8) -> Key {
    let group = group(block, channel, property);
    let element =
        ((group as u16) << 15) | ((block as u16) << 12) | ((channel as u16) << 4) | kind as u16;
    let [prop_lo, prop_hi] = property.to_le_bytes();
    let [elem_lo, elem_hi] = element.to_le_bytes();
    [prop_lo, prop_hi, elem_lo, elem_hi]
}

/// The key of an output fader: `00 00 <channel> <0x42 | group << 7>`.
pub fn fader_key(channel: u8, field: u8) -> Key {
    let property = field as u16;
    let group = group(BLOCK_FADER, channel, property);
    let kind = 0x42 | (group << 7);
    [field, 0, channel, kind]
}

/// The client form of an output fader key: `00 <dest> <channel> <0x42 | group << 7>`.
///
/// The destination is the selected submix at the time of the write.  A click
/// carries the clicked output's destination, which selects that submix.
/// The group bit is the odd-parity bit of the whole four-byte key, so the
/// destination byte enters the fold: the client form does not in general
/// carry the state form's kind byte (§4.10, §4.11).
pub fn fader_set_key(dest: u8, channel: u8, field: u8) -> Key {
    let group = group(BLOCK_FADER, channel, field as u16) ^ parity(dest as u16);
    let kind = 0x42 | (group << 7);
    [field, dest, channel, kind]
}

/// The record group of a mixer cell.  The group bit is the odd-parity bit
/// of the whole key, not a semantic field.
pub fn cell_group(src: u8, dest: u8, source_block: u8, field: u8) -> u8 {
    parity(src as u16) ^ parity(dest as u16) ^ (source_block & 1) ^ parity(field as u16)
}

/// The key of a mixer cell: `00 <dest> <src> <0x40 | group << 7 | source_block>`.
///
/// `src` and `dest` are mono channel indices.  `source_block` selects the
/// source family: 0 = hardware input, 1 = software playback.
pub fn cell_key(src: u8, dest: u8, field: u8, source_block: u8) -> Key {
    let group = cell_group(src, dest, source_block, field);
    let kind = 0x40 | (group << 7) | (source_block & 1);
    [field, dest, src, kind]
}

/// Whether a mixer key belongs to the cell family, and which source block
/// it addresses.  `None` for a channel or fader key.
pub fn cell_source_block(key: &Key) -> Option<u8> {
    let kind = key[3] & 0x7f;
    (kind == 0x40 || kind == 0x41).then_some(kind & 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records taken from a captured blob of the same unit.
    #[test]
    fn known_keys_match_the_capture() {
        assert_eq!(
            channel_key(BLOCK_INPUT, 0, 0x0002, 0),
            [0x02, 0, 0x00, 0x00]
        );
        assert_eq!(
            channel_key(BLOCK_INPUT, 8, 0x0002, 0),
            [0x02, 0, 0x80, 0x80]
        );
        assert_eq!(
            channel_key(BLOCK_OUTPUT, 2, 0x0011, 0),
            [0x11, 0, 0x20, 0xa0]
        );
        assert_eq!(fader_key(8, 0), [0x00, 0x00, 0x08, 0x42]);
        assert_eq!(fader_key(12, 0), [0x00, 0x00, 0x0c, 0xc2]);
        // The client form recomputes the parity bit with the destination
        // byte in the fold (spec section 4.10): output 12 at destination
        // 14 is set as 00 0e 0c 42 and served as 00 00 0c c2.
        assert_eq!(fader_set_key(14, 12, 0), [0x00, 0x0e, 0x0c, 0x42]);
        assert_eq!(fader_set_key(14, 6, 0), [0x00, 0x0e, 0x06, 0x42]);
        assert_eq!(fader_set_key(0, 12, 0), [0x00, 0x00, 0x0c, 0xc2]);
        assert_eq!(fader_key(6, 1), [0x01, 0x00, 0x06, 0x42]);
        assert_eq!(cell_key(8, 10, 0, 0), [0x00, 0x0a, 0x08, 0xc0]);
        assert_eq!(cell_key(0, 10, 0, 0), [0x00, 0x0a, 0x00, 0x40]);
        // Input 4 and input 5 into output channel 14, from the set-frame
        // capture: the two sources of a pair sit in opposite groups.
        assert_eq!(cell_key(4, 14, 0, 0), [0x00, 0x0e, 0x04, 0x40]);
        assert_eq!(cell_key(5, 14, 0, 0), [0x00, 0x0e, 0x05, 0xc0]);
        // Playback 0 into output channel 10; source block 1 sets bit 0.
        assert_eq!(cell_key(0, 10, 0, 1), [0x00, 0x0a, 0x00, 0xc1]);
    }

    #[test]
    fn the_cell_kind_holds_the_source_block() {
        assert_eq!(cell_source_block(&cell_key(3, 6, 0, 0)), Some(0));
        assert_eq!(cell_source_block(&cell_key(3, 6, 0, 1)), Some(1));
        assert_eq!(cell_source_block(&[0x00, 0x00, 0x00, 0x42]), None);
        assert_eq!(cell_source_block(&[0x02, 0x00, 0x40, 0x80]), None);
    }

    #[test]
    fn parity_is_the_bit_count_modulo_two() {
        assert_eq!(parity(0), 0);
        assert_eq!(parity(1), 1);
        assert_eq!(parity(3), 0);
        assert_eq!(parity(7), 1);
        assert_eq!(parity(0x0111), 1);
    }

    #[test]
    fn the_group_alternates_with_the_channel() {
        let a = channel_key(BLOCK_INPUT, 0, 0x0002, 0);
        let b = channel_key(BLOCK_INPUT, 1, 0x0002, 0);
        assert_eq!(a[3] & 0x80, 0);
        assert_eq!(b[3] & 0x80, 0x80);
    }

    #[test]
    fn a_fader_volume_and_its_pan_sit_in_opposite_groups() {
        for channel in 0..18u8 {
            let volume = fader_key(channel, 0)[3] >> 7;
            let pan = fader_key(channel, 1)[3] >> 7;
            assert_ne!(volume, pan, "channel {channel}");
        }
    }

    #[test]
    fn every_client_fader_key_has_odd_parity() {
        for dest in 0..20u8 {
            for channel in 0..18u8 {
                for field in 0..3u8 {
                    let key = fader_set_key(dest, channel, field);
                    let bits: u32 = key.iter().map(|byte| byte.count_ones()).sum();
                    assert_eq!(bits & 1, 1, "{key:02x?}");
                }
            }
        }
    }

    #[test]
    fn the_channel_field_is_the_element_low_byte_for_a_fader() {
        let key = fader_key(17, 0);
        assert_eq!(key[2], 17);
    }
}
