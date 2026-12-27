//! Descriptor tables: register-to-field meaning for the packed
//! dump classes.
//!
//! One entry is `(field, register, factor)`. A receiver scans
//! fields in ascending order; the first entry whose register
//! equals the word register wins, and the stored value is the
//! signed word divided by the factor. Field 0 stores its signed
//! word verbatim. Product and version selection lives in
//! [`descriptor_set`]. The tables are the per-class tables of
//! the protocol specifications section 5; the binary bank each
//! table was transcribed from is named at each constant.
//!
//! The runtime descriptor flag bit 0 (the high-channel skip
//! rules) is set outside the transcribed banks. Layer 3 ignores
//! it and labels by first match only.

use crate::profile::DumpDecoder;

/// One descriptor row: the field a register selects, and the
/// factor the signed word is divided by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DescriptorEntry {
    pub field: u16,
    pub register: u16,
    pub factor: f32,
}

const fn e(field: u16, register: u16, factor: f32) -> DescriptorEntry {
    DescriptorEntry { field, register, factor }
}

/// UFXP_INPUT_HEAD entries.
pub const UFXP_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0xb, 0x1, 10.0), e(0x0, 0x2, 1.0), e(0xf, 0x3, 1.0), e(0x10, 0x4, 1.0), e(0x9, 0x5, 100.0), e(0x8, 0x6, 1.0), e(0x7, 0x7, 1.0), e(0x5, 0x8, 10.0), e(0x4, 0x9, 1.0), e(0xd, 0x9, 1.0), e(0xe, 0xa, 1.0), e(0x6, 0xb, 1.0)];

/// UFXP_OUTPUT_HEAD entries.
pub const UFXP_OUTPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x2, 1.0), e(0x3, 0x3, 10.0), e(0x0, 0x4, 1.0), e(0xf, 0x5, 1.0), e(0x10, 0x6, 1.0), e(0x7, 0x7, 1.0), e(0x4, 0x8, 1.0)];

/// UFXP_LOOP entries.
pub const UFXP_LOOP: &[DescriptorEntry] = &[e(0x15, 0xc, 1.0), e(0x18, 0xd, 1.0), e(0x17, 0xe, 1.0), e(0x16, 0xf, 1.0), e(0x22, 0x10, 1.0), e(0x1b, 0x11, 10.0), e(0x19, 0x12, 1.0), e(0x1a, 0x13, 10.0), e(0x1e, 0x14, 10.0), e(0x1c, 0x15, 1.0), e(0x1d, 0x16, 10.0), e(0x23, 0x17, 1.0), e(0x21, 0x18, 10.0), e(0x1f, 0x19, 1.0), e(0x20, 0x1a, 10.0), e(0x25, 0x1b, 1.0), e(0x29, 0x1c, 10.0), e(0x2a, 0x1d, 1.0), e(0x2b, 0x1e, 1.0), e(0x2c, 0x1f, 10.0), e(0x2d, 0x20, 10.0), e(0x2e, 0x21, 10.0), e(0x2f, 0x22, 10.0), e(0x24, 0x23, 1.0), e(0x26, 0x24, 10.0), e(0x27, 0x25, 10.0), e(0x28, 0x26, 10.0)];

/// UFXP_SETTINGS entries.
pub const UFXP_SETTINGS: &[DescriptorEntry] = &[e(0x2c, 0x0, 1.0), e(0x2d, 0x1, 1.0), e(0x2e, 0x2, 1.0), e(0x2f, 0x3, 1.0), e(0x34, 0x4, 100.0), e(0x31, 0x5, 1.0), e(0x32, 0x6, 1.0), e(0x33, 0x7, 1.0), e(0x30, 0x8, 1.0), e(0x35, 0x9, 10.0), e(0x36, 0xa, 1.0), e(0x37, 0xb, 1.0), e(0x38, 0xc, 10.0), e(0x39, 0xd, 100.0), e(0x3a, 0x14, 1.0), e(0x3b, 0x15, 1.0), e(0x3c, 0x16, 1000.0), e(0x3d, 0x17, 1.0), e(0x3e, 0x18, 1.0), e(0x3f, 0x19, 10.0), e(0x40, 0x1a, 100.0), e(0x1, 0x52, 1.0), e(0x22, 0x51, 1.0), e(0x1a, 0x54, 1.0), e(0x1b, 0x53, 10.0), e(0x1f, 0x55, 10.0)];

