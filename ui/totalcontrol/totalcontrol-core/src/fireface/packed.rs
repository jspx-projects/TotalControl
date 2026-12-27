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
/// `0x30`, Hm `0x26`. `None` for the word-pair class, which has no
/// packed word law.
pub fn element_stride(decoder: DumpDecoder) -> Option<u32> {
    match decoder {
        DumpDecoder::UsbH19 => Some(0x40),
        DumpDecoder::UfxP => Some(0x30),
        DumpDecoder::Hm => Some(0x26),
        DumpDecoder::UcxUfx => None,
    }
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
    element_stride(decoder)?;
    Some(PackedStripParams {
        form: word_form(decoder, product, firmware),
        flag_bit0_threshold: flag_bit0_threshold(decoder, product),
        field_bound,
        channel_limited,
        skip_fields,
    })
}

/// The input strip parameters of one packed class, product and
/// firmware value. The field bound is `0x33` on every class.
/// UsbH19 products `0x24` and `0x25` limit fields `0x06` and
/// `0x0e` to channels below 4. UfxP limits fields `0x06`, `0x0d`
/// and `0x0e` to channels below 8.
pub fn input_strip_params(
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
) -> Option<PackedStripParams> {
    let channel_limited: &'static [(u16, usize)] = match decoder {
        DumpDecoder::UsbH19 if product == 0x24 || product == 0x25 => &[(0x06, 4), (0x0e, 4)],
        DumpDecoder::UfxP => &[(0x06, 8), (0x0d, 8), (0x0e, 8)],
        _ => &[],
    };
    base_strip_params(decoder, product, firmware, 0x33, channel_limited, &[])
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
    let field_bound = if capability_0x1000 { 0x35 } else { 0x33 };
    let skip_fields: &'static [u16] = match decoder {
        DumpDecoder::UsbH19 | DumpDecoder::UfxP => &[0x0c],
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
        DumpDecoder::Hm | DumpDecoder::UcxUfx => false,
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
        DumpDecoder::UcxUfx => false,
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
            let payload = scaled_payload(cell, descriptor.factor);
            words.push(strip_word(layout, params.form, channel, descriptor.register, payload));
            if descriptor.field == 0x00 && channel % 2 == 0 {
                words.push(strip_word(
                    layout,
                    params.form,
                    channel + 1,
                    descriptor.register,
                    payload,
                ));
            }
        }
    }
    words
}

/// The output-DSP layout of one packed class: UsbH19 base element
/// `0x3400`, UfxP base element `0x34a0`, Hm base element `0x4000`,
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
            base_element: 0x34a0,
            channel_stride: 0x20,
        },
        DumpDecoder::Hm => StripLayout {
            base_element: 0x4000,
            channel_stride: 0x24,
        },
        DumpDecoder::UcxUfx => return None,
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

/// The settings bank parameters of one packed class: the word
/// base and the fields that send at a special base instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsParams {
    pub base: u32,
    /// `(field, base)` pairs overriding `base` for that field.
    pub special_fields: &'static [(u16, u32)],
}

/// The settings parameters of one packed class and product.
/// UsbH19 sends at base `0x30000000`, UfxP at `0x30000000`, Hm at
/// `0x3b600000`. Fields `0x11`, `0x12` and `0x17` send at special
/// base `0x30500000`: on UfxP always, on UsbH19 on products `0x25`
/// and `0x2b`.
pub fn settings_params(decoder: DumpDecoder, product: u32) -> Option<SettingsParams> {
    const SELECTOR_FIELDS: &[(u16, u32)] = &[(0x11, 0x3050_0000), (0x12, 0x3050_0000), (0x17, 0x3050_0000)];
    match decoder {
        DumpDecoder::UsbH19 => Some(SettingsParams {
            base: 0x3000_0000,
            special_fields: if product == 0x25 || product == 0x2b {
                SELECTOR_FIELDS
            } else {
                &[]
            },
        }),
        DumpDecoder::UfxP => Some(SettingsParams {
            base: 0x3000_0000,
            special_fields: SELECTOR_FIELDS,
        }),
        DumpDecoder::Hm => Some(SettingsParams {
            base: 0x3b60_0000,
            special_fields: &[],
        }),
        DumpDecoder::UcxUfx => None,
    }
}

/// The words of the settings bank. `values` aligns with
/// `descriptors`; `None` is a clean cell. Field `0x2d` carries
/// the clock-source remap: values 4..6 gain 8, values 7 and
/// above lose 3.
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
        if descriptor.field == 0x2d {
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
        DumpDecoder::UcxUfx => None,
    }
}

