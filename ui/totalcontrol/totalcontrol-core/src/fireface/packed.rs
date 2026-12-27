//! Packed-class runtime send laws: the word production behind normal
//! mixer operation on the UsbH19, UfxP and Hm classes.
//!
//! One generic law serves every packed class. The class supplies only
//! its own inputs: the element stride, the descriptor tables, the
//! settings word base and the matrix ring word form. Laws:
//! FIREFFACE-UCX-II-PROTOCOL-SPEC section 9 (UsbH19),
//! FIREFFACE-UFX-II-PROTOCOL-SPEC section 9 (UfxP),
//! DIGIFACE-USB-PROTOCOL-SPEC sections 6 and 9 (Hm).
//!
//! Preconditions the caller owns: no word is produced for a flush
//! while the class startup countdown is nonzero, and a cell's dirty
//! flag clears only when its word sends successfully.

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

/// Per-class strip parameters: the element stride every channel
/// address is built from, and the first channel at which a
/// flag-bit-0 field sends no word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedStripParams {
    pub element_stride: u32,
    pub flag_bit0_threshold: usize,
}

/// The strip parameters of one packed class and product. `None`
/// for the word-pair class, which has no packed strip law.
pub fn strip_params(decoder: DumpDecoder, product: u32) -> Option<PackedStripParams> {
    let element_stride = match decoder {
        DumpDecoder::UsbH19 => 0x40,
        DumpDecoder::UfxP => 0x30,
        DumpDecoder::Hm => 0x26,
        DumpDecoder::UcxUfx => return None,
    };
    Some(PackedStripParams {
        element_stride,
        flag_bit0_threshold: flag_bit0_threshold(decoder, product),
    })
}

/// One strip word: the element address in bits 16..31 and the
/// payload in the low 16 bits. The element address is the channel
/// times the class stride plus the descriptor register.
pub fn strip_word(params: PackedStripParams, channel: usize, register: u16, payload: u16) -> u32 {
    let element = channel as u32 * params.element_stride + u32::from(register);
    (element << 16) | u32::from(payload)
}

/// The words of one strip flush scan. `values[channel]` holds the
/// channel's cell values aligned with `descriptors`; `None` is a
/// clean cell and sends no word. Laws, all classes:
///
/// - a descriptor register of `0xffff` sends no word;
/// - a flag-bit-0 field at or above the class channel threshold
///   sends no word;
/// - field `0x0b` clamps its cell to -65..0 before the factor;
/// - on an output scan, field `0x03` clamps the same way, and
///   sends -65.0 while the channel's mute-force flag is set;
/// - field `0x00` on an even channel also sends the same word at
///   the next channel.
pub fn strip_words(
    params: PackedStripParams,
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
            if descriptor.register == 0xffff {
                continue;
            }
            if FLAG_BIT0_FIELDS.contains(&descriptor.field)
                && channel >= params.flag_bit0_threshold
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
            words.push(strip_word(params, channel, descriptor.register, payload));
            if descriptor.field == 0x00 && channel % 2 == 0 {
                words.push(strip_word(
                    params,
                    channel + 1,
                    descriptor.register,
                    payload,
                ));
            }
        }
    }
    words
}