/// OUTPUT_DSP_BLOCK entries.
pub const OUTPUT_DSP_BLOCK: &[DescriptorEntry] = &[e(0x36, 0x0, 100.0), e(0x35, 0x1, 1.0), e(0x52, 0x2, 1.0), e(0x39, 0x3, 10.0), e(0x37, 0x4, 1.0), e(0x38, 0x5, 10.0), e(0x3c, 0x6, 10.0), e(0x3a, 0x7, 1.0), e(0x3b, 0x8, 10.0), e(0x3f, 0x9, 10.0), e(0x3d, 0xa, 1.0), e(0x3e, 0xb, 10.0), e(0x42, 0xc, 10.0), e(0x40, 0xd, 1.0), e(0x41, 0xe, 10.0), e(0x45, 0xf, 10.0), e(0x43, 0x10, 1.0), e(0x44, 0x11, 10.0), e(0x48, 0x12, 10.0), e(0x46, 0x13, 1.0), e(0x47, 0x14, 10.0), e(0x4b, 0x15, 10.0), e(0x49, 0x16, 1.0), e(0x4a, 0x17, 10.0), e(0x53, 0x18, 1.0), e(0x4e, 0x19, 10.0), e(0x4c, 0x1a, 1.0), e(0x4d, 0x1b, 10.0), e(0x54, 0x1c, 1.0), e(0x51, 0x1d, 10.0), e(0x4f, 0x1e, 1.0), e(0x50, 0x1f, 10.0)];

/// OUTPUT_TAILS_HIGH entries.
pub const OUTPUT_TAILS_HIGH: &[DescriptorEntry] = &[e(0x34, 0xa, 1.0), e(0x5, 0xb, 100.0)];

/// OUTPUT_TAILS_LOW entries.
pub const OUTPUT_TAILS_LOW: &[DescriptorEntry] = &[e(0x34, 0x9, 1.0), e(0x5, 0xa, 100.0)];

/// HM_INPUT_HEAD entries.
pub const HM_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0xb, 0x1, 10.0), e(0x0, 0x2, 1.0), e(0x8, 0x3, 1.0), e(0x7, 0x4, 1.0), e(0x5, 0x5, 10.0), e(0xd, 0x6, 1.0), e(0x6, 0x7, 1.0)];

/// HM_OUTPUT_HEAD entries.
pub const HM_OUTPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x2, 1.0), e(0x3, 0x3, 10.0), e(0x0, 0x4, 1.0), e(0x7, 0x5, 1.0)];

/// HM_LOOP entries.
pub const HM_LOOP: &[DescriptorEntry] = &[e(0x15, 0xa, 1.0), e(0x18, 0xb, 1.0), e(0x17, 0xc, 1.0), e(0x16, 0xd, 1.0), e(0x22, 0xe, 1.0), e(0x1b, 0xf, 10.0), e(0x19, 0x10, 1.0), e(0x1a, 0x11, 10.0), e(0x1e, 0x12, 10.0), e(0x1c, 0x13, 1.0), e(0x1d, 0x14, 10.0), e(0x23, 0x15, 1.0), e(0x21, 0x16, 10.0), e(0x1f, 0x17, 1.0), e(0x20, 0x18, 10.0), e(0x25, 0x19, 1.0), e(0x29, 0x1a, 10.0), e(0x2a, 0x1b, 1.0), e(0x2b, 0x1c, 1.0), e(0x2c, 0x1d, 10.0), e(0x2d, 0x1e, 10.0), e(0x2e, 0x1f, 10.0), e(0x2f, 0x20, 10.0), e(0x24, 0x21, 1.0), e(0x26, 0x22, 10.0), e(0x27, 0x23, 10.0), e(0x28, 0x24, 10.0)];

/// HM_SETTINGS entries.
pub const HM_SETTINGS: &[DescriptorEntry] = &[e(0x2c, 0x0, 1.0), e(0x2d, 0x1, 1.0), e(0x2e, 0x2, 1.0), e(0x2f, 0x3, 1.0), e(0x34, 0x4, 100.0), e(0x31, 0x5, 1.0), e(0x32, 0x6, 1.0), e(0x33, 0x7, 1.0), e(0x30, 0x8, 1.0), e(0x35, 0x9, 10.0), e(0x36, 0xa, 1.0), e(0x37, 0xb, 1.0), e(0x38, 0xc, 10.0), e(0x39, 0xd, 100.0), e(0x3a, 0x26, 1.0), e(0x3b, 0x27, 1.0), e(0x3c, 0x28, 100.0), e(0x3d, 0x29, 1.0), e(0x3f, 0x2a, 10.0), e(0x40, 0x2b, 100.0)];

