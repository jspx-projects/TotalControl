//! Packed-class runtime send laws: the word production behind normal
//! mixer operation on the UsbH19, UfxP and Hm classes.
//!
//! One generic law serves every packed class. The generic laws take
//! parameter values only: a strip layout, a word form, descriptor
//! tables, field bounds and channel limits. The class-input
//! functions (`input_strip_params`, `output_strip_params`,
//! `playback_strip_params`, `output_dsp_params`, `settings_params`,
//! `selector_base`, `matrix_ring_form`, `name_tail_words_for`,
//! `hm_queue_params`) are the only place a product, firmware
//! version or capability bit selects those values. Laws:
//! FIREFFACE-UCX-II-PROTOCOL-SPEC sections 6 and 9 (UsbH19),
//! FIREFFACE-UFX-II-PROTOCOL-SPEC sections 6 and 9 (UfxP),
//! DIGIFACE-USB-PROTOCOL-SPEC sections 6 and 9 (Hm).
//!
//! Preconditions the caller owns: no word is produced for a flush
//! while the class startup countdown is nonzero ([`CountdownGate`]),
//! and a cell's dirty flag clears only when its word sends
//! successfully.

use crate::profile::DumpDecoder;

use super::descriptors::{flag_bit0_threshold, DescriptorEntry, FLAG_BIT0_FIELDS};

/// Round half away from zero, as every packed payload law states:
/// add 0.5 to a positive value, subtract 0.5 from a non-positive
/// value, then truncate toward zero.
pub fn round_half_away(value: f32) -> i32 {
    if value <= 0.0 {
        (value - 0.5) as i32
    } else {
        (value + 0.5) as i32
    }
}

/// The low-16-bit payload of one cell: the cell value times its
/// descriptor factor, rounded half away from zero.
pub fn scaled_payload(cell: f32, factor: f32) -> u16 {
    (round_half_away(cell * factor) as u32 & 0xffff) as u16
}

/// The startup-countdown write gate. While the countdown word is
/// nonzero the flush produces no words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CountdownGate(pub u32);

impl CountdownGate {
    /// A gate holding the given countdown value.
    pub fn new(countdown: u32) -> Self {
        Self(countdown)
    }

    /// True while the countdown is zero and writes may proceed.
    pub fn writes_allowed(&self) -> bool {
        self.0 == 0
    }

    /// Replace the countdown value.
    pub fn set(&mut self, countdown: u32) {
        self.0 = countdown;
    }

    /// Advance the countdown by one poll tick, saturating at zero.
    /// The reference host decrements the countdown word once per
    /// poll dispatch; a zero countdown stays zero.
    pub fn tick(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }
}

/// The Hm startup-countdown seed for one product: product 7 seeds
/// 10, products 9, 32 and 44 seed 0, and every other product seeds
/// 14. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn hm_countdown_seed(product: u32) -> u32 {
    match product {
        7 => 10,
        9 | 32 | 44 => 0,
        _ => 14,
    }
}

/// The width at which one packed word packs its element address
/// and payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackedWordForm {
    /// Element in bits 16..31, payload in the low 16 bits.
    Full16,
    /// Element shifted by 15 bits, payload keeps its low 15 bits.
    Low15,
}

/// The class-input word form of one product and firmware value.
/// Hm product 8 at a firmware value above `0x34`, other than the
/// no-dump value 1000, packs at 15 bits; every other packed class
/// and product packs at 16 bits.
fn word_form(decoder: DumpDecoder, product: u32, firmware: u16) -> PackedWordForm {
    if decoder == DumpDecoder::Hm && product == 8 && firmware > 0x34 && firmware != 1000 {
        PackedWordForm::Low15
    } else {
        PackedWordForm::Full16
    }
}

/// The element stride of one packed class: UsbH19 `0x40`, UfxP
/// `0x30`, Hm `0x26`, UcxUfx `0x100` (products 4 and `0x0a` only:
/// element = block times `0x100` plus register). `None` for the
/// Df class, which states no packed word law.
pub fn element_stride(decoder: DumpDecoder) -> Option<u32> {
    match decoder {
        DumpDecoder::UsbH19 => Some(0x40),
        DumpDecoder::UfxP => Some(0x30),
        DumpDecoder::Hm => Some(0x26),
        DumpDecoder::UcxUfx => Some(0x100),
        DumpDecoder::Df => None,
    }
}

/// Whether one UcxUfx product routes through the generic packed
/// backend: products 4 (UFX) and `0x0a` (Fireface 802). Product 6
/// (UCX) keeps its word-pair backend.
pub fn ucxufx_packed_product(product: u32) -> bool {
    matches!(product, 4 | 0x0a)
}

/// Where a strip family's channel elements sit: a base element
/// plus the channel index times a channel stride. An element
/// address is `base + channel * stride + register`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StripLayout {
    pub base_element: u32,
    pub channel_stride: u32,
}

/// The input layout of one packed class: base element 0, channel
/// stride equal to the class element stride.
pub fn input_layout(decoder: DumpDecoder) -> Option<StripLayout> {
    Some(StripLayout {
        base_element: 0,
        channel_stride: element_stride(decoder)?,
    })
}

/// The output layout of one packed class: base element input
/// count times the class stride, channel stride equal to the
/// class stride.
pub fn output_layout(decoder: DumpDecoder, input_count: usize) -> Option<StripLayout> {
    Some(StripLayout {
        base_element: input_count as u32 * element_stride(decoder)?,
        channel_stride: element_stride(decoder)?,
    })
}

/// The playback layout of one packed class. UfxP playback sits at
/// base element (input count + playback count) times `0x30` with
/// channel stride `0x0a`. The other packed classes state no
/// playback strip word form: UsbH19 playback sends through the
/// host pan law without a stated strip layout, and Hm playback
/// sends through the queued cell law.
pub fn playback_layout(
    decoder: DumpDecoder,
    input_count: usize,
    playback_count: usize,
) -> Option<StripLayout> {
    match decoder {
        DumpDecoder::UfxP => Some(StripLayout {
            base_element: (input_count + playback_count) as u32 * 0x30,
            channel_stride: 0x0a,
        }),
        _ => None,
    }
}

/// Pack one element address and payload at the given word form.
fn pack_word(form: PackedWordForm, element: u32, payload: u16) -> u32 {
    match form {
        PackedWordForm::Full16 => (element << 16) | u32::from(payload),
        PackedWordForm::Low15 => (element << 15) | (u32::from(payload) & 0x7fff),
    }
}

/// One strip word: the element address packed over the payload at
/// the given word form.
pub fn strip_word(
    layout: StripLayout,
    form: PackedWordForm,
    channel: usize,
    register: u16,
    payload: u16,
) -> u32 {
    let element = layout.base_element
        + channel as u32 * layout.channel_stride
        + u32::from(register);
    pack_word(form, element, payload)
}

/// The strip parameters of one family scan: the word form, the
/// first channel at which a flag-bit-0 field sends no word, the
/// exclusive field bound, the fields that send no packed word on
/// this family, and the per-field exclusive channel bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedStripParams {
    pub form: PackedWordForm,
    pub flag_bit0_threshold: usize,
    pub field_bound: u16,
    /// `(field, exclusive channel bound)` pairs: the field sends
    /// only below the bound.
    pub channel_limited: &'static [(u16, usize)],
    /// `(field, minimum channel)` pairs: the field sends only at
    /// or above the minimum channel.
    pub channel_limited_min: &'static [(u16, usize)],
    /// `(field, register)` pairs: the field sends at the given
    /// register instead of its descriptor register.
    pub forced_registers: &'static [(u16, u16)],
    /// Fields that send no packed word on this family.
    pub skip_fields: &'static [u16],
}

fn base_strip_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
    field_bound: u16,
    channel_limited: &'static [(u16, usize)],
    skip_fields: &'static [u16],
) -> Option<PackedStripParams> {
    base_strip_params_full(decoder, product, firmware, field_bound, channel_limited, &[], &[], skip_fields)
}

fn base_strip_params_full(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
    field_bound: u16,
    channel_limited: &'static [(u16, usize)],
    channel_limited_min: &'static [(u16, usize)],
    forced_registers: &'static [(u16, u16)],
    skip_fields: &'static [u16],
) -> Option<PackedStripParams> {
    element_stride(decoder)?;
    Some(PackedStripParams {
        form: word_form(decoder, product, firmware),
        flag_bit0_threshold: flag_bit0_threshold(decoder, product),
        field_bound,
        channel_limited,
        channel_limited_min,
        forced_registers,
        skip_fields,
    })
}

/// The input strip parameters of one packed class, product and
/// firmware value. The field bound is `0x33` on every class.
/// UsbH19 products `0x24` and `0x25` limit fields `0x06` and
/// `0x0e` to channels below 4. UfxP limits field `0x04` to
/// channels below 8 and fields `0x06`, `0x0d` and `0x0e` to
/// channels at or above 8.
pub fn input_strip_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
) -> Option<PackedStripParams> {
    // UcxUfx input specials (FIREFFACE-802 §7, FIREFFACE-UFX §6):
    // product 4 sends field 4 only below channel 8 and field 5
    // only at or above channel 8; product `0x0a` sends field 4
    // only below channel 8 at register 8, and field 5 only below
    // channel 8. Product 6 states no packed strip.
    if decoder == DumpDecoder::UcxUfx {
        return match product {
            4 => base_strip_params_full(
                decoder,
                product,
                firmware,
                0x33,
                &[(0x04, 8)],
                &[(0x05, 8)],
                &[],
                &[],
            ),
            0x0a => base_strip_params_full(
                decoder,
                product,
                firmware,
                0x33,
                &[(0x04, 8), (0x05, 8)],
                &[],
                &[(0x04, 8)],
                &[],
            ),
            _ => None,
        };
    }
    let (channel_limited, channel_limited_min): (
        &'static [(u16, usize)],
        &'static [(u16, usize)],
    ) = match decoder {
        DumpDecoder::UsbH19 if product == 0x24 || product == 0x25 => {
            (&[(0x06, 4), (0x0e, 4)], &[])
        }
        DumpDecoder::UfxP => (&[(0x04, 8)], &[(0x06, 8), (0x0d, 8), (0x0e, 8)]),
        _ => (&[], &[]),
    };
    base_strip_params_full(
        decoder,
        product,
        firmware,
        0x33,
        channel_limited,
        channel_limited_min,
        &[],
        &[],
    )
}

/// The output strip parameters of one packed class, product,
/// firmware value and capability-bit-`0x1000` state. The field
/// bound is `0x35` while capability bit `0x1000` is set and
/// `0x33` otherwise. Field `0x0c` sends no packed strip word on
/// UsbH19 and UfxP; it sends through the pan writer instead.
pub fn output_strip_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
    capability_0x1000: bool,
) -> Option<PackedStripParams> {
    // UcxUfx output sends only on products 4 and `0x0a`; its
    // descriptor loop skips field `0x02`, which the output
    // triple's register 2 carries instead.
    if decoder == DumpDecoder::UcxUfx && !ucxufx_packed_product(product) {
        return None;
    }
    let field_bound = if capability_0x1000 { 0x35 } else { 0x33 };
    let skip_fields: &'static [u16] = match decoder {
        DumpDecoder::UsbH19 | DumpDecoder::UfxP => &[0x0c],
        DumpDecoder::UcxUfx => &[0x02],
        _ => &[],
    };
    base_strip_params(decoder, product, firmware, field_bound, &[], skip_fields)
}

/// The playback strip parameters of one packed class, product and
/// firmware value. Only UfxP states a playback strip word form:
/// fields below `0x0c`. `None` on the other packed classes.
pub fn playback_strip_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
) -> Option<PackedStripParams> {
    match decoder {
        DumpDecoder::UfxP => {
            base_strip_params(decoder, product, firmware, 0x0c, &[], &[])
        }
        _ => None,
    }
}

/// Whether one packed class and product states playback strip
/// cells. UsbH19 states them on products `0x25` and `0x2b`, under
/// the host pan law, which states no strip layout. UfxP states a
/// playback strip on every product. Hm playback sends through the
/// queued cell law and states no playback strip.
pub fn playback_strip_present(decoder: DumpDecoder, product: u32) -> bool {
    match decoder {
        DumpDecoder::UsbH19 => product == 0x25 || product == 0x2b,
        DumpDecoder::UfxP => true,
        DumpDecoder::Hm | DumpDecoder::UcxUfx | DumpDecoder::Df => false,
    }
}

/// Whether the main packed-word flush scan runs on one packed
/// class and product. UsbH19 and UfxP run it on every product.
/// Hm runs it only on products 7 and 8; the other Hm products
/// send through the queued cell law and the flush tail.
pub fn main_flush_present(decoder: DumpDecoder, product: u32) -> bool {
    match decoder {
        DumpDecoder::UsbH19 | DumpDecoder::UfxP => true,
        DumpDecoder::Hm => product == 7 || product == 8,
        DumpDecoder::UcxUfx => ucxufx_packed_product(product),
        DumpDecoder::Df => false,
    }
}

/// The words of one strip flush scan. `values[channel]` holds the
/// channel's cell values aligned with `descriptors`; `None` is a
/// clean cell and sends no word. Laws, all classes:
///
/// - a descriptor register of `0xffff` sends no word;
/// - a field at or above the parameter field bound sends no word;
/// - a field in the parameter skip list sends no word;
/// - a flag-bit-0 field at or above the class channel threshold
///   sends no word;
/// - a channel-limited field at or above its bound sends no word;
/// - a field below its minimum channel sends no word;
/// - a forced-register field sends at its forced register;
/// - field `0x0b` clamps its cell to -65..0 before the factor;
/// - on an output scan, field `0x03` clamps the same way, and
///   sends -65.0 while the channel's mute-force flag is set;
/// - field `0x00` on an even channel also sends the same word at
///   the next channel.
pub fn strip_words(
    params: PackedStripParams,
    layout: StripLayout,
    descriptors: &[DescriptorEntry],
    values: &[Vec<Option<f32>>],
    output: bool,
    force_off: &[bool],
) -> Vec<u32> {
    let mut words = Vec::new();
    for (channel, cells) in values.iter().enumerate() {
        for (index, descriptor) in descriptors.iter().enumerate() {
            let Some(cell) = cells.get(index).copied().flatten() else {
                continue;
            };
            if descriptor.register == 0xffff
                || descriptor.field >= params.field_bound
                || params.skip_fields.contains(&descriptor.field)
            {
                continue;
            }
            if FLAG_BIT0_FIELDS.contains(&descriptor.field)
                && channel >= params.flag_bit0_threshold
            {
                continue;
            }
            if params
                .channel_limited
                .iter()
                .any(|&(field, bound)| field == descriptor.field && channel >= bound)
            {
                continue;
            }
            if params
                .channel_limited_min
                .iter()
                .any(|&(field, minimum)| field == descriptor.field && channel < minimum)
            {
                continue;
            }
            let mut cell = cell;
            if descriptor.field == 0x0b {
                cell = cell.clamp(-65.0, 0.0);
            }
            if output && descriptor.field == 0x03 {
                if force_off.get(channel).copied().unwrap_or(false) {
                    cell = -65.0;
                } else {
                    cell = cell.clamp(-65.0, 0.0);
                }
            }
            let register = params
                .forced_registers
                .iter()
                .find(|&&(field, _)| field == descriptor.field)
                .map(|&(_, register)| register)
                .unwrap_or(descriptor.register);
            if register == 0xffff {
                continue;
            }
            let payload = scaled_payload(cell, descriptor.factor);
            words.push(strip_word(layout, params.form, channel, register, payload));
            if descriptor.field == 0x00 && channel % 2 == 0 {
                words.push(strip_word(
                    layout,
                    params.form,
                    channel + 1,
                    register,
                    payload,
                ));
            }
        }
    }
    words
}

/// The output-DSP layout of one packed class: UsbH19 base element
/// `0x3400`, UfxP base element `0x30a0`, Hm base element `0x4000`,
/// each with channel stride `0x20` except Hm at `0x24`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputDspParams {
    pub layout: StripLayout,
    pub form: PackedWordForm,
}

/// The output-DSP parameters of one packed class, product and
/// firmware value, present only while `enabled` holds. The class
/// input `enabled` is the block's own gate: the version and
/// capability conditions that put the block in the descriptor
/// set.
pub fn output_dsp_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
    enabled: bool,
) -> Option<OutputDspParams> {
    if !enabled {
        return None;
    }
    let layout = match decoder {
        DumpDecoder::UsbH19 => StripLayout {
            base_element: 0x3400,
            channel_stride: 0x20,
        },
        DumpDecoder::UfxP => StripLayout {
            base_element: 0x30a0,
            channel_stride: 0x20,
        },
        DumpDecoder::Hm => StripLayout {
            base_element: 0x4000,
            channel_stride: 0x24,
        },
        DumpDecoder::UcxUfx | DumpDecoder::Df => return None,
    };
    Some(OutputDspParams {
        layout,
        form: word_form(decoder, product, firmware),
    })
}

/// The words of one output-DSP block scan. `values[channel]` holds
/// the channel's cell values aligned with `descriptors`; `None`
/// is a clean cell and sends no word. A descriptor register of
/// `0xffff` sends no word.
pub fn output_dsp_words(
    params: OutputDspParams,
    descriptors: &[DescriptorEntry],
    values: &[Vec<Option<f32>>],
) -> Vec<u32> {
    let mut words = Vec::new();
    for (channel, cells) in values.iter().enumerate() {
        for (index, descriptor) in descriptors.iter().enumerate() {
            let Some(cell) = cells.get(index).copied().flatten() else {
                continue;
            };
            if descriptor.register == 0xffff {
                continue;
            }
            let payload = scaled_payload(cell, descriptor.factor);
            words.push(strip_word(
                params.layout,
                params.form,
                channel,
                descriptor.register,
                payload,
            ));
        }
    }
    words
}

/// The output level, pan and mute triple of one output channel.
/// The layout is the output layout. Level register 0 carries the
/// level clamped to -65..6 dB times 10; pan register 1 carries
/// the pan times 100; mute register 2 carries 2 while the output
/// pair is linked, 1 when the mute cell is above 0.5 and the pair
/// is not linked, and 0 otherwise.
pub fn output_triple_words(
    layout: StripLayout,
    form: PackedWordForm,
    channel: usize,
    level_db: f32,
    pan: f32,
    muted: bool,
    linked: bool,
) -> [u32; 3] {
    let level = scaled_payload(level_db.clamp(-65.0, 6.0), 10.0);
    let pan = scaled_payload(pan, 100.0);
    let mute: u16 = if linked {
        2
    } else if muted {
        1
    } else {
        0
    };
    [
        strip_word(layout, form, channel, 0, level),
        strip_word(layout, form, channel, 1, pan),
        strip_word(layout, form, channel, 2, mute),
    ]
}

/// One matrix ring entry: one source-to-destination send held for
/// the flush tail. The level payload is the level clamped to
/// -65..6 dB times 10; the pan payload is the pan times 100, both
/// rounded half away from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatrixRingEntry {
    pub source: u8,
    pub destination: u8,
    pub level: i16,
    pub pan: i16,
}