/// The output level, pan and mute triple of one output channel.
/// The element base is the input count plus the channel, times
/// the class stride. Level register 0 carries the level clamped
/// to -65..6 dB times 10; pan register 1 carries the pan times
/// 100; mute register 2 carries 2 while the output pair is
/// linked, 1 when the mute cell is above 0.5 and the pair is not
/// linked, and 0 otherwise.
pub fn output_triple_words(
    params: PackedStripParams,
    input_count: usize,
    channel: usize,
    level_db: f32,
    pan: f32,
    muted: bool,
    linked: bool,
) -> [u32; 3] {
    let base = (input_count + channel) as u32 * params.element_stride;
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
        (base << 16) | u32::from(level),
        ((base + 1) << 16) | u32::from(pan),
        ((base + 2) << 16) | u32::from(mute),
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

/// The flush-tail words of one matrix ring entry, per class word
/// form. The level word always sends. The pan word follows at
/// the same address with its half bit set, only while the pan
/// payload is below 101. `None` where the class has no stated
/// ring word form.
pub fn matrix_ring_words(decoder: DumpDecoder, entry: &MatrixRingEntry) -> Option<Vec<u32>> {
    let (address, level_mask, pan_half_bit): (u32, u32, u32) = match decoder {
        DumpDecoder::UsbH19 => (
            (((u32::from(entry.destination) | 0x80) << 6) | u32::from(entry.source)) << 16,
            0x7fff,
            0x8000,
        ),
        DumpDecoder::Hm => (
            (((u32::from(entry.source) | 0x700) << 8) | u32::from(entry.destination)) << 12,
            0x7ff,
            0x800,
        ),
        DumpDecoder::UfxP | DumpDecoder::UcxUfx => return None,
    };
    let mut words = vec![address | (u32::from(entry.level as u16) & level_mask)];
    if entry.pan < 0x65 {
        words.push(address | pan_half_bit | (u32::from(entry.pan as u16) & level_mask));
    }
    Some(words)
}

/// The settings word base of one packed class. `None` for the
/// word-pair class.
pub fn settings_word_base(decoder: DumpDecoder) -> Option<u32> {
    match decoder {
        DumpDecoder::UsbH19 | DumpDecoder::UfxP => Some(0x3000_0000),
        DumpDecoder::Hm => Some(0x3b60_0000),
        DumpDecoder::UcxUfx => None,
    }
}

/// The words of the settings bank. `values` aligns with
/// `descriptors`; `None` is a clean cell. Field `0x2d` carries
/// the clock-source remap: values 4..6 gain 8, values 7 and
/// above lose 3.
pub fn settings_words(base: u32, descriptors: &[DescriptorEntry], values: &[Option<f32>]) -> Vec<u32> {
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
/// away from zero, at the class selector base.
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

/// The selector word base of one packed class and product.
/// UsbH19 sends at `0x30000000`, and at `0x30500000` on products
/// `0x25` and `0x2b`; UfxP sends at `0x30500000`; Hm sends at
/// `0x3bf80000`. `None` for the word-pair class.
pub fn selector_base(decoder: DumpDecoder, product: u32) -> Option<u32> {
    match decoder {
        DumpDecoder::UsbH19 => Some(if product == 0x25 || product == 0x2b {
            0x3050_0000
        } else {
            0x3000_0000
        }),
        DumpDecoder::UfxP => Some(0x3050_0000),
        DumpDecoder::Hm => Some(0x3bf8_0000),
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
}

impl Default for HmCellQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl HmCellQueue {
    /// The slot table capacity: 4096 slots.
    pub const CAPACITY: usize = 0x1000;

    /// An empty queue.
    pub fn new() -> Self {
        Self {
            slots: vec![None; Self::CAPACITY],
            queued: 0,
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

    /// The scaled level queued at one slot, if any.
    pub fn queued_value(&self, slot: usize) -> Option<i32> {
        self.slots.get(slot).copied().flatten()
    }

    /// Queue one send and submit it at once through `submit`,
    /// which receives the slot index, the scaled level and
    /// whether the entry is new, and reports device success. A
    /// level of exactly 0 removes any queued entry and submits
    /// nothing. Returns false when the submit failed.
    pub fn enqueue(
        &mut self,
        playback: bool,
        source: usize,
        destination: usize,
        level_linear: f32,
        submit: &mut dyn FnMut(usize, i32, bool) -> bool,
    ) -> bool {
        let slot = Self::slot_index(playback, source, destination);
        if slot >= Self::CAPACITY {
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
        for slot in 0..Self::CAPACITY {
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
    fn a_usbh19_strip_word_places_channel_stride_and_register() {
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        assert_eq!(params.element_stride, 0x40);
        // Channel 1, register 2, payload 7: element 0x42.
        assert_eq!(strip_word(params, 1, 2, 7), 0x0042_0007);
        let params = strip_params(DumpDecoder::UfxP, 0x1f).expect("params");
        assert_eq!(params.element_stride, 0x30);
        assert_eq!(strip_word(params, 1, 2, 7), 0x0032_0007);
        let params = strip_params(DumpDecoder::Hm, 0x08).expect("params");
        assert_eq!(params.element_stride, 0x26);
        assert_eq!(strip_word(params, 1, 2, 7), 0x0028_0007);
        assert!(strip_params(DumpDecoder::UcxUfx, 0x06).is_none());
    }

    #[test]
    fn a_strip_scan_sends_only_dirty_cells() {
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let values = vec![
            cell(&set.input, 0x02, 1.0),
            vec![None; set.input.len()],
        ];
        let words = strip_words(params, &set.input, &values, false, &[]);
        // Field 0x02 is register 0 on channel 0, payload 1.
        assert_eq!(words, vec![0x0000_0001]);
    }

    #[test]
    fn a_flag_bit0_field_stops_at_the_class_threshold() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        // Field 0x04 (flag-bit-0) dirty on channels 7 and 8:
        // only channel 7 sends.
        let mut values: Vec<Vec<Option<f32>>> = (0..9)
            .map(|_| vec![None; set.input.len()])
            .collect();
        values[7] = cell(&set.input, 0x04, 1.0);
        values[8] = cell(&set.input, 0x04, 1.0);
        let words = strip_words(params, &set.input, &values, false, &[]);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0] >> 16, 7 * 0x40 + 9);
    }

    #[test]
    fn field_0x0b_clamps_before_the_factor() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        let values = vec![cell(&set.input, 0x0b, 3.0)];
        let words = strip_words(params, &set.input, &values, false, &[]);
        // Clamped to 0 before the x10 factor: payload 0.
        assert_eq!(words, vec![0x0001_0000]);
    }

    #[test]
    fn field_0_on_an_even_channel_also_sends_at_the_next_channel() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        let values = vec![cell(&set.input, 0x00, 2.0), vec![None; set.input.len()]];
        let words = strip_words(params, &set.input, &values, false, &[]);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0] >> 16, 2);
        assert_eq!(words[1] >> 16, 0x40 + 2);
        assert_eq!(words[0] & 0xffff, words[1] & 0xffff);
    }

    #[test]
    fn an_output_field_0x03_sends_off_while_mute_forced() {
        let set = descriptor_set(DumpDecoder::UsbH19, 0x25, 0x20);
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        let values = vec![cell(&set.output, 0x03, -3.0)];
        let words = strip_words(params, &set.output, &values, true, &[true]);
        // -65 dB at factor 10: payload -650.
        assert_eq!(words, vec![0x0003_0000 | ((-650i32 as u32) & 0xffff)]);
        let words = strip_words(params, &set.output, &values, true, &[false]);
        assert_eq!(words, vec![0x0003_0000 | ((-30i32 as u32) & 0xffff)]);
    }

    #[test]
    fn the_output_triple_carries_level_pan_and_mute_payloads() {
        let params = strip_params(DumpDecoder::UsbH19, 0x25).expect("params");
        // Input count 4, channel 1: base element (4+1)*0x40 = 0x140.
        let words = output_triple_words(params, 4, 1, -6.0, 0.5, true, false);
        assert_eq!(words[0], 0x0140_0000 | ((-60i32 as u32) & 0xffff));
        assert_eq!(words[1], 0x0141_0000 | 50);
        assert_eq!(words[2], 0x0142_0001);
        // Linked wins over the mute cell.
        let words = output_triple_words(params, 4, 1, 9.0, 0.0, true, true);
        // Level clamps at +6 dB: payload 60.
        assert_eq!(words[0] & 0xffff, 60);
        assert_eq!(words[2] & 0xffff, 2);
        let words = output_triple_words(params, 4, 1, 0.0, 0.0, false, false);
        assert_eq!(words[2] & 0xffff, 0);
    }

    #[test]
    fn a_matrix_ring_entry_packs_level_and_pan_words() {
        let entry = matrix_ring_entry(3, 5, -6.5, -0.25);
        assert_eq!(entry.level, -65);
        assert_eq!(entry.pan, -25);
        let words = matrix_ring_words(DumpDecoder::UsbH19, &entry).expect("words");
        // Address: 0x2000 | dest 5 << 6 | src 3, in bits 16..30.
        let address = ((0x2000 | (5 << 6) | 3) << 16) as u32;
        assert_eq!(words[0], address | ((-65i32 as u32) & 0x7fff));
        assert_eq!(words[1], address | 0x8000 | ((-25i32 as u32) & 0x7fff));

        let words = matrix_ring_words(DumpDecoder::Hm, &entry).expect("words");
        let address = ((((3u32 | 0x700) << 8) | 5) << 12) as u32;
        assert_eq!(words[0], address | ((-65i32 as u32) & 0x7ff));
        assert_eq!(words[1], address | 0x800 | ((-25i32 as u32) & 0x7ff));

        assert!(matrix_ring_words(DumpDecoder::UfxP, &entry).is_none());
    }

    #[test]
    fn a_matrix_ring_entry_at_the_pan_guard_sends_no_pan_word() {
        let mut entry = matrix_ring_entry(0, 0, 0.0, 1.0);
        entry.pan = 101;
        assert_eq!(matrix_ring_words(DumpDecoder::UsbH19, &entry).expect("w").len(), 1);
        entry.pan = 100;
        assert_eq!(matrix_ring_words(DumpDecoder::UsbH19, &entry).expect("w").len(), 2);
    }

    #[test]
    fn settings_words_apply_the_clock_source_remap() {
        let base = settings_word_base(DumpDecoder::Hm).expect("base");
        assert_eq!(base, 0x3b60_0000);
        let descriptors = [DescriptorEntry {
            field: 0x2d,
            register: 0,
            factor: 1.0,
        }];
        assert_eq!(settings_words(base, &descriptors, &[Some(5.0)]), vec![0x3b60_000d]);
        assert_eq!(settings_words(base, &descriptors, &[Some(9.0)]), vec![0x3b60_0006]);
        assert_eq!(settings_words(base, &descriptors, &[Some(2.0)]), vec![0x3b60_0002]);
        assert_eq!(settings_words(base, &descriptors, &[None]), Vec::<u32>::new());
        assert!(settings_word_base(DumpDecoder::UcxUfx).is_none());
    }

    #[test]
    fn the_selector_sends_main_b_only_behind_its_gate() {
        assert_eq!(selector_sent(2.0, 3.0, 1.0), 3.0);
        assert_eq!(selector_sent(2.0, 3.0, 0.0), 2.0);
        assert_eq!(selector_sent(2.0, -1.0, 1.0), 2.0);
        assert_eq!(selector_word(0x3050_0000, 2.0, 3.0, 1.0), 0x3050_0000 | 2);
        assert_eq!(
            selector_base(DumpDecoder::UsbH19, 0x25),
            Some(0x3050_0000)
        );
        assert_eq!(
            selector_base(DumpDecoder::UsbH19, 0x22),
            Some(0x3000_0000)
        );
        assert_eq!(selector_base(DumpDecoder::Hm, 0x08), Some(0x3bf8_0000));
        assert_eq!(field18_word(7, 2), 0x3e00_0000 | (7 << 8) | 2);
    }

    #[test]
    fn name_words_pack_two_characters_per_word() {
        let words = name_tail_words(0x2800_0000, "AB");
        assert_eq!(words[0], 0x2800_0000 | u32::from(b'A') | (u32::from(b'B') << 8));
        assert_eq!(words[1], 0x2801_0000);
        // A nonzero control character sends as a dot.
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
        // A second write to the slot is not new.
        let ok = queue.enqueue(false, 2, 3, 0.25, &mut |slot, value, is_new| {
            seen.push((slot, value, is_new));
            true
        });
        assert!(ok);
        assert_eq!(queue.queued(), 1);
        assert_eq!(seen[1].2, false);
        // Failure on a new entry rolls it back.
        let ok = queue.enqueue(false, 5, 3, 0.5, &mut |_, _, _| false);
        assert!(!ok);
        assert_eq!(queue.queued(), 1);
        assert!(queue.queued_value(HmCellQueue::slot_index(false, 5, 3)).is_none());
        // Failure on an existing entry keeps the previous value.
        let ok = queue.enqueue(false, 2, 3, 0.75, &mut |_, _, _| false);
        assert!(!ok);
        assert_eq!(
            queue.queued_value(HmCellQueue::slot_index(false, 2, 3)),
            Some(8192)
        );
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