/// HM_GATED_SETTINGS entries.
pub const HM_GATED_SETTINGS: &[DescriptorEntry] = &[e(0x1, 0x99, 1.0), e(0x11, 0x98, 0.5), e(0x1a, 0x9b, 1.0), e(0x1b, 0x9a, 10.0), e(0x1f, 0x9c, 10.0)];

/// HM_OUTPUT_TAILS entries.
pub const HM_OUTPUT_TAILS: &[DescriptorEntry] = &[e(0x34, 0x6, 1.0), e(0x5, 0x7, 100.0), e(0x4, 0x9, 1.0)];

/// HM_OUTPUT_TAIL entries.
pub const HM_OUTPUT_TAIL: &[DescriptorEntry] = &[e(0x34, 0x6, 1.0)];

/// UCXII_INPUT_HEAD entries.
pub const UCXII_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0xb, 0x1, 10.0), e(0x0, 0x2, 1.0), e(0xf, 0x3, 1.0), e(0x10, 0x5, 1.0), e(0x8, 0x6, 1.0), e(0x7, 0x7, 1.0), e(0x5, 0x8, 10.0), e(0x4, 0x9, 1.0), e(0xd, 0x9, 1.0), e(0x6, 0xa, 1.0), e(0xe, 0xb, 1.0)];

/// UCXII_OUTPUT_HEAD entries.
pub const UCXII_OUTPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x2, 1.0), e(0x3, 0x3, 10.0), e(0x0, 0x4, 1.0), e(0xf, 0x5, 1.0), e(0x10, 0x7, 1.0), e(0x7, 0x8, 1.0), e(0x4, 0x9, 1.0)];

/// UCXII_LOOP entries.
pub const UCXII_LOOP: &[DescriptorEntry] = &[e(0x15, 0xc, 1.0), e(0x18, 0xd, 1.0), e(0x17, 0xe, 1.0), e(0x16, 0xf, 1.0), e(0x22, 0x10, 1.0), e(0x1b, 0x11, 10.0), e(0x19, 0x12, 1.0), e(0x1a, 0x13, 10.0), e(0x1e, 0x14, 10.0), e(0x1c, 0x15, 1.0), e(0x1d, 0x16, 10.0), e(0x23, 0x17, 1.0), e(0x21, 0x18, 10.0), e(0x1f, 0x19, 1.0), e(0x20, 0x1a, 10.0), e(0x25, 0x1b, 1.0), e(0x29, 0x1c, 10.0), e(0x2a, 0x1d, 1.0), e(0x2b, 0x1e, 1.0), e(0x2c, 0x1f, 10.0), e(0x2d, 0x20, 10.0), e(0x2e, 0x21, 10.0), e(0x2f, 0x22, 10.0), e(0x24, 0x23, 1.0), e(0x26, 0x24, 10.0), e(0x27, 0x25, 10.0), e(0x28, 0x26, 10.0)];

/// UCXII_SETTINGS entries.
pub const UCXII_SETTINGS: &[DescriptorEntry] = &[e(0x2c, 0x3000, 1.0), e(0x2d, 0x3001, 1.0), e(0x2e, 0x3002, 1.0), e(0x2f, 0x3003, 1.0), e(0x34, 0x3004, 100.0), e(0x31, 0x3005, 1.0), e(0x32, 0x3006, 1.0), e(0x33, 0x3007, 1.0), e(0x30, 0x3008, 1.0), e(0x35, 0x3009, 10.0), e(0x36, 0x300a, 1.0), e(0x37, 0x300b, 1.0), e(0x38, 0x300c, 10.0), e(0x39, 0x300d, 100.0), e(0x3a, 0x3014, 1.0), e(0x3b, 0x3015, 1.0), e(0x3c, 0x3016, 1000.0), e(0x3d, 0x3017, 1.0), e(0x3e, 0x3018, 1.0), e(0x3f, 0x3019, 10.0), e(0x40, 0x301a, 100.0), e(0x1, 0x3053, 1.0), e(0x22, 0x3051, 1.0), e(0x1a, 0x3055, 1.0), e(0x1b, 0x3054, 10.0), e(0x1f, 0x3056, 10.0)];