/// Build one matrix ring entry from a send's level and pan.
pub fn matrix_ring_entry(source: usize, destination: usize, level_db: f32, pan: f32) -> MatrixRingEntry {
    MatrixRingEntry {
        source: source as u8,
        destination: destination as u8,
        level: round_half_away(level_db.clamp(-65.0, 6.0) * 10.0) as i16,
        pan: round_half_away(pan * 100.0) as i16,
    }
}

/// One class's matrix ring word form, as data. The word address
/// is `(((destination | dest_or) << dest_shift) |
/// (source | src_or) << src_shift) << addr_shift`; the level
/// payload keeps `level_mask` bits and the pan word adds
/// `pan_half_bit`. The pan word sends only while the pan payload
/// is below `pan_guard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatrixRingForm {
    pub dest_or: u32,
    pub dest_shift: u32,
    pub src_or: u32,
    pub src_shift: u32,
    pub addr_shift: u32,
    pub level_mask: u32,
    pub pan_half_bit: u32,
    pub pan_guard: i16,
}

/// The matrix ring word form of one packed class and product.
/// UsbH19 keeps 15 payload bits, Hm keeps 11. Hm states a matrix
/// block only on product 8. UfxP states no ring word form.
pub fn matrix_ring_form(decoder: DumpDecoder, product: u32) -> Option<MatrixRingForm> {
    match decoder {
        DumpDecoder::UsbH19 => Some(MatrixRingForm {
            dest_or: 0x80,
            dest_shift: 6,
            src_or: 0,
            src_shift: 0,
            addr_shift: 16,
            level_mask: 0x7fff,
            pan_half_bit: 0x8000,
            pan_guard: 0x65,
        }),
        DumpDecoder::Hm if product == 8 => Some(MatrixRingForm {
            dest_or: 0,
            dest_shift: 0,
            src_or: 0x700,
            src_shift: 8,
            addr_shift: 12,
            level_mask: 0x7ff,
            pan_half_bit: 0x800,
            pan_guard: 0x65,
        }),
        _ => None,
    }
}

/// The flush-tail words of one matrix ring entry at the given
/// word form. The level word always sends. The pan word follows
/// at the same address with its half bit set, only while the pan
/// payload is below the form's guard.
pub fn matrix_ring_words(form: &MatrixRingForm, entry: &MatrixRingEntry) -> Vec<u32> {
    let address = (((u32::from(entry.destination) | form.dest_or) << form.dest_shift)
        | ((u32::from(entry.source) | form.src_or) << form.src_shift))
        << form.addr_shift;
    let mut words = vec![address | (u32::from(entry.level as u16) & form.level_mask)];
    if entry.pan < form.pan_guard {
        words.push(
            address
                | form.pan_half_bit
                | (u32::from(entry.pan as u16) & form.level_mask),
        );
    }
    words
}

/// Whether one packed class and product sends matrix cells in
/// the UfxP per-crosspoint form. Only the UfxP class does.
pub fn ufxp_matrix_present(decoder: DumpDecoder) -> bool {
    decoder == DumpDecoder::UfxP
}

/// The UfxP per-crosspoint matrix send. One call sends one
/// source-to-destination cell: the level word first, then the
/// pan word. The level payload is the level times 10, rounded
/// half away from zero and clamped to -4096..4095, kept in 13
/// bits. The pan payload is the pan times 100, rounded half
/// away from zero, held at -100 below, kept in 13 bits. The
/// level word address is `(((source | 0x100) << 7) |
/// destination) << 15`; the pan word address is the same source
/// and destination field with the constant `0x40004000` base, so
/// the pan word carries value bit 14 set. `cached_level` and
/// `cached_pan` are the last-sent payloads (the level is `None`
/// when nothing was sent): a payload equal to its cache sends
/// no word. A pan payload of 0 with a nonzero cached pan folds
/// bit 13 (`0x2000`) into the level word, replaces the pan word,
/// and only while the level word sends. A pan payload above
/// 100 sends no pan word. Laws: FIREFFACE-UFX-II-PROTOCOL-SPEC
/// section 6.
pub fn ufxp_matrix_words(
    source: usize,
    destination: usize,
    level_db: f32,
    pan: f32,
    cached_level: Option<i32>,
    cached_pan: i32,
) -> Vec<u32> {
    let level = round_half_away(level_db * 10.0).clamp(-4096, 4095);
    let mut pan_payload = round_half_away(pan * 100.0);
    if pan_payload < -100 {
        pan_payload = -100;
    }
    let mut words = Vec::new();
    let mut pan_zero_fold = false;
    if cached_level != Some(level) {
        let mut address = (((source as u32 | 0x100) << 7) | destination as u32) << 15;
        if pan_payload == 0 && cached_pan != 0 {
            pan_zero_fold = true;
            address |= 0x2000;
        }
        words.push(address | (level as u32 & 0x1fff));
    }
    if !pan_zero_fold && cached_pan != pan_payload && pan_payload <= 100 {
        words.push(
            0x4000_4000
                | (((source as u32) << 7 | destination as u32) << 15)
                | (pan_payload as u32 & 0x1fff),
        );
    }
    words
}

/// The UcxUfx matrix send of one source-to-destination cell on
/// products 4 and `0x0a`. The caller sends only while the cell
/// level changed: the host caches the scaled coefficient and a
/// level-equal call sends nothing, so a pan-only change sends
/// nothing. One call sends, in order: the tenths level word and
/// the tenths pan word (input sources only, source below
/// `input_count`), then the coefficient word.
///
/// The tenths level word sits at element `(input_count +
/// destination) * 0x100 + 0xe0 + source`; its payload is the
/// level clamped to -65..6 dB times 10, rounded half away from
/// zero, kept in 12 bits shifted by 4, with bit 2 set while the
/// destination pair is split (`destination_linked` clear). The
/// tenths pan word sits at the same element; its payload is the
/// pan times 100, rounded half away from zero and clamped to
/// -100..100, kept in 12 bits shifted by 4, with bit 3 set and
/// bit 2 set while the destination pair is split. The pan word
/// sends only while the pan value is below 10.0; model pans lie
/// in -1..1, so it always sends.
///
/// The coefficient word comes from the transport law: the linear
/// level (0 at or below -65 dB) times 32768 times 8, rounded
/// half away from zero, is the cached scaled value; the
/// transport argument is that value plus its sign-extension
/// correction, divided by 8 truncated toward zero. An argument
/// outside -16384..16383 shifts right by 3 (arithmetic) and
/// carries bit 15 set; inside that range it keeps its low 15
/// bits. The coefficient element is `((family + 2 *
/// destination) * 0x20 + source) | 0x4000`, where family 0 is an
/// input source and family 1 a playback source (source is the
/// playback index). Laws: FIREFFACE-802-PROTOCOL-SPEC section
/// 7, FIREFFACE-UFX-PROTOCOL-SPEC section 6 (host setter and
/// transport decode).
pub fn ucxufx_matrix_words(
    input_count: usize,
    source: usize,
    destination: usize,
    level_db: f32,
    pan: f32,
    destination_linked: bool,
) -> Vec<u32> {
    let mut words = Vec::new();
    let split_bit: u32 = if destination_linked { 0 } else { 4 };
    if source < input_count {
        let element = ((input_count + destination) as u32) * 0x100 + 0xe0 + source as u32;
        let tenths = round_half_away(level_db.clamp(-65.0, 6.0) * 10.0);
        let level_payload = ((tenths as u32 & 0xfff) << 4) | split_bit;
        words.push((element << 16) | level_payload);
        if pan < 10.0 {
            let pan100 = round_half_away(pan * 100.0).clamp(-100, 100);
            let pan_payload = (((pan100 << 4) as u32) & 0xfff0) | 8 | split_bit;
            words.push((element << 16) | pan_payload);
        }
    }
    let linear = if level_db <= -65.0 {
        0.0
    } else {
        10f32.powf(level_db / 20.0)
    };
    let scaled8 = round_half_away(linear * 32768.0 * 8.0);
    let argument = (scaled8 + ((scaled8 >> 31) & 7)) >> 3;
    let ext = 0x7fff_u32 < (argument as u32).wrapping_add(0x4000);
    let payload = if ext {
        ((argument >> 3) as u32 & 0x7fff) | 0x8000
    } else {
        argument as u32 & 0x7fff
    };
    let (family, local_source) = if source >= input_count {
        (1u32, (source - input_count) as u32)
    } else {
        (0u32, source as u32)
    };
    let element = ((family + 2 * destination as u32) * 0x20 + local_source) | 0x4000;
    words.push((element << 16) | payload);
    words
}

/// The queued-transport mode of one unit, read from bits
/// 24..27 of the transport info word. Nibble values 0..11 map
/// to modes 0, 1, 2, 2, 3, 4, 5, 5, 6, 7, 8, 8; every other
/// nibble maps to mode 0. Laws: DIGIFACE-USB-PROTOCOL-SPEC
/// section 6.
pub fn queued_mode_from_info_nibble(nibble: u32) -> u8 {
    match nibble & 0xf {
        0 => 0,
        1 => 1,
        2 | 3 => 2,
        4 => 3,
        5 => 4,
        6 | 7 => 5,
        8 => 6,
        9 => 7,
        10 | 11 => 8,
        _ => 0,
    }
}

/// The queued-submit renumbering gate as evaluated at a
/// bit-20 refresh: set only on product `0x27`, only when its
/// status word bit 20 is clear and its zero flag word reads
/// zero. The packed device caches this value and refreshes
/// it only when bit 20 changes. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_renumber_gate(
    product: u32,
    status_bit20_set: bool,
    zero_flag_is_zero: bool,
) -> bool {
    product == 0x27 && !status_bit20_set && zero_flag_is_zero
}

/// The queued-cell submit word of the Hm and Df classes: one
/// matrix cell submitted through the shared transport. The
/// scaled value is the level in linear units times 32768,
/// rounded half away from zero. The address is destination
/// times `0x200`, plus `0x100` for a playback source, plus the
/// source. While the renumbering gate is set and the transport
/// mode is above 2, a source or destination field in
/// `0x40..0x80` loses `0x20`, and at mode 6 and above loses a
/// further `0x10`. The value keeps 15 bits while it lies in
/// -16384..16383; outside that range it shifts right by 3
/// (arithmetic) and carries bit 15 set. The word is the address
/// in bits 16 and above over the packed value. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_submit_word(
    playback: bool,
    source: usize,
    destination: usize,
    level_linear: f32,
    mode: u8,
    renumber: bool,
) -> u32 {
    let scaled = round_half_away(level_linear * 32768.0);
    let address = queued_address(playback, source, destination, mode, renumber);
    let value = queued_packed_value(scaled);
    (address << 16) | value
}

/// The packed value of one scaled queued level: the value keeps
/// 15 bits while it lies in -16384..16383; outside that range it
/// shifts right by 3 (arithmetic) and carries bit 15 set. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_packed_value(scaled: i32) -> u32 {
    if (-16384..=16383).contains(&scaled) {
        scaled as u32 & 0x7fff
    } else {
        ((scaled >> 3) as u32 & 0x7fff) | 0x8000
    }
}

/// The address of one queued cell after the renumbering law:
/// destination times `0x200`, plus `0x100` for a playback
/// source, plus the source. Laws: DIGIFACE-USB-PROTOCOL-SPEC
/// section 6.
pub fn queued_address(
    playback: bool,
    source: usize,
    destination: usize,
    mode: u8,
    renumber: bool,
) -> u32 {
    let mut src = source as u32 & 0xff;
    let mut dest = destination as u32 & 0xff;
    if renumber && mode > 2 {
        if (0x40..0x80).contains(&src) {
            src -= 0x20;
            if mode >= 6 {
                src -= 0x10;
            }
        }
        if (0x40..0x80).contains(&dest) {
            dest -= 0x20;
            if mode > 5 {
                dest -= 0x10;
            }
        }
    }
    (dest << 9) | if playback { 0x100 } else { 0 } | src
}

/// The device words of one queued cell send: the driver submit
/// handler turns one 16-byte entry `(queue slot, packed value,
/// address word, flag 0)` into one value word, plus one address
/// word when the slot first binds to the address. The value
/// word carries the queue slot in bits 16..29, address bit 16
/// in bit 31 and bit 30 clear, over the packed value. The
/// address word sets bit 30 and carries the address low bits
/// in the low half. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_device_words(
    queue_slot: u16,
    address: u32,
    packed_value: u32,
    bind_address: bool,
) -> Vec<u32> {
    let high = (queue_slot & 0x3fff) as u32 | ((address >> 16) & 1) << 15;
    let mut words = vec![(high << 16) | (packed_value & 0xffff)];
    if bind_address {
        words.push(((high | 0x4000) << 16) | (address & 0xffff));
    }
    words
}

/// The slot count of the queued slot init sweep: 2048 slots on
/// products `0x09`, `0x1d`, `0x1e` and `0x20`, 4096 slots on
/// every other queued product. Laws: DIGIFACE-USB-PROTOCOL-SPEC
/// section 6.
pub fn queued_init_slot_count(product: u32) -> usize {
    if product < 0x21 && matches!(product, 0x09 | 0x1d | 0x1e | 0x20) {
        0x800
    } else {
        0x1000
    }
}

/// The device words of the queued slot init sweep: one address
/// word per slot, binding every slot to the sentinel address
/// `0x1ffff`, with no value word. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_init_words(product: u32) -> Vec<u32> {
    (0..queued_init_slot_count(product) as u32)
        .map(|slot| (((slot & 0x3fff) | 0xc000) << 16) | 0xffff)
        .collect()
}

/// The EP0 request of the queued output-level send: register
/// `0x15`, no data. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub const QUEUED_OUTPUT_LEVEL_REQUEST: u8 = 0x15;

/// The `(wValue, wIndex)` pair of one queued output-level send:
/// wValue is the packed level, wIndex is `0x100` plus the low
/// byte of the renumbered output index. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_output_level_ep0(index: u32, packed_value: u16) -> (u16, u16) {
    (packed_value, 0x100 + (index as u16 & 0xff))
}

/// Whether one queued output-level send is suppressed: indexes
/// below 6 send nothing while the transport gate word reads
/// zero. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn queued_output_level_suppressed(index: usize) -> bool {
    index < 6
}

/// The EP0 request of the MADIface Pro gain send: register
/// `0x1a`, no data. Laws: MADIFACE-PRO-PROTOCOL-SPEC section 6.
pub const MADIFACE_PRO_GAIN_REQUEST: u8 = 0x1a;

/// The `(wValue, wIndex)` pair of one MADIface Pro gain send:
/// wIndex is the channel directly. Channels 0 and 1 pack the
/// integer-dB value below 63 as `(value % 3) << 5 | value / 3`
/// and at 63 and above as `(value - 60) << 5 | 20`, the
/// Babyface-Pro flush packing. Channels 2 and above send the
/// half-dB count verbatim. Laws: MADIFACE-PRO-PROTOCOL-SPEC
/// section 6.
pub fn madiface_pro_gain_ep0(channel: u32, value: u32) -> (u16, u16) {
    let wvalue = if channel < 2 {
        let v = value.min(65);
        let (q, r) = if v < 63 { (v / 3, v % 3) } else { (20, v - 60) };
        ((r << 5) | q) as u16
    } else {
        value as u16
    };
    (wvalue, channel as u16)
}

/// The EP0 request of the MADIface Pro switch send: register
/// `0x12`, no data. Laws: MADIFACE-PRO-PROTOCOL-SPEC section 6.
pub const MADIFACE_PRO_SWITCH_REQUEST: u8 = 0x12;

/// The `(wValue, wIndex)` pair of one MADIface Pro phantom send:
/// bits 0 and 1 for inputs 0 and 1, sent field-scoped under the
/// bit's own mask. Laws: MADIFACE-PRO-PROTOCOL-SPEC section 6.
pub fn madiface_pro_phantom_ep0(idx: usize, on: bool) -> Option<(u16, u16)> {
    let bit = match idx {
        0 => 0x0001,
        1 => 0x0002,
        _ => return None,
    };
    Some((if on { bit } else { 0 }, bit))
}

/// The `(wValue, wIndex)` pair of one MADIface Pro pad send:
/// bits 4 and 5 for inputs 0 and 1, sent field-scoped under the
/// bit's own mask. Laws: MADIFACE-PRO-PROTOCOL-SPEC section 6.
pub fn madiface_pro_pad_ep0(idx: usize, on: bool) -> Option<(u16, u16)> {
    let bit = match idx {
        0 => 0x0010,
        1 => 0x0020,
        _ => return None,
    };
    Some((if on { bit } else { 0 }, bit))
}

/// The `(wValue, wIndex)` pair of one MADIface Pro instrument
/// send: bit 3 for input 2 and bit 2 for input 3 (reversed
/// channel order), sent field-scoped under the bit's own mask.
/// Laws: MADIFACE-PRO-PROTOCOL-SPEC section 6.
pub fn madiface_pro_instrument_ep0(idx: usize, on: bool) -> Option<(u16, u16)> {
    let bit = match idx {
        2 => 0x0008,
        3 => 0x0004,
        _ => return None,
    };
    Some((if on { bit } else { 0 }, bit))
}

/// Per-address queue-slot bindings of the queued cell law: each
/// queued address slot binds to one device queue slot. A bind
/// returns the slot and whether the binding is new (the send
/// then carries the address word); an unbind frees the slot for
/// reuse. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub struct QueuedSlotBindings {
    by_address: Vec<Option<u16>>,
    free: Vec<u16>,
    next: u16,
    capacity: usize,
}

impl QueuedSlotBindings {
    /// Address slots covered by the binding table: destination
    /// times `0x200`, plus the playback bit, plus the source
    /// byte, up to the Hm FX destinations `0xc2..0xc7`.
    pub const ADDRESS_SLOTS: usize = 0xc8 * 0x200 + 0x100 + 0x100;

    /// Bindings over `capacity` device queue slots, none bound.
    pub fn new(capacity: usize) -> Self {
        Self {
            by_address: vec![None; Self::ADDRESS_SLOTS],
            free: Vec::new(),
            next: 0,
            capacity: capacity.min(0x4000),
        }
    }

    /// The bound queue slot of one address slot, if bound.
    pub fn queue_slot(&self, address_slot: usize) -> Option<u16> {
        self.by_address.get(address_slot).copied().flatten()
    }

    /// Bind one address slot: the existing queue slot and
    /// `false` when already bound, else the lowest free queue
    /// slot and `true`. `None` when every queue slot is bound.
    pub fn bind(&mut self, address_slot: usize) -> Option<(u16, bool)> {
        if address_slot >= self.by_address.len() {
            return None;
        }
        if let Some(slot) = self.queue_slot(address_slot) {
            return Some((slot, false));
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                if self.next as usize >= self.capacity {
                    return None;
                }
                let slot = self.next;
                self.next += 1;
                slot
            }
        };
        *self.by_address.get_mut(address_slot)? = Some(slot);
        Some((slot, true))
    }

    /// Free the binding of one address slot, if any. Returns
    /// the freed queue slot.
    pub fn unbind(&mut self, address_slot: usize) -> Option<u16> {
        let slot = self.by_address.get_mut(address_slot)?.take()?;
        self.free.push(slot);
        Some(slot)
    }
}