/// The six channel-name words of one channel: two name
/// characters per word, the first character in the low byte, at
/// successive `0x10000` address steps. A nonzero character below
/// `0x20` sends as `.`; the name pads with zero bytes.
pub fn name_tail_words(base: u32, name: &str) -> [u32; 6] {
    let mut chars = [0u8; 12];
    for (slot, byte) in chars.iter_mut().zip(name.bytes()) {
        *slot = if byte != 0 && byte < 0x20 { b'.' } else { byte };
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
        DumpDecoder::Hm | DumpDecoder::UcxUfx => return None,
    };
    Some(name_tail_words(base, name))
}

/// The once-per-session state of the flush tail: the heartbeat
/// word, sent once while its counter is below 6, and the
/// fifty-flush watchdog that forces the clock word to resend.
#[derive(Clone, Copy, Debug)]
pub struct PackedFlushTail {
    heartbeat_counter: u32,
    watchdog: u32,
}

impl PackedFlushTail {
    /// A fresh tail state with the given heartbeat counter
    /// value. A counter at or above 6 sends no heartbeat word.
    pub fn new(heartbeat_counter: u32) -> Self {
        Self {
            heartbeat_counter,
            watchdog: 0,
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

    /// Advance the fifty-flush watchdog by one flush. Returns
    /// true on the flush that forces the clock word to resend on
    /// the next flush, and restarts the count.
    pub fn tick_watchdog(&mut self) -> bool {
        if self.watchdog < 0x32 {
            self.watchdog += 1;
            false
        } else {
            self.watchdog = 0;
            true
        }
    }
}

/// The Hm queue parameters of one product and rate code: the
/// entry capacity and the drain timer constants. The rate band
/// is `min(rate_code / 3, 2)` with capacities 4096, 2048 and
/// 1024; products `0x09`, `0x20` and `0x2c` halve the capacity.
/// The first drain delay is 30 ms, the period 20 ms, and a run
/// skips when at most 10 ms elapsed since the previous run.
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
    if matches!(product, 0x09 | 0x20 | 0x2c) {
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
        assert!(input_layout(DumpDecoder::UcxUfx).is_none());
        assert!(input_strip_params(DumpDecoder::UcxUfx, 0x06, 0).is_none());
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
        // UfxP limits fields 0x0d/0x0e/0x06 to channels below 8.
        let params = input_strip_params(DumpDecoder::UfxP, 0x1f, 0).expect("params");
        let layout = input_layout(DumpDecoder::UfxP).expect("layout");
        let descriptors = [entry(0x0d, 0, 1.0)];
        let values: Vec<Vec<Option<f32>>> = (0..9).map(|_| vec![Some(1.0)]).collect();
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
            vec![(((0x34a0 + 0x20) as u32) << 16) | 100]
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
    fn settings_words_apply_the_clock_source_remap_and_special_bases() {
        let params = settings_params(DumpDecoder::Hm, 0x20).expect("params");
        assert_eq!(params.base, 0x3b60_0000);
        let descriptors = [entry(0x2d, 0, 1.0)];
        assert_eq!(settings_words(params, &descriptors, &[Some(5.0)]), vec![0x3b60_000d]);
        assert_eq!(settings_words(params, &descriptors, &[Some(9.0)]), vec![0x3b60_0006]);
        assert_eq!(settings_words(params, &descriptors, &[Some(2.0)]), vec![0x3b60_0002]);
        assert_eq!(settings_words(params, &descriptors, &[None]), Vec::<u32>::new());
        assert!(settings_params(DumpDecoder::UcxUfx, 0x06).is_none());
        // Fields 0x11/0x12/0x17 send at the special base on
        // UsbH19 product 0x25 and on UfxP, not on other UsbH19
        // products.
        let descriptors = [entry(0x11, 2, 1.0)];
        let params = settings_params(DumpDecoder::UsbH19, 0x25).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3052_0003]);
        let params = settings_params(DumpDecoder::UsbH19, 0x22).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3002_0003]);
        let params = settings_params(DumpDecoder::UfxP, 0x1f).expect("params");
        assert_eq!(settings_words(params, &descriptors, &[Some(3.0)]), vec![0x3052_0003]);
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
    fn hm_queue_params_follow_rate_band_and_halved_products() {
        assert_eq!(hm_queue_params(8, 0).capacity, 4096);
        assert_eq!(hm_queue_params(8, 3).capacity, 2048);
        assert_eq!(hm_queue_params(8, 8).capacity, 1024);
        assert_eq!(hm_queue_params(8, 99).capacity, 1024);
        assert_eq!(hm_queue_params(0x20, 0).capacity, 2048);
        assert_eq!(hm_queue_params(0x09, 3).capacity, 1024);
        assert_eq!(hm_queue_params(0x2c, 8).capacity, 512);
        let params = hm_queue_params(8, 0);
        assert_eq!((params.first_delay_ms, params.period_ms, params.skip_elapsed_ms), (30, 20, 10));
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
