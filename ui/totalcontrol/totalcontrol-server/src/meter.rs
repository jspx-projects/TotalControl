//! The meter frame: 64 slots of one 32-bit word each.
//!
//! A word carries a 24-bit linear peak in bits 8..31 and an 8-bit full-scale
//! count in bits 0..7.  The frame is fixed size, so the sender never
//! formats, allocates or iterates by name.

/// Meter slots in one frame.
pub const SLOTS: usize = 64;

/// Header bytes of a meter frame.
pub const HEADER_LEN: usize = 8;

/// Bytes in one meter frame.
pub const FRAME_LEN: usize = HEADER_LEN + SLOTS * 4;

/// The floor of the meter scale in dB, used for a silent slot.
pub const FLOOR_DB: f32 = -77.1;

/// Convert a level in dB to one meter word.
pub fn word(db: f32) -> u32 {
    if !(db > FLOOR_DB) {
        return 0;
    }
    let linear = 10f32.powf(db / 20.0).clamp(0.0, 1.0);
    let peak = (linear * 16_777_215.0) as u32;
    peak << 8
}

/// Convert one meter word back to a linear peak.
pub fn peak(word: u32) -> u32 {
    word >> 8
}

/// Build the payload of a meter frame: one word per slot, little-endian.
pub fn encode(words: &[u32; SLOTS]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SLOTS * 4);
    for word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_zero() {
        assert_eq!(word(-120.0), 0);
        assert_eq!(word(f32::NEG_INFINITY), 0);
    }

    #[test]
    fn full_scale_is_the_top_of_the_24_bit_field() {
        let top = word(0.0);
        assert_eq!(peak(top), 16_777_215);
        assert_eq!(top & 0xff, 0);
    }

    #[test]
    fn six_db_down_is_half_scale() {
        let half = peak(word(-6.02));
        assert!((8_000_000..=8_500_000).contains(&half), "{half}");
    }

    #[test]
    fn frame_is_fixed_size() {
        let words = [0u32; SLOTS];
        assert_eq!(encode(&words).len(), FRAME_LEN - HEADER_LEN);
    }
}