/// The Df queued-transport mode of one unit, read from bits
/// 0..2 of its fourth register-block info word. Values 0..6
/// map to modes 0, 1, 2, 4, 5, 7, 8; value 7 maps to mode 0.
/// Laws: DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn queued_mode_from_info_low3(info_word: u32) -> u8 {
    match info_word & 7 {
        0 => 0,
        1 => 1,
        2 => 2,
        3 => 4,
        4 => 5,
        5 => 7,
        6 => 8,
        _ => 0,
    }
}

/// The queued-transport mode of one unit from its two register
/// block info words: the Df class reads bits 0..2 of the fourth
/// word; every other queued class reads bits 24..27 of the
/// second word. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6,
/// DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn queued_transport_mode(decoder: DumpDecoder, info_second: u32, info_fourth: u32) -> u8 {
    match decoder {
        DumpDecoder::Df => queued_mode_from_info_low3(info_fourth),
        _ => queued_mode_from_info_nibble(info_second >> 24),
    }
}

/// Whether the single-bit (loopback field `0x0c`) send of one
/// output index is suppressed for one product: an index at or
/// above `0x80` is suppressed on products `0x1e`, `0x21`, `0x27`
/// and `0x29`; product `0x22` suppresses indexes above `0x18`
/// and product `0x23` suppresses indexes above `0x28`. A
/// suppressed send reports success and transmits nothing.
/// Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6,
/// DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn queued_pan_suppressed(product: u32, index: u32) -> bool {
    if index >= 0x80 {
        return matches!(product, 0x1e | 0x21 | 0x27 | 0x29);
    }
    (product == 0x22 && index > 0x18) || (product == 0x23 && index > 0x28)
}

/// The output index one single-bit send transmits, after the
/// queued renumbering: while the renumbering gate is set and
/// the transport mode is above 2, an index in `0x40..0x80`
/// loses `0x20`, and at mode 6 and above loses a further
/// `0x10`. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6,
/// DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn queued_pan_index(index: u32, mode: u8, renumber: bool) -> u32 {
    let mut result = index;
    if renumber {
        if mode > 2 && (0x40..0x80).contains(&index) {
            result -= 0x20;
        }
        if mode > 5 && (0x40..0x80).contains(&index) {
            result -= 0x10;
        }
    }
    result
}

/// The EP0 request of the single-bit send: register `0x16`,
/// no data. Laws: DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub const PAN_BOOL_REQUEST: u8 = 0x16;

/// The `(wValue, wIndex)` pair of one single-bit send: wValue
/// is the boolean as 0 or 1, wIndex is `0x100` plus the low
/// byte of the (renumbered) output index.
/// Laws: DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn queued_pan_ep0(index: u32, on: bool) -> (u16, u16) {
    (u16::from(on), 0x100 + (index as u16 & 0xff))
}

/// Whether one product takes the Df one-shot send at connect:
/// products `0x21` and `0x27` only. Laws:
/// DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn df_one_shot_present(product: u32) -> bool {
    matches!(product, 0x21 | 0x27)
}

/// The EP0 request of the Df one-shot send: register `0x10`,
/// wValue and wIndex both `0x400`, no data. Laws:
/// DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub const DF_ONE_SHOT_REQUEST: u8 = 0x10;

/// The `(wValue, wIndex)` pair of the Df one-shot send.
/// Laws: DIGIFACE-DANTE-PROTOCOL-SPEC section 6.
pub fn df_one_shot_ep0() -> (u16, u16) {
    (0x400, 0x400)
}

/// The EP0 request of the packed clock-source send: register
/// `0x10`, the settings word of the Windows driver clock flush.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_CLOCK_REQUEST: u8 = 0x10;

/// The update mask of the packed clock-source send: bits 0..3, the
/// clock-source field. The Windows driver sends the full settings
/// word from its shadow; this backend holds no shadow for the other
/// settings bits, so the send updates the clock field only.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_CLOCK_MASK: u16 = 0x000f;

/// The update mask of the packed clock-source send on a MADIface
/// driver product: bits 0..2, the clock-source field. Bit 3 is
/// part of the rate field (bits 3..6) in the MADIface driver, so
/// the Fireface mask must not be used there.
/// Laws: the per-device clock sections of the MADIface, Digiface,
/// Multiface, UFX II, UFX III, UFX+ and USB-device protocol specs.
pub const PACKED_CLOCK_MASK_MADI: u16 = 0x0007;

/// The update mask of the packed clock-source send on Digiface
/// AVB: bits 3..7 of register `0x10`, the network-driver clock
/// path form.
/// Laws: DIGIFACE-AVB-PROTOCOL-SPEC section 7.
pub const PACKED_CLOCK_MASK_AVB: u16 = 0x00f8;

/// The `(wValue, wIndex)` pair of one packed clock-source send for
/// the reference-host `product` and a profile clock-source `source`
/// name. `None` on every product no decoded settings law covers.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5 for the
/// Fireface products; the per-device clock sections for the
/// MADIface-driver products.
pub fn packed_clock_ep0(product: u32, source: &str) -> Option<(u16, u16)> {
    // Digiface AVB rides the network-driver clock path, not a
    // SyncRef field: persisted clock modes 0..15 name the sources
    // (0 Internal Clock, 1 Word Clock, 2..15 Input Stream 1..14),
    // mode 0 maps to source argument `0x11`, mode 1 to `0x10` and
    // mode `k` at 2 and above to `k - 2`; the send is register
    // `0x10` under update mask `0x00f8` (bits 3..7) with `wValue`
    // eight times the argument.
    // Laws: DIGIFACE-AVB-PROTOCOL-SPEC section 7.
    if product == 0x1e {
        let mode: u16 = match source {
            "Internal Clock" => 0,
            "Word Clock" => 1,
            s if s.starts_with("Input Stream ") => {
                let n: u16 = s["Input Stream ".len()..].parse().ok()?;
                if !(1..=14).contains(&n) {
                    return None;
                }
                n + 1
            }
            _ => return None,
        };
        let arg = if mode == 0 {
            0x11
        } else if mode == 1 {
            0x10
        } else {
            mode - 2
        };
        return Some((arg * 8, PACKED_CLOCK_MASK_AVB));
    }
    let (bits, mask) = match (product, source) {
        // Fireface UFX and 802: Internal is field value 1.
        (0x04 | 0x0a, "Internal") => (1, PACKED_CLOCK_MASK),
        (0x04 | 0x0a, "Word Clock") => (2, PACKED_CLOCK_MASK),
        (0x04 | 0x0a, "AES") => (4, PACKED_CLOCK_MASK),
        (0x04 | 0x0a, "ADAT 1") => (6, PACKED_CLOCK_MASK),
        (0x04 | 0x0a, "ADAT 2") => (8, PACKED_CLOCK_MASK),
        // UCX II: Internal is field value 0.
        (0x25, "Internal") => (0, PACKED_CLOCK_MASK),
        (0x25, "Word Clock") => (2, PACKED_CLOCK_MASK),
        (0x25, "SPDIF In") => (4, PACKED_CLOCK_MASK),
        (0x25, "AES In") => (6, PACKED_CLOCK_MASK),
        (0x25, "Optical In") => (8, PACKED_CLOCK_MASK),
        // UC II: Internal is field value 0, no AES source.
        (0x24, "Internal") => (0, PACKED_CLOCK_MASK),
        (0x24, "Word Clock") => (2, PACKED_CLOCK_MASK),
        (0x24, "SPDIF In") => (4, PACKED_CLOCK_MASK),
        (0x24, "Optical In") => (6, PACKED_CLOCK_MASK),
        // Babyface Pro FX: Internal is field value 0.
        (0x2b, "Internal") => (0, PACKED_CLOCK_MASK),
        (0x2b, "Optical In") => (8, PACKED_CLOCK_MASK),
        // MADIface XT: SyncRef packs identity into bits 0..2.
        (0x08, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x08, "Word") => (1, PACKED_CLOCK_MASK_MADI),
        (0x08, "AES") => (2, PACKED_CLOCK_MASK_MADI),
        (0x08, "MADI 1") => (3, PACKED_CLOCK_MASK_MADI),
        (0x08, "MADI 2") => (4, PACKED_CLOCK_MASK_MADI),
        (0x08, "MADI 3") => (5, PACKED_CLOCK_MASK_MADI),
        // MADIface USB.
        (0x09, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x09, "Optical") => (3, PACKED_CLOCK_MASK_MADI),
        (0x09, "BNC In") => (4, PACKED_CLOCK_MASK_MADI),
        // MADIface Pro.
        (0x1d, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x1d, "Optical") => (3, PACKED_CLOCK_MASK_MADI),
        // Digiface USB: Input 1..4 pack as 1..4.
        (0x20, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x20, "Input 1") => (1, PACKED_CLOCK_MASK_MADI),
        (0x20, "Input 2") => (2, PACKED_CLOCK_MASK_MADI),
        (0x20, "Input 3") => (3, PACKED_CLOCK_MASK_MADI),
        (0x20, "Input 4") => (4, PACKED_CLOCK_MASK_MADI),
        // Digiface AES.
        (0x26, "AES In") => (1, PACKED_CLOCK_MASK_MADI),
        (0x26, "SPDIF In") => (2, PACKED_CLOCK_MASK_MADI),
        (0x26, "Optical In") => (3, PACKED_CLOCK_MASK_MADI),
        (0x26, "Internal") => (4, PACKED_CLOCK_MASK_MADI),
        // Multiface III.
        (0x22, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x22, "Word") => (1, PACKED_CLOCK_MASK_MADI),
        (0x22, "Optical 1") => (2, PACKED_CLOCK_MASK_MADI),
        (0x22, "Optical 2") => (3, PACKED_CLOCK_MASK_MADI),
        // UFX II.
        (0x1f, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x1f, "Word Clock") => (1, PACKED_CLOCK_MASK_MADI),
        (0x1f, "AES") => (2, PACKED_CLOCK_MASK_MADI),
        (0x1f, "ADAT 1") => (3, PACKED_CLOCK_MASK_MADI),
        (0x1f, "ADAT 2") => (4, PACKED_CLOCK_MASK_MADI),
        // UFX+ (0x1c) and UFX III (0x28) share one clock table.
        (0x1c | 0x28, "Internal") => (0, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "Word Clock") => (1, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "AES In") => (2, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "Optical 1") => (3, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "Optical 2") => (4, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "MADI Optical") => (5, PACKED_CLOCK_MASK_MADI),
        (0x1c | 0x28, "MADI Coaxial") => (6, PACKED_CLOCK_MASK_MADI),
        // USB.MADI.
        (0x2c, "USB Interface") => (0, PACKED_CLOCK_MASK_MADI),
        (0x2c, "Device") => (3, PACKED_CLOCK_MASK_MADI),
        // RME USB.IO.
        (0x29, "USB Interface") => (0, PACKED_CLOCK_MASK_MADI),
        (0x29, "Device") => (1, PACKED_CLOCK_MASK_MADI),
        _ => return None,
    };
    Some((bits, mask))
}

/// The update mask of the packed optical-out send: bit 10 of
/// register `0x10`. Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_OPTICAL_MASK: u16 = 0x0400;

/// The update mask of the packed SPDIF-professional send: bit 7 of
/// register `0x10`. Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_SPDIF_PROFESSIONAL_MASK: u16 = 0x0080;

/// The update mask of the packed single-speed word-clock send:
/// bit 6 of register `0x10` (Div Wclk).
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_SINGLE_SPEED_MASK: u16 = 0x0040;

/// Whether a product carries the Windows settings law for the
/// packed register-`0x10` bit fields and the register-`0x17`
/// reference fields: UFX `0x04`, Fireface 802 `0x0a`,
/// UCX II `0x25`, UC II `0x24` and Babyface Pro FX `0x2b`.
fn packed_settings_product(product: u32) -> bool {
    matches!(product, 0x04 | 0x0a | 0x24 | 0x25 | 0x2b)
}

/// Whether a product carries the MADIface-driver register-`0x10`
/// settings law for the SPDIF-professional, single-speed and
/// word-clock termination bits: UFX+ `0x1c`, UFX II `0x1f` and
/// UFX III `0x28`. Their bit positions differ from the Fireface
/// settings law, and no optical-out position is decoded for them
/// in the MADIface driver or applet.
fn packed_madi_ufx_settings_product(product: u32) -> bool {
    matches!(product, 0x1c | 0x1f | 0x28)
}

/// The update mask of the packed SPDIF-professional send on a
/// MADIface-driver UFX product: bit 8 of register `0x10`.
/// Laws: the UFX II, UFX III and UFX+ clock sections.
pub const PACKED_SPDIF_PROFESSIONAL_MASK_MADI: u16 = 0x0100;

/// The update mask of the packed single-speed word-clock send on
/// a MADIface-driver UFX product: bit 7 of register `0x10`.
/// Laws: the UFX II, UFX III and UFX+ clock sections.
pub const PACKED_SINGLE_SPEED_MASK_MADI: u16 = 0x0080;

/// The update mask of the packed word-clock termination send on
/// a MADIface-driver UFX product: bit 9 of register `0x10`.
/// Laws: the UFX II, UFX III and UFX+ clock sections.
pub const PACKED_TERMINATION_MASK_MADI: u16 = 0x0200;

/// The `(wValue, wIndex)` pair of one packed optical-out send on
/// register `0x10`: wValue bit 10 set for SPDIF output, clear for
/// ADAT. `None` outside the settings products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub fn packed_optical_out_ep0(product: u32, spdif: bool) -> Option<(u16, u16)> {
    packed_settings_product(product)
        .then_some((if spdif { PACKED_OPTICAL_MASK } else { 0 }, PACKED_OPTICAL_MASK))
}

/// The `(wValue, wIndex)` pair of one packed SPDIF-professional
/// send on register `0x10`. `None` outside the settings products
/// and the MADIface-driver UFX products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5 for the
/// Fireface products; the UFX II, UFX III and UFX+ clock sections
/// for the MADIface-driver products (bit 8).
pub fn packed_spdif_professional_ep0(product: u32, on: bool) -> Option<(u16, u16)> {
    if packed_settings_product(product) {
        Some((
            if on { PACKED_SPDIF_PROFESSIONAL_MASK } else { 0 },
            PACKED_SPDIF_PROFESSIONAL_MASK,
        ))
    } else if packed_madi_ufx_settings_product(product) {
        Some((
            if on { PACKED_SPDIF_PROFESSIONAL_MASK_MADI } else { 0 },
            PACKED_SPDIF_PROFESSIONAL_MASK_MADI,
        ))
    } else {
        None
    }
}

/// The `(wValue, wIndex)` pair of one packed single-speed
/// word-clock send on register `0x10`. `None` outside the settings
/// products and the MADIface-driver UFX products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5 for the
/// Fireface products; the UFX II, UFX III and UFX+ clock sections
/// for the MADIface-driver products (bit 7).
pub fn packed_word_clock_single_speed_ep0(product: u32, on: bool) -> Option<(u16, u16)> {
    // Babyface Pro FX (0x2b) carries EQ for Record inverted on bit 6,
    // not single-speed word clock; see `packed_eq_for_record_ep0`.
    if product == 0x2b {
        return None;
    }
    if packed_settings_product(product) {
        Some((
            if on { PACKED_SINGLE_SPEED_MASK } else { 0 },
            PACKED_SINGLE_SPEED_MASK,
        ))
    } else if packed_madi_ufx_settings_product(product) {
        Some((
            if on { PACKED_SINGLE_SPEED_MASK_MADI } else { 0 },
            PACKED_SINGLE_SPEED_MASK_MADI,
        ))
    } else {
        None
    }
}

/// The update mask of the packed EQ-for-Record send on the UFX,
/// Fireface 802, UCX II and UC II: bit 8 of register `0x10`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_EQ_FOR_RECORD_UFX_MASK: u16 = 0x0100;

/// The `(wValue, wIndex)` pair of one packed EQ-for-Record send on
/// register `0x10`, inverted everywhere (EQ for Record on sends
/// the bit clear). Babyface Pro FX (`0x2b`) carries it on bit 6;
/// its internal type 43 carries the EQ for Record checkbox in the
/// shared Babyface dialog template. The UFX (`0x04`), Fireface 802
/// (`0x0a`), UC II (`0x24`) and UCX II (`0x25`) carry it on bit 8,
/// the dialog's EQ+D checkbox field. Laws:
/// FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub fn packed_eq_for_record_ep0(product: u32, on: bool) -> Option<(u16, u16)> {
    if product == 0x2b {
        Some((if on { 0 } else { PACKED_SINGLE_SPEED_MASK }, PACKED_SINGLE_SPEED_MASK))
    } else if matches!(product, 0x04 | 0x0a | 0x24 | 0x25) {
        Some((
            if on { 0 } else { PACKED_EQ_FOR_RECORD_UFX_MASK },
            PACKED_EQ_FOR_RECORD_UFX_MASK,
        ))
    } else {
        None
    }
}

/// The update mask of the packed input-source send: bit 9 of
/// register `0x10`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 5.
pub const PACKED_INPUT_SOURCE_MASK: u16 = 0x0200;

/// The `(wValue, wIndex)` pair of one packed input-source send on
/// register `0x10`: wValue bit 9 set for the second option (UFX:
/// ADAT2; Fireface 802: Optical 2), clear for the first (UFX: AES;
/// Fireface 802: XLR). `None` outside UFX (`0x04`) and Fireface
/// 802 (`0x0a`), the two products whose internal types (2 and 8)
/// carry the selector.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 5.
pub fn packed_input_source_ep0(product: u32, on: bool) -> Option<(u16, u16)> {
    matches!(product, 0x04 | 0x0a)
        .then_some((if on { PACKED_INPUT_SOURCE_MASK } else { 0 }, PACKED_INPUT_SOURCE_MASK))
}

/// The update mask of the packed word-clock output send: bit 1 of
/// register `0x17`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_WORD_CLOCK_OUTPUT_MASK: u16 = 0x0002;

/// The `(register, wValue, wIndex)` triple of one packed
/// word-clock output send: register `0x17` bit 1 set when the
/// output is on. A decoded output position exists on UCX II
/// (`0x25`) and UC II (`0x24`) only; on every other packed product
/// bit 1 of register `0x17` carries microphone power, so the
/// result is `None` there.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 6.
pub fn packed_word_clock_output_ep0(product: u32, on: bool) -> Option<(u8, u16, u16)> {
    matches!(product, 0x24 | 0x25).then_some((
        PACKED_REF_REQUEST,
        if on { PACKED_WORD_CLOCK_OUTPUT_MASK } else { 0 },
        PACKED_WORD_CLOCK_OUTPUT_MASK,
    ))
}

/// The EP0 request of the packed reference sends: register `0x17`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_REF_REQUEST: u8 = 0x17;

