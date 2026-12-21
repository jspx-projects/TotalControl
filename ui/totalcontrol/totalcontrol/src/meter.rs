//! The meter frame: three banks of one slot per channel, one 32-bit word
//! each.
//!
//! A word carries a 12-bit RMS level in bits 20..31, a 12-bit peak level in
//! bits 8..19 and an over flag in bits 0..7. Both levels are signed 12-bit
//! codes with a bias of `0x800` and a step of 0.1 dB:
//!
//! ```text
//! dB   = (code - 2048) * 0.1
//! code = round(dB * 10) + 2048
//! ```
//!
//! The RMS code is sine-normalised: it adds 3.01 dB to the true RMS so a
//! full-scale sine reads 0.0 dBFS. Code `0x030` is the silent sentinel at
//! -200.0 dBFS. The host sends an over *flag*, not the device's full-scale
//! sample count.
//!
//! The layout and law were verified against TotalMix Remote 2.0 and the
//! TotalMix FX host; see `tools/tm-meter-decode.c`.

/// Meter banks in one frame: input, playback, output.
pub const BANKS: usize = 3;

/// Slots in one bank.
pub const BANK_SLOTS: usize = 20;

/// Meter slots in the three banks.
pub const SLOTS: usize = BANKS * BANK_SLOTS;

/// Header bytes of a meter frame.
pub const HEADER_LEN: usize = 8;

/// Bytes in one meter frame: three banks plus the empty final bank.
pub const FRAME_LEN: usize = HEADER_LEN + BANKS * (4 + BANK_SLOTS * 4) + 4;

/// The lowest level the frame carries; anything at or below it is silence.
pub const FLOOR_DB: f32 = -200.0;

/// The silent slot code, `(0x030 - 0x800) * 0.1 = -200.0` dBFS.
pub const SILENT_CODE: u32 = 0x030;

/// Level step in dB per code.
pub const STEP_DB: f32 = 0.1;

/// Code of 0 dBFS.
pub const BIAS: i32 = 0x800;

/// Sine normalisation added to the true RMS.
pub const SINE_NORM_DB: f32 = 3.010_300;

/// The overload peak threshold and its law, shared with the link meter
/// frame and the GUI fader fallback (one definition, every producer).
pub use totalcontrol_link::payload::{meter_over, OVR_PEAK_DB};

const CODE_MAX: i32 = 0xfff;

fn level_code(db: f32) -> u32 {
    if !db.is_finite() || db <= FLOOR_DB {
        return SILENT_CODE;
    }
    let raw = (db / STEP_DB).round() as i32 + BIAS;
    raw.clamp(0, CODE_MAX) as u32
}

/// Encode one slot from the true RMS in dB, the peak in dB and the over flag.
pub fn word(rms_db: f32, peak_db: f32, over: bool) -> u32 {
    // The floor is a property of the true level, not of the normalised
    // code, so silence is the sentinel in both fields.
    let rms = if rms_db.is_finite() && rms_db > FLOOR_DB {
        level_code(rms_db + SINE_NORM_DB)
    } else {
        SILENT_CODE
    };
    let peak = level_code(peak_db);
    (rms << 20) | (peak << 8) | u32::from(over)
}

/// The sine-normalised RMS in dB that a word carries.
pub fn rms_db(word: u32) -> f32 {
    (((word >> 20) & 0xfff) as i32 - BIAS) as f32 * STEP_DB
}

/// The peak in dB that a word carries.
pub fn peak_db(word: u32) -> f32 {
    (((word >> 8) & 0xfff) as i32 - BIAS) as f32 * STEP_DB
}

/// Whether a word carries the over flag.
pub fn over(word: u32) -> bool {
    word & 0xff != 0
}

/// Build the payload of a meter frame: three banks of 20 slots and an
/// empty final bank.
pub fn encode(words: &[u32; SLOTS]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME_LEN - HEADER_LEN);
    for bank in 0..BANKS {
        out.extend_from_slice(&(BANK_SLOTS as u32).to_le_bytes());
        for word in &words[bank * BANK_SLOTS..(bank + 1) * BANK_SLOTS] {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_the_sentinel() {
        let w = word(f32::NEG_INFINITY, f32::NEG_INFINITY, false);
        assert_eq!((w >> 8) & 0xfff, SILENT_CODE);
        assert_eq!((w >> 20) & 0xfff, SILENT_CODE);
        assert_eq!(rms_db(w), -200.0);
        assert_eq!(peak_db(w), -200.0);
        assert_eq!(word(-201.0, -250.0, false), w);
    }

    #[test]
    fn full_scale_sine_is_zero_rms_and_zero_peak() {
        // A 0 dBFS sine has a -3.01 dBFS true RMS and a 0 dBFS peak.
        let w = word(-3.010_300, 0.0, false);
        assert_eq!(rms_db(w), 0.0);
        assert_eq!(peak_db(w), 0.0);
        assert_eq!(over(w), false);
    }

    #[test]
    fn zero_dbfs_square_reads_plus_three() {
        // A 0 dBFS square has a 0 dBFS true RMS; the sine normalisation
        // reports it 3.01 dB high.
        let w = word(0.0, 0.0, false);
        assert_eq!(rms_db(w), 3.0);
        assert_eq!(peak_db(w), 0.0);
    }

    #[test]
    fn half_scale_is_minus_six() {
        let w = word(-9.030_900, -6.020_600, false);
        assert_eq!(rms_db(w), -6.0);
        assert_eq!(peak_db(w), -6.0);
    }

    #[test]
    fn over_flag_is_a_boolean() {
        assert_eq!(over(word(-20.0, -20.0, false)), false);
        assert_eq!(over(word(-20.0, -20.0, true)), true);
    }

    #[test]
    fn round_trip_in_hundredths() {
        for code in [900, 1431, 2048, 2100] {
            let db = (code as i32 - BIAS) as f32 * STEP_DB;
            let w = word(db - SINE_NORM_DB, db, false);
            assert_eq!((w >> 20) & 0xfff, code, "rms {db}");
            assert_eq!((w >> 8) & 0xfff, code, "peak {db}");
        }
    }

    #[test]
    fn frame_is_fixed_size() {
        let words = [0u32; SLOTS];
        assert_eq!(encode(&words).len(), FRAME_LEN - HEADER_LEN);
        assert_eq!(FRAME_LEN, 264);
    }

    #[test]
    fn frame_has_three_banks_and_an_empty_final_bank() {
        let words = [0u32; SLOTS];
        let body = encode(&words);
        let count = |offset: usize| {
            u32::from_le_bytes([
                body[offset],
                body[offset + 1],
                body[offset + 2],
                body[offset + 3],
            ])
        };
        assert_eq!(count(0), 20);
        assert_eq!(count(84), 20);
        assert_eq!(count(168), 20);
        assert_eq!(count(252), 0);
        assert_eq!(body.len(), 256);
    }
}