/// BPFX_INPUT_HEAD entries.
pub const BPFX_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0xb, 0x1, 10.0), e(0x0, 0x2, 1.0), e(0x8, 0x3, 1.0), e(0x7, 0x4, 1.0), e(0x5, 0x5, 10.0), e(0x6, 0x6, 1.0), e(0x14, 0x7, 1.0), e(0x4, 0x7, 1.0), e(0xd, 0x8, 1.0), e(0xe, 0x9, 1.0)];

/// BPFX_OUTPUT_HEAD entries.
pub const BPFX_OUTPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x2, 1.0), e(0x3, 0x3, 10.0), e(0x0, 0x4, 1.0), e(0x7, 0x5, 1.0), e(0x34, 0x6, 1.0), e(0x5, 0x7, 100.0), e(0x4, 0x8, 1.0)];

/// UCII_INPUT_HEAD entries.
pub const UCII_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0x0, 0x1, 1.0), e(0x8, 0x2, 1.0), e(0x7, 0x3, 1.0), e(0x5, 0x4, 10.0), e(0x4, 0x5, 1.0), e(0xd, 0x5, 1.0), e(0x6, 0x6, 1.0), e(0xe, 0x7, 1.0)];

/// AES_INPUT_HEAD entries.
pub const AES_INPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x0, 1.0), e(0x0, 0x1, 1.0), e(0x8, 0x2, 1.0), e(0x7, 0x3, 1.0), e(0x5, 0x4, 10.0), e(0x14, 0x5, 1.0), e(0xd, 0x6, 1.0), e(0x6, 0x7, 1.0), e(0xe, 0x8, 1.0)];

/// SHARED_TAIL_OUTPUT_HEAD entries.
pub const SHARED_TAIL_OUTPUT_HEAD: &[DescriptorEntry] = &[e(0x2, 0x2, 1.0), e(0x0, 0x3, 1.0), e(0x7, 0x4, 1.0), e(0x4, 0x5, 1.0)];

/// SHARED_TAIL_LOOP entries.
pub const SHARED_TAIL_LOOP: &[DescriptorEntry] = &[e(0x15, 0x10, 1.0), e(0x18, 0x11, 1.0), e(0x17, 0x12, 1.0), e(0x16, 0x20, 1.0), e(0x22, 0x21, 1.0), e(0x1b, 0x22, 10.0), e(0x19, 0x23, 1.0), e(0x1a, 0x24, 10.0), e(0x1e, 0x25, 10.0), e(0x1c, 0x26, 1.0), e(0x1d, 0x27, 10.0), e(0x23, 0x28, 1.0), e(0x21, 0x29, 10.0), e(0x1f, 0x2a, 1.0), e(0x20, 0x2b, 10.0)];

/// SHARED_TAIL_SETTINGS entries.
pub const SHARED_TAIL_SETTINGS: &[DescriptorEntry] = &[e(0x22, 0x3001, 1.0), e(0x1, 0x3003, 1.0), e(0x1b, 0x3004, 10.0), e(0x1a, 0x3005, 1.0), e(0x1f, 0x3006, 10.0)];

/// The descriptor rows one dump decode labels with, split by
/// the family the receiver scans. The loop rows go into both
/// channel families. `output_dsp` rows label output-DSP words
/// only; they never label channel words.
#[derive(Clone, Debug, Default)]
pub struct DescriptorSet {
    pub input: Vec<DescriptorEntry>,
    pub output: Vec<DescriptorEntry>,
    pub settings: Vec<DescriptorEntry>,
    pub output_dsp: Vec<DescriptorEntry>,
}

fn merged(head: &[DescriptorEntry], tail: &[DescriptorEntry]) -> Vec<DescriptorEntry> {
    let mut rows: Vec<DescriptorEntry> = head.to_vec();
    rows.extend(tail.iter().copied());
    rows
}