/// The `(wValue, wIndex)` pair of one packed line-in reference
/// send on register `0x17` for a stored GUI code (0 Lo Gain,
/// 1 +4 dBu, 3 -10 dBV): bits 8-9 carry 0, 3 and 1 respectively.
/// `None` for any other code or outside the settings products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub fn packed_line_in_ref_ep0(product: u32, code: u16) -> Option<(u16, u16)> {
    let bits = match code {
        0 => 0,
        1 => 3,
        3 => 1,
        _ => return None,
    };
    packed_settings_product(product).then_some(((bits as u16) << 8, 0x0300))
}

/// The `(wValue, wIndex)` pair of one packed line-out reference
/// send on register `0x17` for a stored GUI code (2 Hi Gain,
/// 3 +4 dBu, 1 -10 dBV): bits 6-7 carry 2, 3 and 1 respectively.
/// `None` for any other code or outside the settings products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub fn packed_line_out_ref_ep0(product: u32, code: u16) -> Option<(u16, u16)> {
    let bits = match code {
        2 => 2,
        3 => 3,
        1 => 1,
        _ => return None,
    };
    packed_settings_product(product).then_some(((bits as u16) << 6, 0x00c0))
}

/// The `(wValue, wIndex)` pair of one packed phones reference
/// send on register `0x17` for a stored GUI code (1 Hi Gain,
/// 3 +4 dBu, 2 -10 dBV): bits 10-11 carry 2, 3 and 1 respectively.
/// `None` for any other code or outside the settings products.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub fn packed_phones_ref_ep0(product: u32, code: u16) -> Option<(u16, u16)> {
    let bits = match code {
        1 => 2,
        3 => 3,
        2 => 1,
        _ => return None,
    };
    packed_settings_product(product).then_some(((bits as u16) << 10, 0x0c00))
}

/// The update mask of the packed word-clock termination send:
/// bit 0 of register `0x17`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_TERMINATION_MASK: u16 = 0x0001;

/// The `(register, wValue, wIndex)` triple of one packed
/// word-clock termination send. A decoded termination position
/// exists on UCX II (`0x25`) and UC II (`0x24`) at register `0x17`
/// bit 0, and on the MADIface-driver UFX products (`0x1c`, `0x1f`,
/// `0x28`) at register `0x10` bit 9. On UFX, Fireface 802 and
/// Babyface Pro FX bits 0-1 of register `0x17` carry microphone
/// power instead, so the result is `None` there and on every
/// other product.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6 for the
/// Fireface products; the UFX II, UFX III and UFX+ clock sections
/// for the MADIface-driver products.
pub fn packed_word_clock_termination_ep0(product: u32, on: bool) -> Option<(u8, u16, u16)> {
    if matches!(product, 0x24 | 0x25) {
        Some((PACKED_REF_REQUEST, u16::from(on), PACKED_TERMINATION_MASK))
    } else if packed_madi_ufx_settings_product(product) {
        Some((
            PACKED_CLOCK_REQUEST,
            if on { PACKED_TERMINATION_MASK_MADI } else { 0 },
            PACKED_TERMINATION_MASK_MADI,
        ))
    } else {
        None
    }
}

/// The update mask of the Fireface 802 FS Optical 1 send: bit 0 of
/// register `0x17`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_OPTICAL1_MASK: u16 = 0x0001;

/// The update mask of the Fireface 802 FS Optical 2 send on
/// register `0x17`: bit 1.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_OPTICAL2_MASK: u16 = 0x0002;

/// The update mask of the Fireface 802 FS word-clock termination
/// send: bit 2 of register `0x17`.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub const PACKED_FS_TERMINATION_MASK: u16 = 0x0004;

/// The `(register, wValue, wIndex)` triple of one Fireface 802 FS
/// Optical 1 send: register `0x17` bit 0 set for SPDIF output. A
/// decoded position exists only on an FS unit (product `0x0a` with
/// the FS gate word at least 200, supplied by the backend as `fs`);
/// on a non-FS unit bits 0-1 of register `0x17` carry microphone
/// power, so the result is `None` there.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3 and 6.
pub fn packed_optical1_ep0(
    product: u32,
    fs: bool,
    spdif: bool,
) -> Option<(u8, u16, u16)> {
    (fs && product == 0x0a).then_some((
        PACKED_REF_REQUEST,
        if spdif { PACKED_OPTICAL1_MASK } else { 0 },
        PACKED_OPTICAL1_MASK,
    ))
}

/// The two sends of one Fireface 802 FS Optical 2 change, for a
/// stored field value (0 ADAT, 1 AES, 2 SPDIF): register `0x17`
/// bit 1 set for a nonzero value, then register `0x10` bit 10 set
/// for the AES value only. `None` outside an FS unit.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 3, 5 and 6.
pub fn packed_optical2_ep0(
    product: u32,
    fs: bool,
    format: u16,
) -> Option<[(u8, u16, u16); 2]> {
    if !matches!(format, 0 | 1 | 2) || !(fs && product == 0x0a) {
        return None;
    }
    Some([
        (
            PACKED_REF_REQUEST,
            if format != 0 { PACKED_OPTICAL2_MASK } else { 0 },
            PACKED_OPTICAL2_MASK,
        ),
        (
            PACKED_CLOCK_REQUEST,
            if format == 1 { PACKED_OPTICAL_MASK } else { 0 },
            PACKED_OPTICAL_MASK,
        ),
    ])
}

/// The `(register, wValue, wIndex)` triple of one Fireface 802 FS
/// word-clock termination send: register `0x17` bit 2. `None`
/// outside an FS unit.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 6.
pub fn packed_fs_word_clock_termination_ep0(
    product: u32,
    fs: bool,
    on: bool,
) -> Option<(u8, u16, u16)> {
    (fs && product == 0x0a).then_some((
        PACKED_REF_REQUEST,
        if on { PACKED_FS_TERMINATION_MASK } else { 0 },
        PACKED_FS_TERMINATION_MASK,
    ))
}