/// The descriptor set for one packed class, product and version
/// byte. Selection laws: UCX II section 5 and 9 (UsbH19),
/// UFX II section 5 and 9 with UFX III section 6 and UFX+
/// section 6 (UfxP), DIGIFACE-USB section 5 and 9 (Hm).
/// The UCX class keeps its established compare path and
/// selects no rows here.
pub fn descriptor_set(decoder: DumpDecoder, product: u32, version: u8) -> DescriptorSet {
    use DumpDecoder::*;
    match decoder {
        UcxUfx => DescriptorSet::default(),
        UsbH19 => match product {
            0x25 => {
                let gated = version > 0x1b;
                DescriptorSet {
                    input: merged(UCXII_INPUT_HEAD, UCXII_LOOP),
                    output: if gated {
                        merged(&merged(UCXII_OUTPUT_HEAD, UCXII_LOOP), OUTPUT_TAILS_HIGH)
                    } else {
                        merged(UCXII_OUTPUT_HEAD, UCXII_LOOP)
                    },
                    settings: UCXII_SETTINGS.to_vec(),
                    output_dsp: if gated { OUTPUT_DSP_BLOCK.to_vec() } else { Vec::new() },
                }
            }
            0x2b => DescriptorSet {
                input: merged(BPFX_INPUT_HEAD, UCXII_LOOP),
                output: merged(BPFX_OUTPUT_HEAD, UCXII_LOOP),
                settings: UCXII_SETTINGS.to_vec(),
                output_dsp: OUTPUT_DSP_BLOCK.to_vec(),
            },
            0x24 => DescriptorSet {
                input: merged(UCII_INPUT_HEAD, SHARED_TAIL_LOOP),
                output: merged(SHARED_TAIL_OUTPUT_HEAD, SHARED_TAIL_LOOP),
                settings: SHARED_TAIL_SETTINGS.to_vec(),
                output_dsp: Vec::new(),
            },
            0x26 => DescriptorSet {
                input: merged(AES_INPUT_HEAD, SHARED_TAIL_LOOP),
                output: merged(SHARED_TAIL_OUTPUT_HEAD, SHARED_TAIL_LOOP),
                settings: SHARED_TAIL_SETTINGS.to_vec(),
                output_dsp: Vec::new(),
            },
            0x22 | 0x23 => DescriptorSet {
                input: merged(&UCII_INPUT_HEAD[..6], SHARED_TAIL_LOOP),
                output: merged(SHARED_TAIL_OUTPUT_HEAD, SHARED_TAIL_LOOP),
                settings: SHARED_TAIL_SETTINGS.to_vec(),
                output_dsp: Vec::new(),
            },
            _ => DescriptorSet::default(),
        },
        UfxP => {
            let bumped = |rows: &[DescriptorEntry], from: usize, to: usize| -> Vec<DescriptorEntry> {
                rows.iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        if (from..=to).contains(&index) {
                            DescriptorEntry { register: entry.register + 1, ..*entry }
                        } else {
                            *entry
                        }
                    })
                    .collect()
            };
            let (input, output, tails): (Vec<DescriptorEntry>, Vec<DescriptorEntry>, &[DescriptorEntry]) =
                if product == 0x28 {
                    (
                        merged(&bumped(UFXP_INPUT_HEAD, 4, 12), &bumped(UFXP_LOOP, 0, 26)),
                        merged(&bumped(UFXP_OUTPUT_HEAD, 4, 6), &bumped(UFXP_LOOP, 0, 26)),
                        OUTPUT_TAILS_HIGH,
                    )
                } else {
                    (
                        merged(UFXP_INPUT_HEAD, UFXP_LOOP),
                        merged(UFXP_OUTPUT_HEAD, UFXP_LOOP),
                        OUTPUT_TAILS_LOW,
                    )
                };
            let gated = match product {
                0x28 => version > 9,
                0x1c => version > 0x2e,
                0x1f => version > 0x0e,
                _ => false,
            };
            DescriptorSet {
                input,
                output: if gated { merged(&output, tails) } else { output },
                settings: UFXP_SETTINGS.to_vec(),
                output_dsp: if gated { OUTPUT_DSP_BLOCK.to_vec() } else { Vec::new() },
            }
        }
        Hm => {
            let base = DescriptorSet {
                input: merged(HM_INPUT_HEAD, HM_LOOP),
                output: merged(HM_OUTPUT_HEAD, HM_LOOP),
                settings: HM_SETTINGS.to_vec(),
                output_dsp: Vec::new(),
            };
            if product == 8 {
                if version < 0x35 {
                    DescriptorSet {
                        settings: merged(&base.settings, HM_GATED_SETTINGS),
                        ..base
                    }
                } else {
                    DescriptorSet {
                        output: merged(&base.output, HM_OUTPUT_TAILS),
                        output_dsp: OUTPUT_DSP_BLOCK.to_vec(),
                        ..base
                    }
                }
            } else if version >= 0x20 {
                DescriptorSet {
                    output: merged(&base.output, HM_OUTPUT_TAIL),
                    output_dsp: OUTPUT_DSP_BLOCK.to_vec(),
                    ..base
                }
            } else {
                base
            }
        }
    }
}