/// The template input Level Range list: codes 0..2 =
/// -10 dBV, +4 dBu, Lo Gain. This is the list where no
/// product-specific table stands. The lists are statics so the
/// caller can identify the template list by identity.
pub static INPUT_LEVEL_TEMPLATE: [(&'static str, u16); 3] = [
    ("-10dBV", 0),
    ("+4dBu", 1),
    ("LoGain", 2),
];

/// The two-item +13/+19 dBu input Level Range list (codes 0 and 1)
/// on the products and channels named in
/// [`packed_input_level_range`].
pub static INPUT_LEVEL_PLUS13: [(&'static str, u16); 2] = [("+13dBu", 0), ("+19dBu", 1)];

/// The two-item +4/+13 dBu input Level Range list (codes 0 and 1)
/// on Babyface Pro FX inputs 2 and 3.
pub static INPUT_LEVEL_BFPROFX: [(&'static str, u16); 2] = [("+4dBu", 0), ("+13dBu", 1)];

/// The two pair-control lists on Fireface 802, UFX II and UFX+
/// inputs 0-7: the pair's first Level Range control offers
/// +4 dBu and Lo Gain, the second -10 dBV and +4 dBu (codes 0
/// and 1 on each).
pub static INPUT_LEVEL_PAIR_FIRST: [(&'static str, u16); 2] = [("+4dBu", 0), ("LoGain", 1)];
/// See [`INPUT_LEVEL_PAIR_FIRST`].
pub static INPUT_LEVEL_PAIR_SECOND: [(&'static str, u16); 2] = [("-10dBV", 0), ("+4dBu", 1)];

/// The Level Range options one packed input channel offers: name
/// and raw field-4 code per entry, in selector order. The list
/// stands where the channel's descriptor set carries field 4;
/// channels without the field are not offered a picker by the
/// caller. Products and channels:
///
/// - UC II (`0x24`) and UCX II (`0x25`) inputs 2-7: +13/+19 dBu.
/// - Multiface III (`0x22`), Multiface Dante (`0x23`) and
///   UFX III (`0x28`) inputs 0-7: +13/+19 dBu.
/// - Babyface Pro FX (`0x2b`) inputs 2-3: +4/+13 dBu.
/// - Fireface 802 (`0x0a`), UFX II (`0x1f`) and UFX+ (`0x1c`)
///   inputs 0-7: the pair-control lists above, by channel parity
///   within the pair.
/// - Every other packed product and channel: the template list.
///
/// Laws: TOTALCONTROL-DEVICE-PROFILE-SPEC, Level Range lists.
pub fn packed_input_level_range(product: u32, channel: usize) -> &'static [(&'static str, u16)] {
    match product {
        0x24 | 0x25 if (2..8).contains(&channel) => &INPUT_LEVEL_PLUS13,
        0x22 | 0x23 | 0x28 if channel < 8 => &INPUT_LEVEL_PLUS13,
        0x2b if (2..4).contains(&channel) => &INPUT_LEVEL_BFPROFX,
        0x0a | 0x1c | 0x1f if channel < 8 => {
            if channel % 2 == 0 {
                &INPUT_LEVEL_PAIR_FIRST
            } else {
                &INPUT_LEVEL_PAIR_SECOND
            }
        }
        _ => &INPUT_LEVEL_TEMPLATE,
    }
}

/// The playback submit parameters of one packed class and
/// product: the plane and the two destinations of the host-pan
/// sends. Only UsbH19 products `0x25` and `0x2b` state them:
/// plane 1, destinations `0x1e` then `0x1f`.
pub fn playback_submit_params(
    decoder: DumpDecoder,
    product: u32,
) -> Option<(u32, [u32; 2])> {
    if decoder == DumpDecoder::UsbH19 && (product == 0x25 || product == 0x2b) {
        Some((1, [0x1e, 0x1f]))
    } else {
        None
    }
}

/// One UsbH19 playback submit word: one host-pan value sent to
/// one destination through the cell setter and the transport.
/// The setter scales the linear value by 32768 times 8, rounds
/// half away from zero, and zeroes the result at an absolute
/// value of `0x23fff7` or above; the transport argument is
/// that value divided by 8 truncated toward zero. A transport
/// argument outside -16384..16383 shifts right by 3
/// (arithmetic) and carries bit 15 set; inside that range it
/// keeps its low 15 bits. The address is
/// `((plane + 2 × destination) × 0x20 + source) | 0x4000` in
/// bits 16 and above. Plane 2 sends no word. Laws:
/// FIREFFACE-UCX-II-PROTOCOL-SPEC section 6.
pub fn playback_submit_word(
    source: usize,
    plane: u32,
    destination: u32,
    value: f32,
) -> Option<u32> {
    if plane == 2 {
        return None;
    }
    let scaled8 = round_half_away(value * 32768.0 * 8.0);
    let kept = if scaled8.unsigned_abs() < 0x23fff7 {
        scaled8
    } else {
        0
    };
    let argument = (kept + ((kept >> 31) & 7)) >> 3;
    let value16 = if (-16384..=16383).contains(&argument) {
        argument as u32 & 0x7fff
    } else {
        ((argument >> 3) as u32 & 0x7fff) | 0x8000
    };
    let address = ((plane + destination * 2) * 0x20 + source as u32) | 0x4000;
    Some((address << 16) | value16)
}

/// The two host-pan values of one UsbH19 playback strip
/// (products `0x25` and `0x2b`): the strip FX send at the last
/// two destinations. The gain is the FX send in dB as a linear
/// gain, 2.0 at 6 dB and above, clamped to 1.0 above; a set
/// mute bit makes it 0.0; a phase-invert flag negates it. With
/// the stereo-link and M/S flags both set, the values are half
/// the gain, the second negated on odd strips. With only the
/// stereo-link flag set, the value is the gain on its own side
/// and 0.0 on the other. In mono, both values are the gain
/// times 0.71. Laws: FIREFFACE-UCX-II-PROTOCOL-SPEC section 6.
pub fn playback_pan_values(
    volume_db: f32,
    muted: bool,
    phase_invert: bool,
    stereo: bool,
    ms_proc: bool,
    odd_index: bool,
) -> [f32; 2] {
    let mut gain = if volume_db >= 6.0 {
        2.0
    } else if volume_db <= -65.0 {
        0.0
    } else {
        10f32.powf(volume_db / 20.0)
    };
    if gain > 1.0 {
        gain = 1.0;
    }
    if muted {
        gain = 0.0;
    }
    if phase_invert {
        gain = -gain;
    }
    if stereo && ms_proc {
        let first = gain * 0.5;
        let second = if odd_index { -gain * 0.5 } else { gain * 0.5 };
        [first, second]
    } else if stereo {
        if odd_index {
            [0.0, gain]
        } else {
            [gain, 0.0]
        }
    } else {
        [gain * 0.71, gain * 0.71]
    }
}

/// The FX-send destination bases of the Hm class: the
/// input/playback base and the output base. Product 7 states
/// `0xc4` and `0xc2`; every other Hm product states `0xc6` and
/// `0xc4`. Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn hm_fx_dest_bases(product: u32) -> (usize, usize) {
    if product == 7 {
        (0xc4, 0xc2)
    } else {
        (0xc6, 0xc4)
    }
}

/// The linear value of one Hm output FX-return level: 2.0 at
/// 6 dB and above, 0.0 at -65 dB and below, then the dB gain.
/// Unlike the input/playback expansion the value is not capped
/// at 1.0 and carries no mute term. Laws:
/// DIGIFACE-USB-PROTOCOL-SPEC section 6.
pub fn output_fx_linear(volume_db: f32) -> f32 {
    if volume_db >= 6.0 {
        2.0
    } else if volume_db <= -65.0 {
        0.0
    } else {
        10f32.powf(volume_db / 20.0)
    }
}

/// The settings bank parameters of one packed class: the word
/// base, the fields that send at a special base instead, and the
/// fifteen-name reverb generation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsParams {
    pub base: u32,
    /// `(field, base)` pairs overriding `base` for that field.
    pub special_fields: &'static [(u16, u32)],
    /// True while the unit's firmware is in the fifteen-name
    /// reverb-name generation: field `0x2d` (the reverb algorithm
    /// leaf) then sends through the leaf-to-wire permutation.
    pub fifteen_name: bool,
}

/// The settings parameters of one packed class, product and
/// firmware value. UsbH19 sends at base `0x30000000`, UfxP at
/// `0x30000000`, Hm at `0x3b600000`. Fields `0x11`, `0x12` and
/// `0x17` send at special base `0x30500000`: on UfxP always, on
/// UsbH19 on products `0x25` and `0x2b`. The fifteen-name state
/// follows the reverb-name generation law
/// ([`crate::presets::reverb_fifteen_name_generation`]).
pub fn settings_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
) -> Option<SettingsParams> {
    const SELECTOR_FIELDS: &[(u16, u32)] = &[(0x11, 0x3050_0000), (0x12, 0x3050_0000), (0x17, 0x3050_0000)];
    let fifteen_name = crate::presets::reverb_fifteen_name_generation(product, firmware);
    match decoder {
        DumpDecoder::UsbH19 => Some(SettingsParams {
            base: 0x3000_0000,
            special_fields: if product == 0x25 || product == 0x2b {
                SELECTOR_FIELDS
            } else {
                &[]
            },
            fifteen_name,
        }),
        DumpDecoder::UfxP => Some(SettingsParams {
            base: 0x3000_0000,
            special_fields: SELECTOR_FIELDS,
            fifteen_name,
        }),
        DumpDecoder::Hm => Some(SettingsParams {
            base: 0x3b60_0000,
            special_fields: &[],
            fifteen_name,
        }),
        // UcxUfx settings descriptor registers are full
        // addresses (`0x3c00` and above), so the bank base is 0
        // and each word is register over payload. Products 4 and
        // `0x0a` only; product 6 keeps its word-pair backend.
        DumpDecoder::UcxUfx if ucxufx_packed_product(product) => Some(SettingsParams {
            base: 0,
            special_fields: &[],
            fifteen_name,
        }),
        DumpDecoder::UcxUfx | DumpDecoder::Df => None,
    }
}

/// The words of the settings bank. `values` aligns with
/// `descriptors`; `None` is a clean cell. Field `0x2d` carries
/// the reverb algorithm leaf: in the fifteen-name generation
/// the payload passes through the leaf-to-wire permutation
/// (leaf 4..6 gains 8, leaf 7 and above loses 3); outside that
/// generation it sends unchanged.
pub fn settings_words(
    params: SettingsParams,
    descriptors: &[DescriptorEntry],
    values: &[Option<f32>],
) -> Vec<u32> {
    let mut words = Vec::new();
    for (descriptor, cell) in descriptors.iter().zip(values.iter()) {
        let Some(cell) = cell else { continue };
        if descriptor.register == 0xffff {
            continue;
        }
        let mut payload = round_half_away(cell * descriptor.factor);
        if descriptor.field == 0x2d && params.fifteen_name {
            payload = match payload {
                4..=6 => payload + 8,
                7.. => payload - 3,
                _ => payload,
            };
        }
        let base = params
            .special_fields
            .iter()
            .find(|&&(field, _)| field == descriptor.field)
            .map(|&(_, base)| base)
            .unwrap_or(params.base);
        words.push(base + (u32::from(descriptor.register) << 16) | (payload as u32 & 0xffff));
    }
    words
}

/// The sent settings selector: the Main B cell while the Speaker
/// B gate cell is above 0.5 and the Main B cell is above -0.5,
/// the Main cell otherwise.
pub fn selector_sent(main: f32, main_b: f32, speaker_b_gate: f32) -> f32 {
    if speaker_b_gate > 0.5 && main_b > -0.5 {
        main_b
    } else {
        main
    }
}

/// The selector word: the sent selector times 0.5, rounded half
/// away from zero, at the given base.
pub fn selector_word(base: u32, main: f32, main_b: f32, speaker_b_gate: f32) -> u32 {
    let payload = round_half_away(selector_sent(main, main_b, speaker_b_gate) * 0.5);
    base | (payload as u32 & 0xffff)
}

/// The field `0x18` selector word: the selector cell in the high
/// byte, the sent Main selector in the low byte, at the special
/// base `0x3e000000`.
pub fn field18_word(selector: i32, sent_main: i32) -> u32 {
    0x3e00_0000 | (((selector as u32 & 0xff) << 8) | (sent_main as u32 & 0xff))
}

/// The selector word base of one packed class, product and
/// firmware value, present only while the class sends the
/// selector word. UsbH19 sends at `0x30000000`, and at
/// `0x30500000` on products `0x25` and `0x2b`; UfxP sends at
/// `0x30500000`; Hm sends at `0x3bf80000` only at a firmware
/// value above `0x34`.
pub fn selector_base(decoder: DumpDecoder, product: u32, firmware: u16) -> Option<u32> {
    match decoder {
        DumpDecoder::UsbH19 => Some(if product == 0x25 || product == 0x2b {
            0x3050_0000
        } else {
            0x3000_0000
        }),
        DumpDecoder::UfxP => Some(0x3050_0000),
        DumpDecoder::Hm => (firmware > 0x34).then_some(0x3bf8_0000),
        // UcxUfx products 4 and `0x0a` send the selector word at
        // `0x3d000000` (fields `0x17`/`0x11`/`0x12`, value times
        // 0.5). Product 6 keeps its word-pair backend.
        DumpDecoder::UcxUfx if ucxufx_packed_product(product) => Some(0x3d00_0000),
        DumpDecoder::UcxUfx | DumpDecoder::Df => None,
    }
}

/// The six channel-name words of one channel: two name
/// characters per word, the first character in the low byte, at
/// successive `0x10000` address steps. A nonzero byte below
/// `0x20` as a signed byte sends as `.`; bytes at or above `0x80`
/// therefore send as `.`. Packing stops at the first zero byte;
/// the name pads with zero bytes.
pub fn name_tail_words(base: u32, name: &str) -> [u32; 6] {
    let mut chars = [0u8; 12];
    for (slot, byte) in chars.iter_mut().zip(name.bytes()) {
        if byte == 0 {
            break;
        }
        *slot = if (byte as i8) < 0x20 { b'.' } else { byte };
    }
    let mut words = [0u32; 6];
    for (index, word) in words.iter_mut().enumerate() {
        *word = base
            + (index as u32) * 0x1_0000
            | u32::from(chars[index * 2])
            | (u32::from(chars[index * 2 + 1]) << 8);
    }
    words
}

/// The name-tail words of one channel where the class sends a
/// name tail. UfxP sends on product `0x28`, and on products
/// `0x1c` and `0x1f` while capability bit `0x1000` is set, at
/// base `0x28000000` plus the channel times `0x80000`, with
/// input-count times `0x80000` added for an output channel.
/// UsbH19 sends on product `0x25` at base `0x32000000` plus the
/// channel times `0x80000`, with `0xa00000` added for an output
/// channel. Other classes and products send no name tail.
pub fn name_tail_words_for(
    decoder: DumpDecoder,
    product: u32,
    capability_0x1000: bool,
    channel: usize,
    input_count: usize,
    output: bool,
    name: &str,
) -> Option<[u32; 6]> {
    let base = match decoder {
        DumpDecoder::UfxP => {
            if product != 0x28 && !(capability_0x1000 && (product == 0x1c || product == 0x1f)) {
                return None;
            }
            0x2800_0000 + channel as u32 * 0x8_0000
                + if output {
                    input_count as u32 * 0x8_0000
                } else {
                    0
                }
        }
        DumpDecoder::UsbH19 => {
            if product != 0x25 {
                return None;
            }
            0x3200_0000 + channel as u32 * 0x8_0000 + if output { 0xa0_0000 } else { 0 }
        }
        DumpDecoder::Hm | DumpDecoder::UcxUfx | DumpDecoder::Df => return None,
    };
    Some(name_tail_words(base, name))
}

/// The once-per-session state of the flush tail: the heartbeat
/// word, sent once while its counter is below 6, the
/// fifty-flush watchdog that forces the clock word to resend,
/// and the shadow of the last sent ProgramKeys packed word.
#[derive(Clone, Copy, Debug)]
pub struct PackedFlushTail {
    heartbeat_counter: u32,
    watchdog: u32,
    clock_pending: bool,
    program_keys_shadow: u16,
}

impl PackedFlushTail {
    /// A fresh tail state with the given heartbeat counter
    /// value. A counter at or above 6 sends no heartbeat word.
    pub fn new(heartbeat_counter: u32) -> Self {
        Self {
            heartbeat_counter,
            watchdog: 0,
            clock_pending: false,
            program_keys_shadow: 0,
        }
    }

    /// The heartbeat word `0x3e060910` plus the counter, sent
    /// once on success; `None` once sent or at a counter of 6
    /// and above.
    pub fn take_heartbeat_word(&mut self) -> Option<u32> {
        if self.heartbeat_counter < 6 {
            let word = 0x3e06_0910 + self.heartbeat_counter;
            self.heartbeat_counter = 0xffff_ffff;
            Some(word)
        } else {
            None
        }
    }

    /// The ProgramKeys packed word `0x3e020000 | packed` while
    /// `packed` differs from the shadow of the last sent word;
    /// `None` while it matches. The shadow advances only through
    /// [`Self::store_program_keys_shadow`] after a successful
    /// send, so a failed flush resends on the next flush.
    pub fn program_keys_word(&self, packed: u32) -> Option<u32> {
        let packed = packed as u16;
        if packed != self.program_keys_shadow {
            Some(0x3e02_0000 | u32::from(packed))
        } else {
            None
        }
    }

    /// Record a successfully sent ProgramKeys packed word as the
    /// new shadow.
    pub fn store_program_keys_shadow(&mut self, packed: u32) {
        self.program_keys_shadow = packed as u16;
    }

    /// Reset the ProgramKeys shadow to the resend sentinel. The
    /// fifty-flush watchdog calls this after the flush that fires
    /// it, so the next flush resends the packed word.
    pub fn invalidate_program_keys_shadow(&mut self) {
        self.program_keys_shadow = 0xffff;
    }

    /// Advance the fifty-flush watchdog by one flush. Returns
    /// true on the flush that forces the clock words to resend,
    /// marks the clock words pending, and restarts the count.
    pub fn tick_watchdog(&mut self) -> bool {
        if self.watchdog < 0x32 {
            self.watchdog += 1;
            false
        } else {
            self.watchdog = 0;
            self.clock_pending = true;
            true
        }
    }

    /// Take the local-time clock words while pending and the
    /// second reads zero: the time word then the date word.
    /// Pending clears on emission. While the second is nonzero
    /// or no clock is pending, nothing is taken and pending is
    /// kept. Laws: FIREFFACE-UFX-II-PROTOCOL-SPEC section 6.
    pub fn take_clock_words(
        &mut self,
        year: u16,
        month: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
    ) -> Option<[u32; 2]> {
        if !self.clock_pending || second != 0 {
            return None;
        }
        self.clock_pending = false;
        Some(clock_words(year, month, day, hour, minute))
    }
}

/// The local-time clock words: the time word
/// `0x3e080000 | hour<<8 | minute`, then the date word
/// `0x3e090000 | year_byte<<9 | month<<5 | day`. The year byte
/// for a year above 2000 is the low year byte plus `0x30`
/// (the year minus 2000 modulo 256). Laws:
/// FIREFFACE-UFX-II-PROTOCOL-SPEC section 6.
pub fn clock_words(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> [u32; 2] {
    let year_byte: u32 = if year > 2000 {
        (year as u8).wrapping_add(0x30) as u32
    } else {
        0
    };
    [
        0x3e08_0000 | (u32::from(hour) << 8) | u32::from(minute),
        0x3e09_0000 | (year_byte << 9) | (u32::from(month) << 5) | u32::from(day),
    ]
}

/// The Hm queue parameters of one product and rate code: the
/// entry capacity and the drain timer constants. The rate band
/// is `min(rate_code / 3, 2)` with capacities 4096, 2048 and
/// 1024; products `0x09`, `0x20` and `0x2c` halve the capacity.
/// Product `0x1d` queues at 2048, 1024 or 512 entries by rate
/// band. The first drain delay is 30 ms, the period 20 ms, and a
/// run skips when at most 10 ms elapsed since the previous run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HmQueueParams {
    pub capacity: usize,
    pub first_delay_ms: u32,
    pub period_ms: u32,
    pub skip_elapsed_ms: u32,
}

/// The Hm queue parameters of one product and rate code.
pub fn hm_queue_params(product: u32, rate_code: u32) -> HmQueueParams {
    let band = (rate_code / 3).min(2) as usize;
    let mut capacity = [4096usize, 2048, 1024][band];
    if product == 0x1d {
        capacity = [2048usize, 1024, 512][band];
    } else if matches!(product, 0x09 | 0x20 | 0x2c) {
        capacity /= 2;
    }
    HmQueueParams {
        capacity,
        first_delay_ms: 30,
        period_ms: 20,
        skip_elapsed_ms: 10,
    }
}

/// The queued cell law of the Hm class: input and playback sends
/// queue into a slot table instead of writing at once. The slot
/// index is destination times `0x200`, plus `0x100` for a
/// playback send, plus the source. A level-0 write removes a
/// queued entry. A new entry submits at once; on failure the
/// entry rolls back: it clears, its slot restores the empty
/// sentinel, and the count decrements. The drain submits each
/// queued slot in ascending order and clears it on success.
/// Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
#[derive(Clone, Debug)]
pub struct HmCellQueue {
    /// Scaled level per slot (`value * 32768`, rounded half away
    /// from zero); `None` is the empty sentinel state.
    slots: Vec<Option<i32>>,
    queued: usize,
    capacity: usize,
}

impl Default for HmCellQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl HmCellQueue {
    /// The slot table size: 4096 slots.
    pub const SLOT_COUNT: usize = 0x1000;

    /// An empty queue at the full 4096-entry capacity.
    pub fn new() -> Self {
        Self::with_capacity(Self::SLOT_COUNT)
    }

    /// An empty queue holding at most `capacity` entries.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: vec![None; Self::SLOT_COUNT],
            queued: 0,
            capacity: capacity.min(Self::SLOT_COUNT),
        }
    }

    /// The slot index of one send: destination times `0x200`,
    /// plus `0x100` for a playback send, plus the source.
    pub fn slot_index(playback: bool, source: usize, destination: usize) -> usize {
        destination * 0x200 + if playback { 0x100 } else { 0 } + source
    }

    /// The number of queued entries.
    pub fn queued(&self) -> usize {
        self.queued
    }

    /// The entry capacity of the queue.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The scaled level queued at one slot, if any.
    pub fn queued_value(&self, slot: usize) -> Option<i32> {
        self.slots.get(slot).copied().flatten()
    }

    /// Queue one send and submit it at once through `submit`,
    /// which receives the slot index, the scaled level and
    /// whether the entry is new, and reports device success. A
    /// level of exactly 0 removes any queued entry and submits
    /// nothing. A new entry at capacity submits nothing and
    /// returns false. Returns false when the submit failed.
    pub fn enqueue(
        &mut self,
        playback: bool,
        source: usize,
        destination: usize,
        level_linear: f32,
        submit: &mut dyn FnMut(usize, i32, bool) -> bool,
    ) -> bool {
        let slot = Self::slot_index(playback, source, destination);
        if slot >= Self::SLOT_COUNT {
            return false;
        }
        let scaled = round_half_away(level_linear * 32768.0);
        if scaled == 0 {
            if self.slots[slot].take().is_some() {
                self.queued -= 1;
            }
            return true;
        }
        let is_new = self.slots[slot].is_none();
        if is_new && self.queued >= self.capacity {
            return false;
        }
        let previous = self.slots[slot];
        self.slots[slot] = Some(scaled);
        if is_new {
            self.queued += 1;
        }
        if submit(slot, scaled, is_new) {
            true
        } else {
            self.slots[slot] = previous;
            if is_new {
                self.queued -= 1;
            }
            false
        }
    }

    /// Drain the queue in ascending slot order, submitting each
    /// queued slot through `submit` and clearing it on success.
    /// Returns the number of entries drained. A failed submit
    /// stops the drain and keeps its entry queued.
    pub fn drain(&mut self, submit: &mut dyn FnMut(usize) -> bool) -> usize {
        let mut drained = 0;
        for slot in 0..self.capacity.min(Self::SLOT_COUNT) {
            if self.slots[slot].is_none() {
                continue;
            }
            if !submit(slot) {
                break;
            }
            self.slots[slot] = None;
            self.queued -= 1;
            drained += 1;
        }
        drained
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fireface::descriptors::*;

    fn cell(descriptors: &[DescriptorEntry], field: u16, value: f32) -> Vec<Option<f32>> {
        descriptors
            .iter()
            .map(|d| (d.field == field).then_some(value))
            .collect()
    }

    fn entry(field: u16, register: u16, factor: f32) -> DescriptorEntry {
        DescriptorEntry {
            field,
            register,
            factor,
        }
    }

    #[test]
    fn payload_rounds_half_away_from_zero() {
        assert_eq!(round_half_away(0.5), 1);
        assert_eq!(round_half_away(-0.5), -1);
        assert_eq!(round_half_away(2.49), 2);
        assert_eq!(round_half_away(-2.49), -2);
        assert_eq!(scaled_payload(-1.0, 1.0), 0xffff);
        assert_eq!(scaled_payload(0.25, 10.0), 3);
    }

    #[test]
    fn a_strip_word_places_layout_register_and_payload() {
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        assert_eq!(layout.channel_stride, 0x40);
        assert_eq!(
            strip_word(layout, PackedWordForm::Full16, 1, 2, 7),
            0x0042_0007
        );
        let layout = input_layout(DumpDecoder::UfxP).expect("layout");
        assert_eq!(layout.channel_stride, 0x30);
        assert_eq!(
            strip_word(layout, PackedWordForm::Full16, 1, 2, 7),
            0x0032_0007
        );
        let layout = input_layout(DumpDecoder::Hm).expect("layout");
        assert_eq!(layout.channel_stride, 0x26);
        assert_eq!(
            strip_word(layout, PackedWordForm::Full16, 1, 2, 7),
            0x0028_0007
        );
        // UcxUfx packs at stride `0x100`, but only products 4
        // and `0x0a` state strip parameters; product 6 does not.
        let layout = input_layout(DumpDecoder::UcxUfx).expect("layout");
        assert_eq!(layout.channel_stride, 0x100);
        assert!(input_strip_params(DumpDecoder::UcxUfx, 0x06, 0).is_none());
        assert!(input_strip_params(DumpDecoder::UcxUfx, 4, 0).is_some());
        assert!(input_strip_params(DumpDecoder::UcxUfx, 0x0a, 0).is_some());
    }

    #[test]
    fn hm_product_8_packs_at_15_bits_only_above_firmware_0x34() {
        let layout = input_layout(DumpDecoder::Hm).expect("layout");
        let params = input_strip_params(DumpDecoder::Hm, 8, 0x40).expect("params");
        assert_eq!(params.form, PackedWordForm::Low15);
        // Element 0x28 shifted by 15, payload keeps 15 bits.
        assert_eq!(
            strip_word(layout, params.form, 1, 2, 0xffff),
            (0x28 << 15) | 0x7fff
        );
        // The no-dump value 1000 packs at 16 bits.
        let params = input_strip_params(DumpDecoder::Hm, 8, 1000).expect("params");
        assert_eq!(params.form, PackedWordForm::Full16);
        let params = input_strip_params(DumpDecoder::Hm, 8, 0x34).expect("params");
        assert_eq!(params.form, PackedWordForm::Full16);
        // Other Hm products pack at 16 bits at any firmware value.
        let params = input_strip_params(DumpDecoder::Hm, 0x20, 0x40).expect("params");
        assert_eq!(params.form, PackedWordForm::Full16);
    }

    #[test]
    fn a_strip_scan_sends_only_dirty_cells() {
        let params = input_strip_params(DumpDecoder::UsbH19, 0x25, 0).expect("params");
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let values = vec![
            cell(&set.input, 0x02, 1.0),
            vec![None; set.input.len()],
        ];
        let words = strip_words(params, layout, &set.input, &values, false, &[]);
        assert_eq!(words, vec![0x0000_0001]);
    }

    #[test]
    fn a_flag_bit0_field_stops_at_the_class_threshold() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = input_strip_params(DumpDecoder::UsbH19, 0x25, 0).expect("params");
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let mut values: Vec<Vec<Option<f32>>> = (0..9)
            .map(|_| vec![None; set.input.len()])
            .collect();
        values[7] = cell(&set.input, 0x04, 1.0);
        values[8] = cell(&set.input, 0x04, 1.0);
        let words = strip_words(params, layout, &set.input, &values, false, &[]);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0] >> 16, 7 * 0x40 + 9);
    }

    #[test]
    fn channel_limited_fields_stop_at_their_product_bound() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x24, 0x20);
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let mut values: Vec<Vec<Option<f32>>> = (0..5)
            .map(|_| vec![None; set.input.len()])
            .collect();
        values[3] = cell(&set.input, 0x06, 1.0);
        values[4] = cell(&set.input, 0x06, 1.0);
        // Product 0x24 limits field 0x06 to channels below 4.
        let params = input_strip_params(DumpDecoder::UsbH19, 0x24, 0).expect("params");
        assert_eq!(strip_words(params, layout, &set.input, &values, false, &[]).len(), 1);
        // Product 0x22 carries no such limit.
        let params = input_strip_params(DumpDecoder::UsbH19, 0x22, 0).expect("params");
        assert_eq!(strip_words(params, layout, &set.input, &values, false, &[]).len(), 2);
        // UfxP sends fields 0x0d/0x0e/0x06 only at channels at
        // or above 8, and field 0x04 only below channel 8.
        let params = input_strip_params(DumpDecoder::UfxP, 0x1f, 0).expect("params");
        let layout = input_layout(DumpDecoder::UfxP).expect("layout");
        let descriptors = [entry(0x0d, 0, 1.0)];
        let values: Vec<Vec<Option<f32>>> = (0..9).map(|_| vec![Some(1.0)]).collect();
        assert_eq!(strip_words(params, layout, &descriptors, &values, false, &[]).len(), 1);
        let descriptors = [entry(0x04, 0, 1.0)];
        assert_eq!(strip_words(params, layout, &descriptors, &values, false, &[]).len(), 8);
    }

    #[test]
    fn the_field_bound_follows_capability_bit_0x1000() {
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let descriptors = [entry(0x34, 3, 1.0), entry(0x32, 4, 1.0)];
        let values = vec![vec![Some(1.0), Some(1.0)]];
        // Without the capability bit the bound is 0x33: field
        // 0x34 sends no word.
        let params = output_strip_params(DumpDecoder::UsbH19, 0x25, 0, false).expect("params");
        let words = strip_words(params, layout, &descriptors, &values, true, &[]);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0] >> 16 & 0xff, 4);
        // With the bit the bound is 0x35: both fields send.
        let params = output_strip_params(DumpDecoder::UsbH19, 0x25, 0, true).expect("params");
        assert_eq!(strip_words(params, layout, &descriptors, &values, true, &[]).len(), 2);
    }

    #[test]
    fn field_0x0c_sends_no_packed_output_word_on_usbh19_and_ufxp() {
        let descriptors = [entry(0x0c, 5, 1.0)];
        let values = vec![vec![Some(1.0)]];
        for decoder in [DumpDecoder::UsbH19, DumpDecoder::UfxP] {
            let params = output_strip_params(decoder, 0x25, 0, false).expect("params");
            let layout = input_layout(decoder).expect("layout");
            assert!(strip_words(params, layout, &descriptors, &values, true, &[]).is_empty());
        }
        // Hm states no such skip.
        let params = output_strip_params(DumpDecoder::Hm, 8, 0, false).expect("params");
        let layout = input_layout(DumpDecoder::Hm).expect("layout");
        assert_eq!(strip_words(params, layout, &descriptors, &values, true, &[]).len(), 1);
    }

    #[test]
    fn the_ufxp_playback_layout_places_the_playback_base() {
        let params = playback_strip_params(DumpDecoder::UfxP, 0x1f, 0).expect("params");
        assert_eq!(params.field_bound, 0x0c);
        let layout = playback_layout(DumpDecoder::UfxP, 8, 4).expect("layout");
        // Base (8+4)*0x30, channel stride 0x0a, register 2.
        assert_eq!(
            strip_word(layout, params.form, 1, 2, 7),
            (((12 * 0x30 + 0x0a + 2) as u32) << 16) | 7
        );
        assert!(playback_layout(DumpDecoder::UsbH19, 8, 4).is_none());
        assert!(playback_strip_params(DumpDecoder::UsbH19, 0x25, 0).is_none());
        assert!(playback_strip_params(DumpDecoder::Hm, 8, 0).is_none());
        // Presence is separate from layout: UsbH19 states playback
        // cells on 0x25/0x2b without a stated strip layout.
        assert!(playback_strip_present(DumpDecoder::UsbH19, 0x25));
        assert!(playback_strip_present(DumpDecoder::UsbH19, 0x2b));
        assert!(!playback_strip_present(DumpDecoder::UsbH19, 0x22));
        assert!(playback_strip_present(DumpDecoder::UfxP, 0x28));
        assert!(!playback_strip_present(DumpDecoder::Hm, 8));
    }

    #[test]
    fn the_main_flush_scan_is_gated_on_hm_products_7_and_8() {
        assert!(main_flush_present(DumpDecoder::Hm, 7));
        assert!(main_flush_present(DumpDecoder::Hm, 8));
        assert!(!main_flush_present(DumpDecoder::Hm, 9));
        assert!(!main_flush_present(DumpDecoder::Hm, 0x20));
        assert!(!main_flush_present(DumpDecoder::Hm, 0x2c));
        assert!(main_flush_present(DumpDecoder::UsbH19, 0x22));
        assert!(main_flush_present(DumpDecoder::UfxP, 0x1c));
        assert!(!main_flush_present(DumpDecoder::UcxUfx, 0x06));
        assert!(main_flush_present(DumpDecoder::UcxUfx, 4));
        assert!(main_flush_present(DumpDecoder::UcxUfx, 0x0a));
    }

    #[test]
    fn field_0x0b_clamps_before_the_factor() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = input_strip_params(DumpDecoder::UsbH19, 0x25, 0).expect("params");
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let values = vec![cell(&set.input, 0x0b, 3.0)];
        let words = strip_words(params, layout, &set.input, &values, false, &[]);
        assert_eq!(words, vec![0x0001_0000]);
    }

    #[test]
    fn field_0_on_an_even_channel_also_sends_at_the_next_channel() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = input_strip_params(DumpDecoder::UsbH19, 0x25, 0).expect("params");
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let values = vec![cell(&set.input, 0x00, 2.0), vec![None; set.input.len()]];
        let words = strip_words(params, layout, &set.input, &values, false, &[]);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0] >> 16, 2);
        assert_eq!(words[1] >> 16, 0x40 + 2);
        assert_eq!(words[0] & 0xffff, words[1] & 0xffff);
    }

    #[test]
    fn an_output_field_0x03_sends_off_while_mute_forced() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = output_strip_params(DumpDecoder::UsbH19, 0x25, 0, false).expect("params");
        let layout = input_layout(DumpDecoder::UsbH19).expect("layout");
        let values = vec![cell(&set.output, 0x03, -3.0)];
        let words = strip_words(params, layout, &set.output, &values, true, &[true]);
        assert_eq!(words, vec![0x0003_0000 | ((-650i32 as u32) & 0xffff)]);
        let words = strip_words(params, layout, &set.output, &values, true, &[false]);
        assert_eq!(words, vec![0x0003_0000 | ((-30i32 as u32) & 0xffff)]);
    }

    #[test]
    fn the_output_triple_carries_level_pan_and_mute_payloads() {
        let layout = output_layout(DumpDecoder::UsbH19, 4).expect("layout");
        // Input count 4, channel 1: base element (4+1)*0x40 = 0x140.
        let words = output_triple_words(layout, PackedWordForm::Full16, 1, -6.0, 0.5, true, false);
        assert_eq!(words[0], 0x0140_0000 | ((-60i32 as u32) & 0xffff));
        assert_eq!(words[1], 0x0141_0000 | 50);
        assert_eq!(words[2], 0x0142_0001);
        let words = output_triple_words(layout, PackedWordForm::Full16, 1, 9.0, 0.0, true, true);
        assert_eq!(words[0] & 0xffff, 60);
        assert_eq!(words[2] & 0xffff, 2);
        let words = output_triple_words(layout, PackedWordForm::Full16, 1, 0.0, 0.0, false, false);
        assert_eq!(words[2] & 0xffff, 0);
    }

    #[test]
    fn output_dsp_words_carry_the_class_base_and_stride() {
        let descriptors = [entry(0x36, 0, 100.0)];
        let values = vec![vec![None], vec![Some(1.0)]];
        let params = output_dsp_params(DumpDecoder::UsbH19, 0x25, 0, true).expect("params");
        assert_eq!(
            output_dsp_words(params, &descriptors, &values),
            vec![(((0x3400 + 0x20) as u32) << 16) | 100]
        );
        let params = output_dsp_params(DumpDecoder::UfxP, 0x1f, 0, true).expect("params");
        assert_eq!(
            output_dsp_words(params, &descriptors, &values),
            vec![(((0x30a0 + 0x20) as u32) << 16) | 100]
        );
        let params = output_dsp_params(DumpDecoder::Hm, 8, 0, true).expect("params");
        assert_eq!(
            output_dsp_words(params, &descriptors, &values),
            vec![(((0x4000 + 0x24) as u32) << 16) | 100]
        );
        assert!(output_dsp_params(DumpDecoder::UfxP, 0x1f, 0, false).is_none());
        assert!(output_dsp_params(DumpDecoder::UcxUfx, 0x06, 0, true).is_none());
    }

    #[test]
    fn a_matrix_ring_entry_packs_level_and_pan_words_from_the_form() {
        let entry = matrix_ring_entry(3, 5, -6.5, -0.25);
        assert_eq!(entry.level, -65);
        assert_eq!(entry.pan, -25);
        let form = matrix_ring_form(DumpDecoder::UsbH19, 0x25).expect("form");
        let words = matrix_ring_words(&form, &entry);
        let address = ((0x2000 | (5 << 6) | 3) << 16) as u32;
        assert_eq!(words[0], address | ((-65i32 as u32) & 0x7fff));
        assert_eq!(words[1], address | 0x8000 | ((-25i32 as u32) & 0x7fff));

        let form = matrix_ring_form(DumpDecoder::Hm, 8).expect("form");
        let words = matrix_ring_words(&form, &entry);
        let address = ((((3u32 | 0x700) << 8) | 5) << 12) as u32;
        assert_eq!(words[0], address | ((-65i32 as u32) & 0x7ff));
        assert_eq!(words[1], address | 0x800 | ((-25i32 as u32) & 0x7ff));

        // Hm states a matrix block only on product 8; UfxP states
        // no ring word form.
        assert!(matrix_ring_form(DumpDecoder::Hm, 0x20).is_none());
        assert!(matrix_ring_form(DumpDecoder::UfxP, 0x1f).is_none());
    }

    #[test]
    fn a_matrix_ring_entry_at_the_pan_guard_sends_no_pan_word() {
        let form = matrix_ring_form(DumpDecoder::UsbH19, 0x25).expect("form");
        let mut entry = matrix_ring_entry(0, 0, 0.0, 1.0);
        entry.pan = 101;
        assert_eq!(matrix_ring_words(&form, &entry).len(), 1);
        entry.pan = 100;
        assert_eq!(matrix_ring_words(&form, &entry).len(), 2);
    }

    #[test]
    fn settings_words_apply_the_reverb_kind_leaf_permutation_and_special_bases() {
        // Product 0x20 is outside the fifteen-name generation
        // table, so it is always in the fifteen-name generation.
        let params = settings_params(DumpDecoder::Hm, 0x20, 0).expect("params");
        assert_eq!(params.base, 0x3b60_0000);
        assert!(params.fifteen_name);
        let descriptors = [entry(0x2d, 0, 1.0)];
        assert_eq!(settings_words(params, &descriptors, &[Some(5.0)]), vec![0x3b60_000d]);
        assert_eq!(settings_words(params, &descriptors, &[Some(9.0)]), vec![0x3b60_0006]);
        assert_eq!(settings_words(params, &descriptors, &[Some(2.0)]), vec![0x3b60_0002]);
        assert_eq!(settings_words(params, &descriptors, &[None]), Vec::<u32>::new());
        assert!(settings_params(DumpDecoder::UcxUfx, 0x06, 0).is_none());
        // Products 4 and `0x0a` send settings at base 0: their
        // descriptor registers are full addresses.
        let params = settings_params(DumpDecoder::UcxUfx, 0x0a, 8).expect("params");
        assert_eq!(params.base, 0);
        assert!(params.fifteen_name);
        let descriptors = [entry(0x2c, 0x3c00, 1.0)];
        assert_eq!(
            settings_words(params, &descriptors, &[Some(1.0)]),
            vec![0x3c00_0001]
        );
        // Product 8 below firmware 0x24 is outside the
        // generation: the leaf sends unchanged.
        let params = settings_params(DumpDecoder::Hm, 8, 0x10).expect("params");
        assert!(!params.fifteen_name);
        let descriptors = [entry(0x2c, 0, 1.0)];
        assert_eq!(settings_words(params, &descriptors, &[Some(5.0)]), vec![0x3b60_0005]);
        // Fields 0x11/0x12/0x17 send at the special base on
        // UsbH19 product 0x25 and on UfxP, not on other UsbH19
        // products.
        let descriptors = [entry(0x11, 2, 1.0)];
        let params = settings_params(DumpDecoder::UsbH19, 0x25, 0).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3052_0003]);
        let params = settings_params(DumpDecoder::UsbH19, 0x22, 0).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3002_0003]);
        let params = settings_params(DumpDecoder::UfxP, 0x1f, 0).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3052_0003]);
    }

    #[test]
    fn a_ufxp_matrix_send_packs_level_then_pan_words() {
        assert!(ufxp_matrix_present(DumpDecoder::UfxP));
        assert!(!ufxp_matrix_present(DumpDecoder::UsbH19));
        // Source 4, destination 3, level -2.5 dB, pan 0.
        let words = ufxp_matrix_words(4, 3, -2.5, 0.0, None, 0);
        let level_word = (((4 | 0x100) << 7 | 3) << 15) | ((-25i32 as u32) & 0x1fff);
        assert_eq!(words, vec![level_word]);
        // Pan 0.4 sends the pan word with value bit 14 set.
        let words = ufxp_matrix_words(4, 3, -2.5, 0.4, Some(-25), 0);
        let pan_word = 0x4000_4000 | (((4 << 7) | 3) << 15) | 40;
        assert_eq!(words, vec![pan_word]);
        // Pan back to 0 with a changed level folds bit 13 into
        // the level word and sends no pan word.
        let words = ufxp_matrix_words(4, 3, -3.0, 0.0, Some(-25), 40);
        let folded = (((4 | 0x100) << 7 | 3) << 15) | 0x2000 | ((-30i32 as u32) & 0x1fff);
        assert_eq!(words, vec![folded]);
        // Cached payloads send nothing; a pan above 100 sends
        // no pan word; the level clamps to -4096..4095.
        assert!(ufxp_matrix_words(4, 3, -2.5, 0.4, Some(-25), 40).is_empty());
        let words = ufxp_matrix_words(4, 3, -2.5, 1.01, Some(-25), 0);
        assert!(words.is_empty());
        let words = ufxp_matrix_words(0, 0, 500.0, 0.0, None, 0);
        assert_eq!(words[0] & 0x1fff, 4095);
    }

    #[test]
    fn a_ucxufx_matrix_send_packs_tenths_pan_then_coefficient_words() {
        // Input source 2 to destination 3, -6 dB, pan 0.25,
        // linked destination: tenths level word, tenths pan
        // word, coefficient word.
        let words = ucxufx_matrix_words(30, 2, 3, -6.0, 0.25, true);
        assert_eq!(words, vec![0x21e2_fc40, 0x21e2_0198, 0x40c2_8804]);
        // A split destination pair sets bit 2 of both tenths
        // words.
        let words = ucxufx_matrix_words(30, 2, 3, -6.0, 0.25, false);
        assert_eq!(words[0] & 0xffff, 0xfc44);
        assert_eq!(words[1] & 0xffff, 0x019c);
        // A playback source (family 1) sends no tenths words:
        // only the coefficient word at the family-1 element.
        let words = ucxufx_matrix_words(30, 30, 3, -6.0, 0.25, true);
        assert_eq!(words, vec![0x40e0_8804]);
        // At or below -65 dB the coefficient is zero.
        let words = ucxufx_matrix_words(30, 30, 3, -70.0, 0.0, true);
        assert_eq!(words, vec![0x40e0_0000]);
        // The selector word of products 4 and `0x0a` sits at
        // `0x3d000000`; product 6 states none.
        assert_eq!(
            selector_base(DumpDecoder::UcxUfx, 4, 0),
            Some(0x3d00_0000)
        );
        assert_eq!(
            selector_base(DumpDecoder::UcxUfx, 0x0a, 0),
            Some(0x3d00_0000)
        );
        assert_eq!(selector_base(DumpDecoder::UcxUfx, 0x06, 0), None);
    }

    #[test]
    fn ucxufx_input_fields_4_and_5_stop_at_their_product_bounds() {
        let layout = input_layout(DumpDecoder::UcxUfx).expect("layout");
        let descriptors = [entry(0x04, 7, 1.0), entry(0x05, 7, 10.0)];
        let values: Vec<Vec<Option<f32>>> = (0..13).map(|_| vec![Some(1.0), Some(2.0)]).collect();
        // Product 4: field 4 below channel 8, field 5 at or
        // above channel 8, both at register 7, and the
        // flag-bit-0 threshold 12 stops both at channel 12.
        let params = input_strip_params(DumpDecoder::UcxUfx, 4, 0).expect("params");
        let words = strip_words(params, layout, &descriptors, &values, false, &[]);
        assert_eq!(words.len(), 8 + 4);
        assert!(words.iter().take(8).all(|word| word >> 16 & 0xff == 7));
        assert!(words.iter().skip(8).all(|word| word >> 16 & 0xff == 7));
        // Product `0x0a`: field 4 below channel 8 at forced
        // register 8; field 5 below channel 8 at register 7.
        let params = input_strip_params(DumpDecoder::UcxUfx, 0x0a, 0).expect("params");
        let words = strip_words(params, layout, &descriptors, &values, false, &[]);
        assert_eq!(words.len(), 16);
        assert_eq!(words[0] >> 16 & 0xff, 8);
        assert_eq!(words[1] >> 16 & 0xff, 7);
        // The output descriptor loop skips field `0x02` on
        // UcxUfx products.
        let out_descriptors = [entry(0x02, 2, 1.0), entry(0x03, 3, 10.0)];
        let out_values = vec![vec![Some(1.0), Some(-3.0)]];
        let params =
            output_strip_params(DumpDecoder::UcxUfx, 0x0a, 0, false).expect("params");
        let out_words = strip_words(params, layout, &out_descriptors, &out_values, true, &[]);
        assert_eq!(out_words.len(), 1);
        assert_eq!(out_words[0] >> 16 & 0xff, 3);
        assert!(output_strip_params(DumpDecoder::UcxUfx, 0x06, 0, false).is_none());
    }

    #[test]
    fn a_queued_submit_word_packs_address_value_and_mode_renumbering() {
        // Source 3, destination 5, input send, linear 0.5:
        // scaled 16384 is outside the 15-bit range, so it
        // shifts by 3 and carries bit 15.
        assert_eq!(
            queued_submit_word(false, 3, 5, 0.5, 1, true),
            (((5 << 9) | 3) << 16) | 0x8000 | 2048
        );
        // Playback sources carry the 0x100 address bit.
        assert_eq!(
            queued_submit_word(true, 3, 5, 0.0, 1, true) >> 16,
            (5 << 9) | 0x100 | 3
        );
        // A value outside the 15-bit range shifts by 3 with
        // bit 15 set: linear 1.0 scales to 32768.
        assert_eq!(queued_submit_word(false, 0, 0, 1.0, 1, true) & 0xffff, 0x8000 | 4096);
        // With the gate set, mode 3 renumbers source and
        // destination fields in 0x40..0x80 by -0x20; mode 6
        // loses a further 0x10. Without the gate, or at mode
        // 1, the fields send unchanged.
        assert_eq!(queued_submit_word(false, 0x50, 0x50, 0.0, 3, true) >> 16, (0x30 << 9) | 0x30);
        assert_eq!(queued_submit_word(false, 0x50, 0x50, 0.0, 6, true) >> 16, (0x20 << 9) | 0x20);
        assert_eq!(queued_submit_word(false, 0x50, 0x50, 0.0, 6, false) >> 16, (0x50 << 9) | 0x50);
        assert_eq!(queued_submit_word(false, 0x50, 0x50, 0.0, 1, true) >> 16, (0x50 << 9) | 0x50);
        // The mode maps from the info-word nibble; the gate
        // holds only on product 0x27 with status bit 20 clear
        // and the zero flag zero.
        let modes: Vec<u8> = (0..16).map(queued_mode_from_info_nibble).collect();
        assert_eq!(modes, vec![0, 1, 2, 2, 3, 4, 5, 5, 6, 7, 8, 8, 0, 0, 0, 0]);
        assert!(queued_renumber_gate(0x27, false, true));
        assert!(!queued_renumber_gate(0x27, true, true));
        assert!(!queued_renumber_gate(0x27, false, false));
        assert!(!queued_renumber_gate(0x1e, false, true));
    }

    #[test]
    fn queued_device_words_form_bind_and_update() {
        // New entry: value word then address word. Slot 5,
        // address 0x607, packed 0x8800.
        let packed = queued_packed_value(16384);
        assert_eq!(packed, 0x8800);
        assert_eq!(
            queued_device_words(5, 0x607, packed, true),
            vec![0x0005_8800, 0x4005_0607]
        );
        // Update: value word only.
        assert_eq!(
            queued_device_words(5, 0x607, packed, false),
            vec![0x0005_8800]
        );
        // Address bit 16 lands in bit 31 of both high halves.
        assert_eq!(
            queued_device_words(9, 0x1_0401, 0x1234, true),
            vec![0x8009_1234, 0xc009_0401]
        );
        // Level-0 removal: zero value word for the bound slot.
        assert_eq!(queued_device_words(5, 0x607, 0, false), vec![0x0005_0000]);
    }

    #[test]
    fn queued_init_sweep_counts_and_words() {
        assert_eq!(queued_init_slot_count(0x20), 0x800);
        assert_eq!(queued_init_slot_count(0x09), 0x800);
        assert_eq!(queued_init_slot_count(0x1e), 0x800);
        assert_eq!(queued_init_slot_count(0x21), 0x1000);
        assert_eq!(queued_init_slot_count(0x2c), 0x1000);
        assert_eq!(queued_init_slot_count(0x1d), 0x800);
        let words = queued_init_words(0x20);
        assert_eq!(words.len(), 0x800);
        assert_eq!(words[0], 0xc000_ffff);
        assert_eq!(words[7], 0xc007_ffff);
        assert_eq!(words[0x7ff], 0xc7ff_ffff);
    }

    #[test]
    fn queued_slot_bindings_allocate_reuse_and_unbind() {
        let mut bindings = QueuedSlotBindings::new(2);
        let address_a = HmCellQueue::slot_index(false, 0, 0);
        let address_b = HmCellQueue::slot_index(false, 1, 0);
        assert_eq!(bindings.bind(address_a), Some((0, true)));
        assert_eq!(bindings.bind(address_b), Some((1, true)));
        // Already bound: existing slot, not new.
        assert_eq!(bindings.bind(address_a), Some((0, false)));
        // Pool exhausted.
        assert_eq!(bindings.bind(HmCellQueue::slot_index(false, 2, 0)), None);
        // Unbind frees the slot for reuse.
        assert_eq!(bindings.unbind(address_a), Some(0));
        assert_eq!(bindings.queue_slot(address_a), None);
        assert_eq!(bindings.bind(HmCellQueue::slot_index(false, 2, 0)), Some((0, true)));
        // Out-of-range address slot binds nothing.
        assert_eq!(bindings.bind(usize::MAX), None);
    }

    #[test]
    fn queued_output_level_ep0_form_and_gate() {
        assert_eq!(queued_output_level_ep0(7, 0x1234), (0x1234, 0x107));
        assert_eq!(queued_output_level_ep0(0x107, 0), (0, 0x107));
        assert!(queued_output_level_suppressed(0));
        assert!(queued_output_level_suppressed(5));
        assert!(!queued_output_level_suppressed(6));
        assert!(!queued_output_level_suppressed(100));
    }

    #[test]
    fn madiface_pro_gain_ep0_form() {
        assert_eq!(MADIFACE_PRO_GAIN_REQUEST, 0x1a);
        // Channels 0/1: (v % 3) << 5 | v / 3 below 63.
        assert_eq!(madiface_pro_gain_ep0(0, 0), (0, 0));
        assert_eq!(madiface_pro_gain_ep0(1, 30), ((0 << 5) | 10, 1));
        assert_eq!(madiface_pro_gain_ep0(0, 62), ((2 << 5) | 20, 0));
        // At 63 and above: (v - 60) << 5 | 20.
        assert_eq!(madiface_pro_gain_ep0(0, 63), ((3 << 5) | 20, 0));
        assert_eq!(madiface_pro_gain_ep0(1, 65), ((5 << 5) | 20, 1));
        // Channels 2 and above: verbatim half-dB count.
        assert_eq!(madiface_pro_gain_ep0(2, 9), (9, 2));
        assert_eq!(madiface_pro_gain_ep0(3, 18), (18, 3));
    }

    #[test]
    fn madiface_pro_switch_ep0_form() {
        assert_eq!(MADIFACE_PRO_SWITCH_REQUEST, 0x12);
        // Phantom: bit 0 on input 0, bit 1 on input 1.
        assert_eq!(madiface_pro_phantom_ep0(0, true), Some((0x0001, 0x0001)));
        assert_eq!(madiface_pro_phantom_ep0(1, false), Some((0, 0x0002)));
        assert_eq!(madiface_pro_phantom_ep0(2, true), None);
        // Pad: bit 4 on input 0, bit 5 on input 1.
        assert_eq!(madiface_pro_pad_ep0(0, true), Some((0x0010, 0x0010)));
        assert_eq!(madiface_pro_pad_ep0(1, false), Some((0, 0x0020)));
        assert_eq!(madiface_pro_pad_ep0(2, true), None);
        // Instrument: bit 3 on input 2, bit 2 on input 3
        // (reversed channel order).
        assert_eq!(
            madiface_pro_instrument_ep0(2, true),
            Some((0x0008, 0x0008))
        );
        assert_eq!(
            madiface_pro_instrument_ep0(3, false),
            Some((0, 0x0004))
        );
        assert_eq!(madiface_pro_instrument_ep0(0, true), None);
    }

    #[test]
    fn the_df_mode_low3_map_and_transport_mode_dispatch() {
        // Df: bits 0..2 of the fourth info word map
        // 0,1,2,3,4,5,6 to 0,1,2,4,5,7,8, and 7 to 0.
        let modes: Vec<u8> = (0..8)
            .map(|value| queued_mode_from_info_low3(value))
            .collect();
        assert_eq!(modes, vec![0, 1, 2, 4, 5, 7, 8, 0]);
        // Unrelated bits in the word do not reach the map.
        assert_eq!(queued_mode_from_info_low3(0xffff_fff9), 1);
        // The Df arm reads the fourth word; every other queued
        // class reads bits 24..27 of the second word.
        assert_eq!(queued_transport_mode(DumpDecoder::Df, 0x0c00_0000, 3), 4);
        assert_eq!(queued_transport_mode(DumpDecoder::Df, 0x0c00_0000, 7), 0);
        assert_eq!(queued_transport_mode(DumpDecoder::Hm, 0x0600_0000, 3), 5);
        assert_eq!(queued_transport_mode(DumpDecoder::Hm, 0x0000_0003, 0), 0);
    }

    #[test]
    fn the_single_bit_send_suppression_renumbering_and_ep0_form() {
        // Indexes at or above 0x80 suppress only on the Df-set
        // products and on 0x29; product 0x22 suppresses above
        // 0x18 and 0x23 above 0x28.
        assert!(queued_pan_suppressed(0x1e, 0x80));
        assert!(queued_pan_suppressed(0x21, 0xff));
        assert!(queued_pan_suppressed(0x27, 0x80));
        assert!(queued_pan_suppressed(0x29, 0x80));
        assert!(!queued_pan_suppressed(0x20, 0x80));
        assert!(!queued_pan_suppressed(0x1e, 0x7f));
        assert!(queued_pan_suppressed(0x22, 0x19));
        assert!(!queued_pan_suppressed(0x22, 0x18));
        assert!(queued_pan_suppressed(0x23, 0x29));
        assert!(!queued_pan_suppressed(0x23, 0x28));
        // Renumbering loses 0x20 above mode 2 and a further
        // 0x10 above mode 5, only inside 0x40..0x80.
        assert_eq!(queued_pan_index(0x50, 3, true), 0x30);
        assert_eq!(queued_pan_index(0x50, 6, true), 0x20);
        assert_eq!(queued_pan_index(0x50, 6, false), 0x50);
        assert_eq!(queued_pan_index(0x50, 2, true), 0x50);
        assert_eq!(queued_pan_index(0x3f, 6, true), 0x3f);
        assert_eq!(queued_pan_index(0x80, 6, true), 0x80);
        // EP0 form: wValue the boolean, wIndex 0x100 plus the
        // low byte of the index; register 0x16.
        assert_eq!(queued_pan_ep0(7, true), (1, 0x107));
        assert_eq!(queued_pan_ep0(7, false), (0, 0x107));
        assert_eq!(queued_pan_ep0(0x1ff, true), (1, 0x1ff));
        assert_eq!(PAN_BOOL_REQUEST, 0x16);
    }

    #[test]
    fn the_df_one_shot_states_products_and_ep0_form() {
        assert!(df_one_shot_present(0x21));
        assert!(df_one_shot_present(0x27));
        assert!(!df_one_shot_present(0x1e));
        assert!(!df_one_shot_present(0x29));
        assert_eq!(df_one_shot_ep0(), (0x400, 0x400));
        assert_eq!(DF_ONE_SHOT_REQUEST, 0x10);
    }

    #[test]
    fn the_packed_clock_law_states_each_product_field() {
        // UFX / Fireface 802: Internal is field value 1.
        assert_eq!(packed_clock_ep0(0x04, "Internal"), Some((1, 0x000f)));
        assert_eq!(packed_clock_ep0(0x04, "Word Clock"), Some((2, 0x000f)));
        assert_eq!(packed_clock_ep0(0x0a, "AES"), Some((4, 0x000f)));
        assert_eq!(packed_clock_ep0(0x04, "ADAT 1"), Some((6, 0x000f)));
        assert_eq!(packed_clock_ep0(0x0a, "ADAT 2"), Some((8, 0x000f)));
        // UCX II / UC II / Babyface Pro FX: Internal is field value 0.
        assert_eq!(packed_clock_ep0(0x25, "Internal"), Some((0, 0x000f)));
        assert_eq!(packed_clock_ep0(0x25, "Optical In"), Some((8, 0x000f)));
        assert_eq!(packed_clock_ep0(0x24, "Optical In"), Some((6, 0x000f)));
        assert_eq!(packed_clock_ep0(0x2b, "Optical In"), Some((8, 0x000f)));
        assert_eq!(packed_clock_ep0(0x2b, "Internal"), Some((0, 0x000f)));
        // MADIface-driver products: SyncRef identity, mask 0x0007.
        assert_eq!(packed_clock_ep0(0x08, "Internal"), Some((0, 0x0007)));
        assert_eq!(packed_clock_ep0(0x08, "Word"), Some((1, 0x0007)));
        assert_eq!(packed_clock_ep0(0x08, "AES"), Some((2, 0x0007)));
        assert_eq!(packed_clock_ep0(0x08, "MADI 1"), Some((3, 0x0007)));
        assert_eq!(packed_clock_ep0(0x08, "MADI 3"), Some((5, 0x0007)));
        assert_eq!(packed_clock_ep0(0x09, "Optical"), Some((3, 0x0007)));
        assert_eq!(packed_clock_ep0(0x09, "BNC In"), Some((4, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1d, "Internal"), Some((0, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1d, "Optical"), Some((3, 0x0007)));
        assert_eq!(packed_clock_ep0(0x20, "Input 4"), Some((4, 0x0007)));
        assert_eq!(packed_clock_ep0(0x26, "AES In"), Some((1, 0x0007)));
        assert_eq!(packed_clock_ep0(0x26, "Internal"), Some((4, 0x0007)));
        assert_eq!(packed_clock_ep0(0x22, "Optical 2"), Some((3, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1f, "Internal"), Some((0, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1f, "Word Clock"), Some((1, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1f, "ADAT 2"), Some((4, 0x0007)));
        assert_eq!(packed_clock_ep0(0x1c, "Word Clock"), Some((1, 0x0007)));
        assert_eq!(packed_clock_ep0(0x28, "MADI Optical"), Some((5, 0x0007)));
        assert_eq!(packed_clock_ep0(0x28, "MADI Coaxial"), Some((6, 0x0007)));
        assert_eq!(packed_clock_ep0(0x2c, "USB Interface"), Some((0, 0x0007)));
        assert_eq!(packed_clock_ep0(0x2c, "Device"), Some((3, 0x0007)));
        assert_eq!(packed_clock_ep0(0x29, "USB Interface"), Some((0, 0x0007)));
        assert_eq!(packed_clock_ep0(0x29, "Device"), Some((1, 0x0007)));
        // Digiface AVB: modes 0..15 map to arguments 0x11, 0x10,
        // 0..13; wValue is eight times the argument, mask 0x00f8.
        assert_eq!(packed_clock_ep0(0x1e, "Internal Clock"), Some((0x88, 0x00f8)));
        assert_eq!(packed_clock_ep0(0x1e, "Word Clock"), Some((0x80, 0x00f8)));
        assert_eq!(packed_clock_ep0(0x1e, "Input Stream 1"), Some((0, 0x00f8)));
        assert_eq!(packed_clock_ep0(0x1e, "Input Stream 14"), Some((13 * 8, 0x00f8)));
        assert!(packed_clock_ep0(0x1e, "Input Stream 15").is_none());
        assert!(packed_clock_ep0(0x1e, "Internal").is_none());
        // No law outside the decoded products or their name lists.
        assert!(packed_clock_ep0(0x21, "Internal").is_none());
        assert!(packed_clock_ep0(0x27, "Internal").is_none());
        assert!(packed_clock_ep0(0x23, "Internal").is_none());
        assert!(packed_clock_ep0(0x1e, "Internal").is_none());
        assert!(packed_clock_ep0(0x25, "ADAT 1").is_none());
        assert!(packed_clock_ep0(0x24, "AES In").is_none());
        assert!(packed_clock_ep0(0x1c, "ADAT 1 In").is_none());
        assert_eq!(PACKED_CLOCK_REQUEST, 0x10);
        assert_eq!(PACKED_CLOCK_MASK, 0x000f);
        assert_eq!(PACKED_CLOCK_MASK_MADI, 0x0007);
    }

    #[test]
    fn the_packed_settings_bit_laws_state_fields_and_products() {
        for product in [0x04, 0x0a, 0x24, 0x25, 0x2b] {
            assert_eq!(packed_optical_out_ep0(product, true), Some((0x0400, 0x0400)));
            assert_eq!(packed_optical_out_ep0(product, false), Some((0, 0x0400)));
            assert_eq!(packed_spdif_professional_ep0(product, true), Some((0x0080, 0x0080)));
            assert_eq!(packed_spdif_professional_ep0(product, false), Some((0, 0x0080)));
        }
        for product in [0x04, 0x0a, 0x24, 0x25] {
            assert_eq!(packed_word_clock_single_speed_ep0(product, true), Some((0x0040, 0x0040)));
            assert_eq!(packed_word_clock_single_speed_ep0(product, false), Some((0, 0x0040)));
        }
        // Babyface Pro FX: bit 6 carries EQ for Record inverted and
        // no single-speed law.
        assert!(packed_word_clock_single_speed_ep0(0x2b, true).is_none());
        assert_eq!(packed_eq_for_record_ep0(0x2b, true), Some((0, 0x0040)));
        assert_eq!(packed_eq_for_record_ep0(0x2b, false), Some((0x0040, 0x0040)));
        // UFX, Fireface 802, UC II and UCX II: EQ for Record rides
        // bit 8 inverted (the dialog EQ+D checkbox field).
        for product in [0x04, 0x0a, 0x24, 0x25] {
            assert_eq!(packed_eq_for_record_ep0(product, true), Some((0, 0x0100)));
            assert_eq!(packed_eq_for_record_ep0(product, false), Some((0x0100, 0x0100)));
        }
        // The MADIface-driver UFX products carry SPDIF professional
        // on bit 8: no EQ-for-Record position stands there.
        assert!(packed_eq_for_record_ep0(0x1c, true).is_none());
        // MADIface-driver UFX products: SPDIF professional is bit 8,
        // single-speed is bit 7, and no optical-out position exists.
        for product in [0x1c, 0x1f, 0x28] {
            assert_eq!(packed_spdif_professional_ep0(product, true), Some((0x0100, 0x0100)));
            assert_eq!(packed_spdif_professional_ep0(product, false), Some((0, 0x0100)));
            assert_eq!(packed_word_clock_single_speed_ep0(product, true), Some((0x0080, 0x0080)));
            assert_eq!(packed_word_clock_single_speed_ep0(product, false), Some((0, 0x0080)));
            assert!(packed_optical_out_ep0(product, true).is_none());
        }
        assert!(packed_word_clock_single_speed_ep0(0x06, true).is_none());
    }

    #[test]
    fn the_packed_input_source_and_word_clock_output_laws_gate_by_product() {
        // Input source: register 0x10 bit 9, UFX (0x04) and
        // Fireface 802 (0x0a) only.
        assert_eq!(packed_input_source_ep0(0x04, true), Some((0x0200, 0x0200)));
        assert_eq!(packed_input_source_ep0(0x0a, false), Some((0, 0x0200)));
        assert!(packed_input_source_ep0(0x25, true).is_none());
        assert!(packed_input_source_ep0(0x2b, true).is_none());
        // Word-clock output: register 0x17 bit 1, UCX II (0x25)
        // and UC II (0x24) only.
        assert_eq!(
            packed_word_clock_output_ep0(0x25, true),
            Some((0x17, 0x0002, 0x0002))
        );
        assert_eq!(packed_word_clock_output_ep0(0x24, false), Some((0x17, 0, 0x0002)));
        assert!(packed_word_clock_output_ep0(0x04, true).is_none());
        assert!(packed_word_clock_output_ep0(0x0a, true).is_none());
    }

    #[test]
    fn the_packed_reference_laws_map_gui_codes_to_driver_bits() {
        // Line In: Lo Gain 0, +4 dBu 1 -> 3, -10 dBV 3 -> 1.
        assert_eq!(packed_line_in_ref_ep0(0x25, 0), Some((0, 0x0300)));
        assert_eq!(packed_line_in_ref_ep0(0x25, 1), Some((3 << 8, 0x0300)));
        assert_eq!(packed_line_in_ref_ep0(0x25, 3), Some((1 << 8, 0x0300)));
        assert!(packed_line_in_ref_ep0(0x25, 2).is_none());
        // Line Out: Hi Gain 2 -> 2, +4 dBu 3 -> 3, -10 dBV 1 -> 1.
        assert_eq!(packed_line_out_ref_ep0(0x04, 2), Some((2 << 6, 0x00c0)));
        assert_eq!(packed_line_out_ref_ep0(0x04, 3), Some((3 << 6, 0x00c0)));
        assert_eq!(packed_line_out_ref_ep0(0x04, 1), Some((1 << 6, 0x00c0)));
        assert!(packed_line_out_ref_ep0(0x04, 0).is_none());
        // Phones: Hi Gain 1 -> 2, +4 dBu 3 -> 3, -10 dBV 2 -> 1.
        assert_eq!(packed_phones_ref_ep0(0x2b, 1), Some((2 << 10, 0x0c00)));
        assert_eq!(packed_phones_ref_ep0(0x2b, 3), Some((3 << 10, 0x0c00)));
        assert_eq!(packed_phones_ref_ep0(0x2b, 2), Some((1 << 10, 0x0c00)));
        assert!(packed_phones_ref_ep0(0x2b, 0).is_none());
        assert!(packed_line_in_ref_ep0(0x1f, 0).is_none());
        assert_eq!(PACKED_REF_REQUEST, 0x17);
    }

    #[test]
    fn the_packed_input_level_range_law_states_each_product_list() {
        // UC II / UCX II: +13/+19 dBu on inputs 2-7 only.
        for product in [0x24, 0x25] {
            for ch in 2..8 {
                assert_eq!(packed_input_level_range(product, ch), &INPUT_LEVEL_PLUS13);
            }
            assert_eq!(packed_input_level_range(product, 0), &INPUT_LEVEL_TEMPLATE);
            assert_eq!(packed_input_level_range(product, 8), &INPUT_LEVEL_TEMPLATE);
        }
        // Multiface III / Dante and UFX III: +13/+19 dBu on inputs 0-7.
        for product in [0x22, 0x23, 0x28] {
            assert_eq!(packed_input_level_range(product, 0), &INPUT_LEVEL_PLUS13);
            assert_eq!(packed_input_level_range(product, 7), &INPUT_LEVEL_PLUS13);
            assert_eq!(packed_input_level_range(product, 8), &INPUT_LEVEL_TEMPLATE);
        }
        // Babyface Pro FX: +4/+13 dBu on inputs 2-3.
        assert_eq!(packed_input_level_range(0x2b, 2), &INPUT_LEVEL_BFPROFX);
        assert_eq!(packed_input_level_range(0x2b, 3), &INPUT_LEVEL_BFPROFX);
        assert_eq!(packed_input_level_range(0x2b, 0), &INPUT_LEVEL_TEMPLATE);
        // Fireface 802, UFX II, UFX+: pair-control lists on inputs 0-7.
        for product in [0x0a, 0x1c, 0x1f] {
            assert_eq!(packed_input_level_range(product, 0), &INPUT_LEVEL_PAIR_FIRST);
            assert_eq!(packed_input_level_range(product, 1), &INPUT_LEVEL_PAIR_SECOND);
            assert_eq!(packed_input_level_range(product, 8), &INPUT_LEVEL_TEMPLATE);
        }
        // Template everywhere else.
        for product in [0x04, 0x08, 0x26] {
            assert_eq!(packed_input_level_range(product, 0), &INPUT_LEVEL_TEMPLATE);
            assert_eq!(packed_input_level_range(product, 3), &INPUT_LEVEL_TEMPLATE);
        }
    }

    #[test]
    fn the_packed_termination_law_states_register_and_product() {
        // UCX II / UC II: register 0x17 bit 0.
        assert_eq!(packed_word_clock_termination_ep0(0x25, true), Some((0x17, 1, 0x0001)));
        assert_eq!(packed_word_clock_termination_ep0(0x24, false), Some((0x17, 0, 0x0001)));
        // MADIface-driver UFX products: register 0x10 bit 9.
        for product in [0x1c, 0x1f, 0x28] {
            assert_eq!(
                packed_word_clock_termination_ep0(product, true),
                Some((0x10, 0x0200, 0x0200))
            );
            assert_eq!(
                packed_word_clock_termination_ep0(product, false),
                Some((0x10, 0, 0x0200))
            );
        }
        for product in [0x04, 0x0a, 0x2b, 0x08, 0x06] {
            assert!(packed_word_clock_termination_ep0(product, true).is_none());
        }
    }

    #[test]
    fn the_802_fs_law_states_register_bits_and_gate() {
        // Optical 1: register 0x17 bit 0, FS units only.
        assert_eq!(packed_optical1_ep0(0x0a, true, true), Some((0x17, 1, 0x0001)));
        assert_eq!(packed_optical1_ep0(0x0a, true, false), Some((0x17, 0, 0x0001)));
        assert!(packed_optical1_ep0(0x0a, false, true).is_none());
        assert!(packed_optical1_ep0(0x04, true, true).is_none());
        // Optical 2: register 0x17 bit 1 for AES/SPDIF, register
        // 0x10 bit 10 for AES only.
        assert_eq!(
            packed_optical2_ep0(0x0a, true, 1),
            Some([(0x17, 0x0002, 0x0002), (0x10, 0x0400, 0x0400)])
        );
        assert_eq!(
            packed_optical2_ep0(0x0a, true, 2),
            Some([(0x17, 0x0002, 0x0002), (0x10, 0, 0x0400)])
        );
        assert_eq!(
            packed_optical2_ep0(0x0a, true, 0),
            Some([(0x17, 0, 0x0002), (0x10, 0, 0x0400)])
        );
        assert!(packed_optical2_ep0(0x0a, false, 1).is_none());
        assert!(packed_optical2_ep0(0x0a, true, 3).is_none());
        // Termination: register 0x17 bit 2, FS units only.
        assert_eq!(
            packed_fs_word_clock_termination_ep0(0x0a, true, true),
            Some((0x17, 0x0004, 0x0004))
        );
        assert_eq!(
            packed_fs_word_clock_termination_ep0(0x0a, true, false),
            Some((0x17, 0, 0x0004))
        );
        assert!(packed_fs_word_clock_termination_ep0(0x0a, false, true).is_none());
    }

    #[test]
    fn a_playback_submit_word_packs_setter_scale_and_transport_value() {
        assert_eq!(playback_submit_params(DumpDecoder::UsbH19, 0x25), Some((1, [0x1e, 0x1f])));
        assert_eq!(playback_submit_params(DumpDecoder::UsbH19, 0x2b), Some((1, [0x1e, 0x1f])));
        assert!(playback_submit_params(DumpDecoder::UsbH19, 0x24).is_none());
        assert!(playback_submit_params(DumpDecoder::UfxP, 0x1f).is_none());
        // Source 2, plane 1, destination 0x1e: address
        // ((1 + 60) * 0x20 + 2) | 0x4000 = 0x47a2. Value 0.5:
        // scaled8 = 131072, argument 16384, outside the
        // 15-bit range, so it shifts by 3 with bit 15 set.
        assert_eq!(
            playback_submit_word(2, 1, 0x1e, 0.5),
            Some((0x47a2 << 16) | 0x8000 | 2048)
        );
        // Destination 0x1f sits 0x40 above 0x1e.
        assert_eq!(
            playback_submit_word(2, 1, 0x1f, 0.5).map(|word| word >> 16),
            Some(0x47e2)
        );
        // A small value keeps its 15 bits: 0.25 scales to
        // argument 8192.
        assert_eq!(playback_submit_word(0, 1, 0x1e, 0.25), Some((0x47a0 << 16) | 8192));
        // A negative value truncates toward zero on the
        // divide by 8: -0.25 scales to argument -8192.
        assert_eq!(
            playback_submit_word(0, 1, 0x1e, -0.25),
            Some((0x47a0 << 16) | ((-8192i32 as u32) & 0x7fff))
        );
        // Plane 2 sends no word; an over-range value zeroes.
        assert!(playback_submit_word(0, 2, 0x1e, 0.5).is_none());
        assert_eq!(playback_submit_word(0, 1, 0x1e, 100.0), Some(0x47a0 << 16));
    }

    #[test]
    fn hm_fx_dest_bases_and_output_linear_follow_the_law() {
        assert_eq!(hm_fx_dest_bases(7), (0xc4, 0xc2));
        assert_eq!(hm_fx_dest_bases(8), (0xc6, 0xc4));
        assert_eq!(hm_fx_dest_bases(0x20), (0xc6, 0xc4));
        assert_eq!(output_fx_linear(6.0), 2.0);
        assert_eq!(output_fx_linear(-65.0), 0.0);
        assert!((output_fx_linear(0.0) - 1.0).abs() < 1e-6);
        // No 1.0 cap on the output arm.
        assert!(output_fx_linear(3.0) > 1.0);
    }

    #[test]
    fn queued_bindings_cover_the_fx_destinations() {
        assert!(
            HmCellQueue::slot_index(true, 3, 0xc7) < QueuedSlotBindings::ADDRESS_SLOTS
        );
        let mut bindings = QueuedSlotBindings::new(4);
        assert_eq!(
            bindings.bind(HmCellQueue::slot_index(false, 0, 0xc6)),
            Some((0, true))
        );
    }

    #[test]
    fn playback_pan_values_follow_the_host_pan_law() {
        // Mono: both values are the gain times 0.71.
        let values = playback_pan_values(-6.0, false, false, false, false, false);
        let gain = 10f32.powf(-0.3);
        assert!((values[0] - gain * 0.71).abs() < 1e-6);
        assert_eq!(values[0], values[1]);
        // Mute zeroes the gain; phase invert negates it.
        assert_eq!(playback_pan_values(0.0, true, false, false, false, false), [0.0, 0.0]);
        let values = playback_pan_values(0.0, false, true, false, false, false);
        assert!((values[0] + 0.71).abs() < 1e-6);
        // Stereo without the right flag: gain on its own side.
        assert_eq!(playback_pan_values(0.0, false, false, true, false, false), [1.0, 0.0]);
        assert_eq!(playback_pan_values(0.0, false, false, true, false, true), [0.0, 1.0]);
        // Stereo with the M/S flag: halves, second negated
        // on odd strips.
        assert_eq!(playback_pan_values(0.0, false, false, true, true, false), [0.5, 0.5]);
        assert_eq!(playback_pan_values(0.0, false, false, true, true, true), [0.5, -0.5]);
        // Volume at or above 6 dB clamps the gain to 1.0.
        assert_eq!(playback_pan_values(6.0, false, false, true, false, false), [1.0, 0.0]);
    }

    #[test]
    fn the_selector_sends_main_b_only_behind_its_gate() {
        assert_eq!(selector_sent(2.0, 3.0, 1.0), 3.0);
        assert_eq!(selector_sent(2.0, 3.0, 0.0), 2.0);
        assert_eq!(selector_sent(2.0, -1.0, 1.0), 2.0);
        assert_eq!(selector_word(0x3050_0000, 2.0, 3.0, 1.0), 0x3050_0000 | 2);
        assert_eq!(selector_base(DumpDecoder::UsbH19, 0x25, 0), Some(0x3050_0000));
        assert_eq!(selector_base(DumpDecoder::UsbH19, 0x22, 0), Some(0x3000_0000));
        assert_eq!(selector_base(DumpDecoder::UfxP, 0x1f, 0), Some(0x3050_0000));
        assert_eq!(selector_base(DumpDecoder::Hm, 8, 0x35), Some(0x3bf8_0000));
        // Hm sends the selector word only above firmware 0x34.
        assert_eq!(selector_base(DumpDecoder::Hm, 8, 0x34), None);
        assert_eq!(field18_word(7, 2), 0x3e00_0000 | (7 << 8) | 2);
    }

    #[test]
    fn name_words_pack_two_characters_per_word() {
        let words = name_tail_words(0x2800_0000, "AB");
        assert_eq!(words[0], 0x2800_0000 | u32::from(b'A') | (u32::from(b'B') << 8));
        assert_eq!(words[1], 0x2801_0000);
        let words = name_tail_words(0, "A\u{1}B");
        assert_eq!(words[0] & 0xff, u32::from(b'A'));
        assert_eq!((words[0] >> 8) & 0xff, u32::from(b'.'));
        assert_eq!((words[0] >> 16) & 0xffff, 0);
        // Bytes at or above 0x80 are below 0x20 as signed bytes.
        let words = name_tail_words(0, "A\u{80}B");
        assert_eq!(words[0] & 0xff, u32::from(b'A'));
        assert_eq!((words[0] >> 8) & 0xff, u32::from(b'.'));
        assert_eq!(words[1] & 0xff, u32::from(b'.'));
        assert_eq!((words[1] >> 8) & 0xff, u32::from(b'B'));
        // Packing stops at the first zero byte.
        let words = name_tail_words(0, "A\0B");
        assert_eq!(words[0], u32::from(b'A'));
        assert_eq!(words[1] & 0xffff, 0);
    }

    #[test]
    fn the_name_tail_is_gated_per_class_and_product() {
        let words = name_tail_words_for(DumpDecoder::UfxP, 0x28, false, 1, 8, false, "IN")
            .expect("words");
        assert_eq!(words[0] >> 16, 0x2808);
        let words = name_tail_words_for(DumpDecoder::UfxP, 0x1f, true, 1, 8, true, "IN")
            .expect("words");
        assert_eq!(words[0] >> 16, 0x2848);
        assert!(name_tail_words_for(DumpDecoder::UfxP, 0x1f, false, 0, 8, false, "IN").is_none());
        let words = name_tail_words_for(DumpDecoder::UsbH19, 0x25, false, 0, 8, true, "IN")
            .expect("words");
        assert_eq!(words[0] >> 16, 0x32a0);
        assert!(name_tail_words_for(DumpDecoder::UsbH19, 0x22, false, 0, 8, false, "IN").is_none());
        assert!(name_tail_words_for(DumpDecoder::Hm, 0x08, true, 0, 8, false, "IN").is_none());
    }

    #[test]
    fn the_countdown_gate_allows_writes_only_at_zero() {
        let mut gate = CountdownGate::new(3);
        assert!(!gate.writes_allowed());
        gate.set(0);
        assert!(gate.writes_allowed());
        assert!(CountdownGate::default().writes_allowed());
        // One tick per poll dispatch, saturating at zero.
        let mut gate = CountdownGate::new(2);
        gate.tick();
        assert!(!gate.writes_allowed());
        gate.tick();
        assert!(gate.writes_allowed());
        gate.tick();
        assert!(gate.writes_allowed());
    }

    #[test]
    fn the_heartbeat_word_sends_once_below_counter_six() {
        let mut tail = PackedFlushTail::new(3);
        assert_eq!(tail.take_heartbeat_word(), Some(0x3e06_0913));
        assert_eq!(tail.take_heartbeat_word(), None);
        let mut tail = PackedFlushTail::new(6);
        assert_eq!(tail.take_heartbeat_word(), None);
    }

    #[test]
    fn the_watchdog_forces_a_clock_resend_every_fiftieth_flush() {
        let mut tail = PackedFlushTail::new(0xffff_ffff - 1);
        for _ in 0..50 {
            assert!(!tail.tick_watchdog());
        }
        assert!(tail.tick_watchdog());
        assert!(!tail.tick_watchdog());
    }

    #[test]
    fn clock_words_send_once_at_second_zero_after_the_watchdog() {
        assert_eq!(
            clock_words(2026, 12, 31, 23, 59),
            [0x3e08_0000 | (23 << 8) | 59, 0x3e09_0000 | (26 << 9) | (12 << 5) | 31]
        );
        let mut tail = PackedFlushTail::new(0xffff_ffff);
        // Nothing pending before the watchdog fires.
        assert_eq!(tail.take_clock_words(2026, 12, 31, 23, 59, 0), None);
        for _ in 0..0x32 {
            assert!(!tail.tick_watchdog());
        }
        assert!(tail.tick_watchdog());
        // A nonzero second keeps the pending clock.
        assert_eq!(tail.take_clock_words(2026, 12, 31, 23, 59, 30), None);
        assert_eq!(
            tail.take_clock_words(2026, 12, 31, 23, 59, 0),
            Some(clock_words(2026, 12, 31, 23, 59))
        );
        // Emission clears the pending clock.
        assert_eq!(tail.take_clock_words(2027, 1, 1, 0, 0, 0), None);
    }

    #[test]
    fn hm_queue_params_follow_rate_band_and_halved_products() {
        assert_eq!(hm_queue_params(8, 0).capacity, 4096);
        assert_eq!(hm_queue_params(8, 3).capacity, 2048);
        assert_eq!(hm_queue_params(8, 8).capacity, 1024);
        assert_eq!(hm_queue_params(8, 99).capacity, 1024);
        assert_eq!(hm_queue_params(0x20, 0).capacity, 2048);
        assert_eq!(hm_queue_params(0x09, 3).capacity, 1024);
        assert_eq!(hm_queue_params(0x2c, 8).capacity, 512);
        assert_eq!(hm_queue_params(0x1d, 0).capacity, 2048);
        assert_eq!(hm_queue_params(0x1d, 3).capacity, 1024);
        assert_eq!(hm_queue_params(0x1d, 8).capacity, 512);
        assert_eq!(hm_queue_params(0x1d, 99).capacity, 512);
        let params = hm_queue_params(8, 0);
        assert_eq!((params.first_delay_ms, params.period_ms, params.skip_elapsed_ms), (30, 20, 10));
    }

    #[test]
    fn packed_flush_tail_program_keys_word_follows_the_shadow() {
        let mut tail = PackedFlushTail::new(0xffff_ffff);
        // The zero shadow sends nothing while the packed word is zero.
        assert_eq!(tail.program_keys_word(0), None);
        assert_eq!(tail.program_keys_word(0x155), Some(0x3e02_0155));
        // Without a store the same word is offered again (a failed
        // flush resends on the next flush).
        assert_eq!(tail.program_keys_word(0x155), Some(0x3e02_0155));
        tail.store_program_keys_shadow(0x155);
        assert_eq!(tail.program_keys_word(0x155), None);
        // Only the low 16 bits carry.
        assert_eq!(tail.program_keys_word(0x1_0155), None);
        // The watchdog invalidation forces a resend.
        tail.invalidate_program_keys_shadow();
        assert_eq!(tail.program_keys_word(0x155), Some(0x3e02_0155));
    }

    #[test]
    fn hm_queue_slots_follow_the_stated_index_law() {
        assert_eq!(HmCellQueue::slot_index(false, 2, 3), 3 * 0x200 + 2);
        assert_eq!(HmCellQueue::slot_index(true, 2, 3), 3 * 0x200 + 0x100 + 2);
    }

    #[test]
    fn hm_queue_submits_new_entries_and_rolls_back_on_failure() {
        let mut queue = HmCellQueue::new();
        let mut seen: Vec<(usize, i32, bool)> = Vec::new();
        let ok = queue.enqueue(false, 2, 3, 0.5, &mut |slot, value, is_new| {
            seen.push((slot, value, is_new));
            true
        });
        assert!(ok);
        assert_eq!(queue.queued(), 1);
        assert_eq!(seen, vec![(3 * 0x200 + 2, 16384, true)]);
        let ok = queue.enqueue(false, 2, 3, 0.25, &mut |slot, value, is_new| {
            seen.push((slot, value, is_new));
            true
        });
        assert!(ok);
        assert_eq!(queue.queued(), 1);
        assert_eq!(seen[1].2, false);
        let ok = queue.enqueue(false, 5, 3, 0.5, &mut |_, _, _| false);
        assert!(!ok);
        assert_eq!(queue.queued(), 1);
        assert!(queue.queued_value(HmCellQueue::slot_index(false, 5, 3)).is_none());
        let ok = queue.enqueue(false, 2, 3, 0.75, &mut |_, _, _| false);
        assert!(!ok);
        assert_eq!(queue.queued_value(HmCellQueue::slot_index(false, 2, 3)), Some(8192));
    }

    #[test]
    fn hm_queue_at_capacity_rejects_a_new_entry() {
        let mut queue = HmCellQueue::with_capacity(1);
        assert_eq!(queue.capacity(), 1);
        assert!(queue.enqueue(false, 1, 0, 0.5, &mut |_, _, _| true));
        assert!(!queue.enqueue(false, 2, 0, 0.5, &mut |_, _, _| {
            panic!("at capacity submits nothing")
        }));
        // An existing slot still updates at capacity.
        assert!(queue.enqueue(false, 1, 0, 0.25, &mut |_, _, _| true));
    }

    #[test]
    fn hm_queue_level_zero_removes_the_entry() {
        let mut queue = HmCellQueue::new();
        assert!(queue.enqueue(true, 1, 0, 0.5, &mut |_, _, _| true));
        assert_eq!(queue.queued(), 1);
        assert!(queue.enqueue(true, 1, 0, 0.0, &mut |_, _, _| {
            panic!("a level-0 removal submits nothing")
        }));
        assert_eq!(queue.queued(), 0);
    }

    #[test]
    fn hm_queue_drains_in_slot_order_and_stops_on_failure() {
        let mut queue = HmCellQueue::new();
        for source in [4usize, 1, 9] {
            assert!(queue.enqueue(false, source, 0, 0.5, &mut |_, _, _| true));
        }
        let mut order = Vec::new();
        let drained = queue.drain(&mut |slot| {
            order.push(slot);
            slot != 4
        });
        assert_eq!(order, vec![1, 4]);
        assert_eq!(drained, 1);
        assert_eq!(queue.queued(), 2);
        let drained = queue.drain(&mut |_| true);
        assert_eq!(drained, 2);
        assert_eq!(queue.queued(), 0);
    }
}
