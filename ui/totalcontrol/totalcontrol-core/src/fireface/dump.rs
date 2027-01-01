//! Decode a full state dump into scene fields.
//!
//! The UCX dump is requested with `0x3f99 = 0x0812`; see
//! `docs/spec/FIREFFACE-UCX-PROTOCOL-SPEC.md`, appendix A.
//!
//! [`DecodedDump`] is the generalized intermediate stage for every
//! word-dump class: raw received stream → decoded records → populated
//! data model, before normal operation commences. It keeps the raw
//! stream alongside the unpacked words and the classified records, so
//! a dump is stored completely even where a word's meaning is still
//! open. Class laws (request, sentinel, window, decoder kind) live
//! once in the profile store (`WordDumpSpec`); this module reads them.

use std::collections::HashMap;

use crate::channel::{
    Dynamics, Echo, EqBandType, InputEq, InputLevel, Reverb, RoomEq,
};
use crate::scene::Scene;

use super::protocol::ucx;

/// Output pairs in the requested dump.  TotalControl's pair 0 is Phones;
/// the dump stores Phones at 0x18 and AN1/2 at 0x12.
pub(crate) const OUTPUT_BLOCKS: [u16; 9] = [0x18, 0x12, 0x14, 0x16, 0x1a, 0x1c, 0x1e, 0x20, 0x22];

/// Reporting tolerance for the tenths-encoded level, gain, Q and ratio
/// fields. RME's `ChangeParam` stores a value silently when the scaled
/// delta is at most 0.006; these descriptors carry factor 10, so the
/// delta is scaled by `factor * 0.01` and 0.06 in host units is silent.
/// The device step is 0.1, so the maximum rounding difference between
/// a host value and its device word is 0.05 and never reports.
const TENTHS_TOLERANCE: f32 = 0.06;

#[derive(Clone, Debug, Default)]
pub struct UcxDump {
    pub words: HashMap<u16, u16>,
}

/// The address group one decoded dump word belongs to, under its
/// class's receive law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DumpGroup {
    /// A channel (input or output strip) word.
    Channel,
    /// A settings-descriptor word.
    Settings,
    /// A stand-alone input-mix record word (UCX class).
    InputMix,
    /// A global word (version, verbatim, rolling status, ...).
    Global,
    /// An output-DSP (RoomEQ) block word.
    OutputDsp,
    /// A matrix word.
    Matrix,
    /// A byte-pair array word; its effect is still open.
    BytePair,
    /// A recording-handler word. The register is the handler
    /// index; indices 0..0x10 store recording state.
    Recording,
    /// No group law applies to this address in this class.
    Other,
}

/// The semantic label layer 3 assigns to one decoded word: the
/// descriptor field the word's register selects, or one of the
/// output volume and balance properties that carry no field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldLabel {
    /// The descriptor field the register selects.
    Field(u16),
    /// Output register 0 with no matching field: output volume.
    OutputVolume,
    /// Output register 1 with no matching field: output balance.
    OutputBalance,
}

/// Which half of a matrix cell one matrix word carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatrixHalf {
    /// The cell level, scaled by 0.1.
    Level,
    /// The cell pan, scaled by 0.01.
    Pan,
}

/// One decoded matrix word: one half of one matrix cell. `value`
/// is the sign-extended word value under the class's matrix law;
/// `scaled` is `value` × 0.1 for a level half and × 0.01 for a
/// pan half. Laws: FIREFFACE-UCX-II-PROTOCOL-SPEC §9 (UsbH19),
/// FIREFFACE-UFX-II-PROTOCOL-SPEC §9 (UfxP),
/// DIGIFACE-USB-PROTOCOL-SPEC §9 (Hm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatrixRecord {
    pub destination: usize,
    pub source: usize,
    pub half: MatrixHalf,
    pub value: i16,
    pub scaled: f32,
}

/// One decoded dump word: the intermediate record between the raw
/// stream and the data model. `element` and `register` carry the
/// class's address decomposition where its law defines one.
/// `field` and `scaled` carry layer 3: the register's field
/// meaning and the stored value (the signed word divided by the
/// descriptor factor; field 0 stores its signed word verbatim).
/// Both are `None` where no descriptor row selects the word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodedWord {
    pub address: u16,
    pub value: u16,
    pub group: DumpGroup,
    pub element: Option<u32>,
    pub register: Option<u16>,
    pub field: Option<FieldLabel>,
    pub scaled: Option<f32>,
}

/// A completely stored dump, decoded by one class's decoder laws.
///
/// `words` is the unpacked address→value map; `records` classifies
/// every word (sorted by address); `raw_stream` keeps the received
/// packed stream verbatim for the packed classes (empty when the
/// capture already arrived as a word map). `version` is the version
/// byte (bits 8..15) of the class's version word. `product`,
/// `input_count` and `output_count` are the decode-time profile
/// facts the labels were computed with; seeding recomputes each
/// word's family from them. `complete` is the static check only:
/// the stated minimum word count met and the completion sentinel
/// present. Capture completeness additionally requires two
/// consecutive drained batches with no new distinct address (the
/// capture path in `device.rs`); elapsed time never decides it.
#[derive(Clone, Debug)]
pub struct DecodedDump {
    pub decoder: crate::profile::DumpDecoder,
    pub words: HashMap<u16, u16>,
    pub raw_stream: Vec<u32>,
    pub records: Vec<DecodedWord>,
    pub version: Option<u8>,
    pub product: u32,
    pub input_count: usize,
    pub output_count: usize,
    pub complete: bool,
    /// The decoded matrix words, one record per
    /// (destination, source, half), sorted in that order. A
    /// later stream word for the same cell replaces the earlier
    /// one. The UCX class carries no matrix records here; its
    /// stored input-mix records are read from `words`.
    pub matrix: Vec<MatrixRecord>,
    /// A matrix word addressed a destination outside the
    /// profile's output range (UsbH19) or a destination base at
    /// or above 0x5e (UfxP). Such a word ends the receive
    /// window early in the packed classes and stores nothing.
    pub matrix_overflow: bool,
}

/// Unpack one packed stream word. A word is valid when its
/// set-bit count is odd; the address is bits 16..30 and the
/// value the low 16 bits. `None` for an invalid-parity word.
pub fn unpack_packed_word(word: u32) -> Option<(u16, u16)> {
    (word.count_ones() % 2 == 1)
        .then(|| (((word >> 16) & 0x7fff) as u16, (word & 0xffff) as u16))
}

impl DecodedDump {
    /// Decode a capture that already arrived as an address→value map
    /// (the UCX class, and any backend feeding the shared capture).
    pub fn decode_words(
        decoder: crate::profile::DumpDecoder,
        words: HashMap<u16, u16>,
        spec: &crate::profile::WordDumpSpec,
        product: u32,
        input_count: usize,
        output_count: usize,
    ) -> Self {
        Self::from_words(
            decoder,
            words,
            Vec::new(),
            spec,
            product,
            input_count,
            output_count,
            None,
        )
    }

    /// Decode a packed 32-bit stream (UsbH19, UfxP, Hm classes).
    ///
    /// A stream word is valid when its set-bit count is odd. The
    /// address is bits 16..30, the value the low 16 bits, and bit 31
    /// the parity bit. Invalid words are dropped from the map and
    /// the records; the raw stream keeps them.
    pub fn decode_packed(
        decoder: crate::profile::DumpDecoder,
        stream: &[u32],
        spec: &crate::profile::WordDumpSpec,
        product: u32,
        input_count: usize,
        output_count: usize,
    ) -> Self {
        let version_address = spec.completion_sentinel;
        // Replay the stream order: a receiver reinstalls its
        // descriptor set when the version byte changes, so each
        // address labels under the set active at its last stream
        // occurrence. Words before the first version word label
        // under that first version byte; a stream with no version
        // word labels under version 0.
        let mut current_version: u8 = stream
            .iter()
            .filter_map(|&word| unpack_packed_word(word))
            .filter_map(|(address, value)| {
                (address == version_address).then(|| ((value >> 8) as u8))
            })
            .next()
            .unwrap_or(0);
        let mut words: HashMap<u16, u16> = HashMap::new();
        let mut last_versions: HashMap<u16, u8> = HashMap::new();
        for &word in stream {
            let Some((address, value)) = unpack_packed_word(word) else {
                continue;
            };
            if address == version_address {
                current_version = (value >> 8) as u8;
            }
            words.insert(address, value);
            last_versions.insert(address, current_version);
        }
        Self::from_words(
            decoder,
            words,
            stream.to_vec(),
            spec,
            product,
            input_count,
            output_count,
            Some(last_versions),
        )
    }

    fn from_words(
        decoder: crate::profile::DumpDecoder,
        words: HashMap<u16, u16>,
        raw_stream: Vec<u32>,
        spec: &crate::profile::WordDumpSpec,
        product: u32,
        input_count: usize,
        output_count: usize,
        last_versions: Option<HashMap<u16, u8>>,
    ) -> Self {
        let complete = words.len() >= spec.minimum_words
            && words.contains_key(&spec.completion_sentinel);
        // The version word is the completion sentinel for the packed
        // classes; the UCX class carries its version at `0x3f00`.
        let version_address = match decoder {
            crate::profile::DumpDecoder::UcxUfx => 0x3f00,
            _ => spec.completion_sentinel,
        };
        let version = words
            .get(&version_address)
            .map(|value| (value >> 8) as u8);
        // Layer 3 selects its descriptor set by version byte. A
        // packed stream replays its order, so each address uses
        // the set active at its last occurrence; a word-map
        // capture has no order and uses the dump's final version
        // byte for every word. A dump without its version word
        // selects the version-0 set and still stores every word.
        let final_version = version.unwrap_or(0);
        let mut descriptor_cache: HashMap<u8, super::descriptors::DescriptorSet> = HashMap::new();
        for byte in last_versions
            .as_ref()
            .map(|versions| versions.values().copied().collect::<Vec<u8>>())
            .unwrap_or_else(|| vec![final_version])
        {
            descriptor_cache
                .entry(byte)
                .or_insert_with(|| super::descriptors::descriptor_set(decoder, product, byte));
        }
        let mut addresses: Vec<u16> = words.keys().copied().collect();
        addresses.sort_unstable();
        let records = addresses
            .iter()
            .map(|&address| {
                let (group, element, register, family) =
                    classify(decoder, product, input_count, output_count, address);
                let value = words[&address];
                let active_version = last_versions
                    .as_ref()
                    .and_then(|versions| versions.get(&address).copied())
                    .unwrap_or(final_version);
                let descriptors = descriptor_cache
                    .entry(active_version)
                    .or_insert_with(|| {
                        super::descriptors::descriptor_set(decoder, product, active_version)
                    });
                let (field, scaled) = label_word(
                    decoder,
                    product,
                    input_count,
                    output_count,
                    descriptors,
                    address,
                    value,
                    group,
                    element,
                    register,
                    family,
                );
                DecodedWord {
                    address,
                    value,
                    group,
                    element,
                    register,
                    field,
                    scaled,
                }
            })
            .collect();
        let (matrix, matrix_overflow) = if raw_stream.is_empty() {
            decode_matrix_words(decoder, product, &words, input_count, output_count)
        } else {
            decode_matrix_stream(decoder, product, &raw_stream, input_count, output_count)
        };
        Self {
            decoder,
            words,
            raw_stream,
            records,
            version,
            product,
            input_count,
            output_count,
            complete,
            matrix,
            matrix_overflow,
        }
    }

    /// The scaled level and pan of one matrix cell. A half with
    /// no record is `None`; no default is applied here.
    pub fn matrix_level_pan(&self, destination: usize, source: usize) -> (Option<f32>, Option<f32>) {
        let mut level = None;
        let mut pan = None;
        for record in &self.matrix {
            if record.destination == destination && record.source == source {
                match record.half {
                    MatrixHalf::Level => level = Some(record.scaled),
                    MatrixHalf::Pan => pan = Some(record.scaled),
                }
            }
        }
        (level, pan)
    }

    /// The UCX-class view of this dump, for the existing scene
    /// comparison and seeding path. Only the UCX class has one.
    pub fn ucx_dump(&self) -> UcxDump {
        UcxDump::new(self.words.clone())
    }

    /// Populate the data model from this decoded dump.
    ///
    /// The UCX class delegates to its verified comparison path,
    /// which applies the unit's fields to the scene clone. The
    /// packed classes seed the strip fields (including the
    /// reference-level code of field `0x04` in both heads, the
    /// 48 V field `0x0d`, the pad field `0x14` and the output
    /// balance property), the output-mute-enable and Dim
    /// settings, and the Reverb/Echo blocks from their labeled
    /// records, silently: seeding is not a comparison, so it
    /// returns no differences.
    pub fn apply_to_scene(&self, scene: &mut Scene) -> Vec<String> {
        match self.decoder {
            // Product 6 (UCX) delegates to its verified
            // comparison path. Products 4 and `0x0a` carry
            // sequential blocks and seed like the packed
            // classes.
            crate::profile::DumpDecoder::UcxUfx if matches!(self.product, 4 | 0x0a) => {
                self.apply_packed_records(scene);
                Vec::new()
            }
            crate::profile::DumpDecoder::UcxUfx => self.ucx_dump().differences_into(scene),
            _ => {
                self.apply_packed_records(scene);
                Vec::new()
            }
        }
    }

    /// Seed one packed-class dump into the scene from its labeled
    /// records. Field meanings are the shared descriptor template
    /// (FIREFFACE-UCX-PROTOCOL-SPEC appendix A); each class supplies
    /// only its registers and factors through the labels.
    fn apply_packed_records(&self, scene: &mut Scene) {
        use crate::profile::DumpDecoder;
        let mut input_links: Vec<(usize, bool)> = Vec::new();
        let mut output_links: Vec<(usize, bool)> = Vec::new();
        let mut effects: HashMap<u16, f32> = HashMap::new();
        // Loop-DSP fields (`0x15`..`0x2f`) are collected per
        // element and applied after the loop, so an EQ band's
        // gain lands before its type (see `apply_packed_dsp`).
        let mut dsp: HashMap<(usize, u16), f32> = HashMap::new();
        // Output-DSP (RoomEQ) fields are collected per output
        // element and applied after the loop.
        let mut room_eq: HashMap<usize, HashMap<u16, f32>> = HashMap::new();
        for record in &self.records {
            let Some(scaled) = record.scaled else {
                continue;
            };
            let on = scaled != 0.0;
            match record.group {
                DumpGroup::Channel => {
                    let Some(element) = record.element else {
                        continue;
                    };
                    let element = element as usize;
                    if element < self.input_count + self.output_count {
                        if let Some(FieldLabel::Field(field @ 0x15..=0x2f)) = record.field {
                            dsp.insert((element, field), scaled);
                        }
                    }
                    if element < self.input_count {
                        let Some(input) = scene.inputs.get_mut(element) else {
                            continue;
                        };
                        match record.field {
                            Some(FieldLabel::Field(0x00)) => {
                                if element % 2 == 0 {
                                    input_links.push((element / 2, on));
                                }
                            }
                            Some(FieldLabel::Field(0x02)) => input.mute = on,
                            // Field `0x04` is the reference-level
                            // code (factor 1.0 in both packed
                            // heads that carry it). The raw code
                            // seeds `ref_level`; codes 0..=2 also
                            // name an `InputLevel`.
                            Some(FieldLabel::Field(0x04)) => {
                                let code =
                                    scaled.round().clamp(0.0, f32::from(u16::MAX)) as u16;
                                input.ref_level = code;
                                input.level = InputLevel::from_code(code);
                            }
                            Some(FieldLabel::Field(0x05)) => {
                                input.gain = Some(scaled.round().max(0.0) as u32);
                            }
                            Some(FieldLabel::Field(0x0d)) => input.phantom = on,
                            Some(FieldLabel::Field(0x14)) => input.pad = on,
                            Some(FieldLabel::Field(0x06)) => input.autoset = on,
                            Some(FieldLabel::Field(0x07)) => input.phase = on,
                            Some(FieldLabel::Field(0x08)) => input.ms_proc = on,
                            Some(FieldLabel::Field(0x0b)) => {
                                // The Hm receiver suppresses this
                                // word when the new and current
                                // values are both above -0.05 or
                                // both at or below -65.0. Labeling
                                // is stateless, so the suppression
                                // applies here against the model.
                                let suppressed = self.decoder == DumpDecoder::Hm
                                    && ((scaled > -0.05 && input.fx_send_db > -0.05)
                                        || (scaled <= -65.0 && input.fx_send_db <= -65.0));
                                if !suppressed {
                                    input.fx_send_db = scaled;
                                }
                            }
                            Some(FieldLabel::Field(0x0e)) => input.instrument = on,
                            Some(FieldLabel::Field(0x0f)) => input.record = on,
                            // Field `0x09` is the stereo width
                            // (factor 100.0): 1.0 full stereo,
                            // 0.0 mono, -1.0 swapped.
                            Some(FieldLabel::Field(0x09)) => {
                                input.width = scaled.clamp(-1.0, 1.0);
                            }
                            // Field `0x10` is the play-channel
                            // index, stored raw.
                            Some(FieldLabel::Field(0x10)) => {
                                input.play_channel = scaled.round() as i32;
                            }
                            _ => {}
                        }
                    } else if element < self.input_count + self.output_count {
                        let out_idx = element - self.input_count;
                        let Some(output) = scene.outputs.get_mut(out_idx) else {
                            continue;
                        };
                        match record.field {
                            Some(FieldLabel::Field(0x00)) => {
                                if out_idx % 2 == 0 {
                                    output_links.push((out_idx / 2, on));
                                }
                            }
                            Some(FieldLabel::Field(0x02)) => output.mute = on,
                            Some(FieldLabel::Field(0x03)) => output.fx_return_db = scaled,
                            // Output-head field `0x04` is the
                            // reference-level code, as on inputs.
                            Some(FieldLabel::Field(0x04)) => {
                                output.ref_level =
                                    scaled.round().clamp(0.0, 255.0) as u8;
                            }
                            Some(FieldLabel::Field(0x07)) => {
                                if out_idx % 2 == 0 {
                                    output.phase_l = on;
                                } else {
                                    output.phase_r = on;
                                }
                            }
                            Some(FieldLabel::Field(0x0f)) => output.ms_proc = on,
                            // Field `0x10` is the play-channel
                            // index, stored raw.
                            Some(FieldLabel::Field(0x10)) => {
                                output.play_channel = scaled.round() as i32;
                            }
                            // The output-tail fields: `0x34` is
                            // the crossfeed code, stored raw;
                            // `0x05` is the slot-A gain field
                            // (factor 100.0) and seeds the
                            // channel-gain slot.
                            Some(FieldLabel::Field(0x34)) => {
                                output.crossfeed = scaled.round() as i32;
                            }
                            Some(FieldLabel::Field(0x05)) => {
                                output.gain_value = scaled;
                            }
                            Some(FieldLabel::OutputVolume) => {
                                output.volume = UcxDump::db_to_linear(scaled);
                            }
                            Some(FieldLabel::OutputBalance) => {
                                output.balance =
                                    (scaled * 100.0).round().clamp(-100.0, 100.0) as i8;
                            }
                            _ => {}
                        }
                    }
                }
                DumpGroup::Settings => match record.field {
                    Some(FieldLabel::Field(0x01)) => {
                        scene.settings.output_mute_enable = on;
                    }
                    Some(FieldLabel::Field(0x1a)) => scene.settings.dim = on,
                    Some(FieldLabel::Field(0x1b)) => scene.settings.dim_amount_db = scaled,
                    Some(FieldLabel::Field(0x22)) => scene.settings.mono = on,
                    Some(FieldLabel::Field(0x1f)) => scene.settings.recall_db = scaled,
                    // Hm gated field `0x11` is the Main Out
                    // assignment (factor 0.5): the scaled value
                    // is the zero-based output channel, and
                    // the model stores the pair. A negative
                    // scaled value carries no assignment.
                    Some(FieldLabel::Field(0x11)) => {
                        let pair = (scaled.round() / 2.0) as i32;
                        if pair < 0 {
                            scene.settings.main_out = None;
                        } else if (pair as usize) < self.output_count / 2 {
                            scene.settings.main_out = Some(pair as usize);
                        }
                    }
                    Some(FieldLabel::Field(field @ 0x2c..=0x40)) => {
                        effects.insert(field, scaled);
                    }
                    _ => {}
                },
                DumpGroup::OutputDsp => {
                    if let (Some(element), Some(FieldLabel::Field(field))) =
                        (record.element, record.field)
                    {
                        room_eq
                            .entry(element as usize)
                            .or_default()
                            .insert(field, scaled);
                    }
                }
                _ => {}
            }
        }
        let mut dsp_elements: Vec<usize> = dsp.keys().map(|(element, _)| *element).collect();
        dsp_elements.sort_unstable();
        dsp_elements.dedup();
        for element in dsp_elements {
            let fields: HashMap<u16, f32> = dsp
                .iter()
                .filter(|((el, _), _)| *el == element)
                .map(|((_, field), value)| (*field, *value))
                .collect();
            if element < self.input_count {
                if let Some(input) = scene.inputs.get_mut(element) {
                    apply_packed_dsp(
                        &fields,
                        input.eq.as_mut(),
                        input.dynamics.as_mut(),
                    );
                }
            } else if element < self.input_count + self.output_count {
                let out_idx = element - self.input_count;
                if let Some(output) = scene.outputs.get_mut(out_idx) {
                    apply_packed_dsp(
                        &fields,
                        output.eq.as_mut(),
                        output.dynamics.as_mut(),
                    );
                }
            }
        }
        for (element, fields) in &room_eq {
            if let Some(output) = scene.outputs.get_mut(*element) {
                // Field `0x36` is the output delay; wire units
                // are 0.01 ms (factor 100.0), so the scaled
                // value is milliseconds.
                if let Some(&scaled) = fields.get(&0x36) {
                    output.delay_ms = scaled.max(0.0);
                }
                let room = output.roomeq.get_or_insert_with(RoomEq::default);
                apply_packed_roomeq(fields, room);
            }
        }
        for (pair, linked) in input_links {
            if pair >= scene.settings.input_pair_link.len() {
                scene.settings.input_pair_link.resize(pair + 1, true);
            }
            scene.settings.input_pair_link[pair] = linked;
        }
        // The even member's `phase_r` readout mirrors the odd member's
        // own phase field, which the records above seeded per channel.
        for pair in 0..scene.inputs.len() / 2 {
            let right_phase = scene.inputs[pair * 2 + 1].phase;
            scene.inputs[pair * 2].phase_r = right_phase;
        }
        for (pair, linked) in output_links {
            if pair >= scene.settings.output_link.len() {
                scene.settings.output_link.resize(pair + 1, true);
            }
            scene.settings.output_link[pair] = linked;
        }
        // Matrix records seed the per-pair volumes and pans. A
        // destination pair has one volume and one pan slot per
        // source channel. The record that fills a slot is the
        // even destination's record, at the even source when the
        // source pair is linked: the vendor reconcile collapses
        // a linked pair's members to the even member's cell,
        // each linkage on its own side. A split output pair
        // additionally seeds the source channel's odd-destination
        // slots from the odd destination's record. A linked
        // output pair leaves the odd slots following the per-pair
        // slots. A level at or below -65 dB is off. Pan scales
        // from -1..1 onto -100..100. A source at or above the
        // input count is a playback channel, and playback
        // sources carry no pair linkage.
        let mut level_of: HashMap<(usize, usize), f32> = HashMap::new();
        let mut pan_of: HashMap<(usize, usize), f32> = HashMap::new();
        for record in &self.matrix {
            match record.half {
                MatrixHalf::Level => {
                    level_of.insert((record.destination, record.source), record.scaled);
                }
                MatrixHalf::Pan => {
                    pan_of.insert((record.destination, record.source), record.scaled);
                }
            }
        }
        let input_linked = scene.settings.input_pair_link.clone();
        let output_linked = scene.settings.output_link.clone();
        let seed_cells = |volumes: &mut Vec<f32>,
                          pans: &mut Vec<i8>,
                          odd_volumes: &mut Vec<Option<f32>>,
                          odd_pans: &mut Vec<Option<i8>>,
                          source: usize| {
            let source_linked = source < self.input_count
                && input_linked.get(source / 2).copied().unwrap_or(true);
            for pair in 0..volumes.len() {
                let effective_source = if source_linked { source & !1 } else { source };
                let destination = pair * 2;
                if let Some(&scaled) = level_of.get(&(destination, effective_source)) {
                    volumes[pair] = UcxDump::db_to_linear(scaled);
                }
                if pair < pans.len() {
                    if let Some(&scaled) = pan_of.get(&(destination, effective_source)) {
                        pans[pair] = (scaled * 100.0).round().clamp(-100.0, 100.0) as i8;
                    }
                }
                if output_linked.get(pair).copied().unwrap_or(true) {
                    if pair < odd_volumes.len() {
                        odd_volumes[pair] = None;
                    }
                    if pair < odd_pans.len() {
                        odd_pans[pair] = None;
                    }
                } else {
                    let odd_destination = destination + 1;
                    if let Some(&scaled) = level_of.get(&(odd_destination, effective_source)) {
                        if pair >= odd_volumes.len() {
                            odd_volumes.resize(pair + 1, None);
                        }
                        odd_volumes[pair] = Some(UcxDump::db_to_linear(scaled));
                    }
                    if let Some(&scaled) = pan_of.get(&(odd_destination, effective_source)) {
                        if pair >= odd_pans.len() {
                            odd_pans.resize(pair + 1, None);
                        }
                        odd_pans[pair] =
                            Some((scaled * 100.0).round().clamp(-100.0, 100.0) as i8);
                    }
                }
            }
        };
        for (index, input) in scene.inputs.iter_mut().enumerate() {
            seed_cells(
                &mut input.volumes,
                &mut input.pans,
                &mut input.odd_volumes,
                &mut input.odd_pans,
                index,
            );
        }
        let input_count = self.input_count;
        for (index, playback) in scene.playbacks.iter_mut().enumerate() {
            seed_cells(
                &mut playback.volumes,
                &mut playback.pans,
                &mut playback.odd_volumes,
                &mut playback.odd_pans,
                input_count + index,
            );
        }
        if let Some(reverb) = scene.settings.reverb.as_mut() {
            apply_packed_reverb(&effects, self.product, self.version, reverb);
        }
        if let Some(echo) = scene.settings.echo.as_mut() {
            apply_packed_echo(&effects, echo);
        }
    }
}

/// One matrix word's decomposition, or the early-end mark for a
/// matrix word outside the destination range.
enum MatrixWord {
    Record(MatrixRecord),
    Overflow,
}

/// Decompose one packed matrix word from its address and value.
/// The half and group bits ride the value half of the stream
/// word, so the decomposition needs both halves. Laws:
/// FIREFFACE-UCX-II-PROTOCOL-SPEC §9 (UsbH19 addresses
/// `0x2000..0x3000`: destination address bits 6..11, source
/// address bits 0..5, value bit 15 selects the half, value bit
/// 14 sets the sign bit above the low 15 bits; a destination at
/// or above the output count stores nothing),
/// FIREFFACE-UFX-II-PROTOCOL-SPEC §9 (UfxP addresses `0x4000`
/// and above: source address bits 6..13, destination base from
/// address bits 0..5 and value bit 15, value bits 13..14 select
/// the row within the base (level at the base, pan at the base,
/// level at the next destination, pan at the next destination),
/// the value is the low 13 bits sign-extended from bit 12; a
/// destination base at or above `0x5e` stores nothing),
/// DIGIFACE-USB-PROTOCOL-SPEC §9 (Hm addresses above `0x6fff`:
/// source is address bits 4..11, destination is address bits
/// 0..3 above value bits 12..15, value bit 11 selects the half,
/// the value is the low 11 bits sign-extended from bit 10).
fn decode_matrix_word(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    address: u16,
    value: u16,
    input_count: usize,
    output_count: usize,
) -> Option<MatrixWord> {
    use crate::profile::DumpDecoder;
    let scaled = |raw: i16, half: MatrixHalf| f32::from(raw)
        * match half {
            MatrixHalf::Level => 0.1,
            MatrixHalf::Pan => 0.01,
        };
    match decoder {
        DumpDecoder::UsbH19 if (0x2000..0x3000).contains(&address) => {
            let destination = ((address >> 6) & 0x3f) as usize;
            if destination >= output_count {
                return Some(MatrixWord::Overflow);
            }
            let half = if value & (1 << 15) != 0 {
                MatrixHalf::Pan
            } else {
                MatrixHalf::Level
            };
            let raw = (value & 0x7fff) | if value & (1 << 14) != 0 { 0x8000 } else { 0 };
            let value = raw as i16;
            Some(MatrixWord::Record(MatrixRecord {
                destination,
                source: (address & 0x3f) as usize,
                half,
                value,
                scaled: scaled(value, half),
            }))
        }
        DumpDecoder::UfxP if address >= 0x4000 => {
            let dest_base = (((address & 0x3f) as usize) << 1) | ((value >> 15) & 1) as usize;
            if dest_base >= 0x5e {
                return Some(MatrixWord::Overflow);
            }
            let row = ((value >> 13) & 3) as usize;
            let half = if row & 1 != 0 {
                MatrixHalf::Pan
            } else {
                MatrixHalf::Level
            };
            let destination = dest_base + (row >> 1);
            let raw = (value & 0x1fff) | if value & (1 << 12) != 0 { 0xf000 } else { 0 };
            let value = raw as i16;
            Some(MatrixWord::Record(MatrixRecord {
                destination,
                source: ((address >> 6) & 0xff) as usize,
                half,
                value,
                scaled: scaled(value, half),
            }))
        }
        DumpDecoder::Hm if address > 0x6fff => {
            let half = if value & (1 << 11) != 0 {
                MatrixHalf::Pan
            } else {
                MatrixHalf::Level
            };
            let destination =
                (((address & 0xf) as usize) << 4) | ((value >> 12) & 0xf) as usize;
            let raw = (value & 0x7ff) | if value & (1 << 10) != 0 { 0xf800 } else { 0 };
            let value = raw as i16;
            Some(MatrixWord::Record(MatrixRecord {
                destination,
                source: ((address >> 4) & 0xff) as usize,
                half,
                value,
                scaled: scaled(value, half),
            }))
        }
        // UcxUfx products 4 and `0x0a`: matrix coefficient
        // words at `0x4000` and above, and tenths/pan record
        // words at output blocks. The coefficient element is
        // `((family + 2 * destination) * 0x20 + source) |
        // 0x4000`; family 1 is a playback source. The value is
        // 15-bit signed with bit 15 selecting the coarse
        // scale: at the coarse scale the argument is the
        // signed value shifted left by 3, otherwise the signed
        // value; the level in dB is 20 * log10(argument /
        // 32768), or the off level at an argument of zero or
        // below. Laws: FIREFFACE-802 §7, FIREFFACE-UFX §6
        // (host setter and transport decode).
        DumpDecoder::UcxUfx if matches!(product, 4 | 0x0a) && address >= 0x4000 => {
            let total = (address & 0x3fff) as usize;
            let k = total >> 5;
            let destination = k >> 1;
            if destination >= output_count {
                return Some(MatrixWord::Overflow);
            }
            let source = if k & 1 == 1 {
                input_count + (total & 31)
            } else {
                total & 31
            };
            let raw = (value & 0x7fff) | if value & (1 << 14) != 0 { 0x8000 } else { 0 };
            let raw15 = i32::from(raw as i16);
            let argument = if value & (1 << 15) != 0 { raw15 << 3 } else { raw15 };
            let scaled = if argument <= 0 {
                -65.0
            } else {
                20.0 * (argument as f32 / 32768.0).log10()
            };
            Some(MatrixWord::Record(MatrixRecord {
                destination,
                source,
                half: MatrixHalf::Level,
                value: raw as i16,
                scaled,
            }))
        }
        // Tenths/pan record words: output block, register
        // `0xe0 + source`. Value bit 3 selects the pan half;
        // the value is the signed word shifted right by 4
        // (tenths of a dB for the level half, pan units for
        // the pan half).
        DumpDecoder::UcxUfx if matches!(product, 4 | 0x0a) && address < 0x4000 => {
            let block = (address >> 8) as usize;
            let register = address & 0xff;
            if register < 0xe0 || block < input_count {
                return None;
            }
            let destination = block - input_count;
            if destination >= output_count {
                return Some(MatrixWord::Overflow);
            }
            let source = (register - 0xe0) as usize;
            if source >= input_count {
                return None;
            }
            let half = if value & 8 != 0 {
                MatrixHalf::Pan
            } else {
                MatrixHalf::Level
            };
            let raw = (value as i16) >> 4;
            Some(MatrixWord::Record(MatrixRecord {
                destination,
                source,
                half,
                value: raw,
                scaled: scaled(raw, half),
            }))
        }
        _ => None,
    }
}

/// Collect matrix records from ordered `(address, value)`
/// entries. The last word for one (destination, source, half)
/// wins within its kind. On the UcxUfx class a tenths/pan
/// record (address below `0x4000`) is preferred over a
/// coefficient record for the same cell: the tenths level is
/// the host's own fader value, while the coefficient is its
/// derived linear form, so a tenths record overwrites a
/// coefficient record regardless of stream order. Overflow in
/// either pass sets the overflow flag.
fn collect_matrix_records(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    entries: &[(u16, u16)],
    input_count: usize,
    output_count: usize,
) -> (Vec<MatrixRecord>, bool) {
    let mut cells: std::collections::BTreeMap<(usize, usize, MatrixHalf), MatrixRecord> =
        std::collections::BTreeMap::new();
    let mut overflow = false;
    for preferred_pass in [false, true] {
        for &(address, value) in entries {
            let preferred = decoder == crate::profile::DumpDecoder::UcxUfx && address < 0x4000;
            if preferred != preferred_pass {
                continue;
            }
            match decode_matrix_word(decoder, product, address, value, input_count, output_count) {
                Some(MatrixWord::Record(record)) => {
                    cells.insert(
                        (record.destination, record.source, record.half),
                        record,
                    );
                }
                Some(MatrixWord::Overflow) => overflow = true,
                None => {}
            }
        }
    }
    (cells.into_values().collect(), overflow)
}

/// Collect matrix records from a packed stream in stream order.
/// This replay is load-bearing: level and pan words for one
/// cell share an address and differ only in value bits, so the
/// address→value map has already collapsed them.
fn decode_matrix_stream(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    stream: &[u32],
    input_count: usize,
    output_count: usize,
) -> (Vec<MatrixRecord>, bool) {
    let entries: Vec<(u16, u16)> = stream
        .iter()
        .filter_map(|&word| unpack_packed_word(word))
        .collect();
    collect_matrix_records(decoder, product, &entries, input_count, output_count)
}

/// Collect matrix records from an address→value map capture.
/// Each map entry yields at most one record; cells that shared
/// an address in the stream have already collapsed upstream.
fn decode_matrix_words(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    words: &HashMap<u16, u16>,
    input_count: usize,
    output_count: usize,
) -> (Vec<MatrixRecord>, bool) {
    let mut addresses: Vec<u16> = words.keys().copied().collect();
    addresses.sort_unstable();
    let entries: Vec<(u16, u16)> = addresses
        .iter()
        .map(|&address| (address, words[&address]))
        .collect();
    collect_matrix_records(decoder, product, &entries, input_count, output_count)
}

/// The channel family of one UCX-class word. The packed classes
/// carry one unified channel index, so their family comes from
/// the element ranges; the UCX class addresses inputs and
/// outputs in separate block ranges that overlap as indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChannelFamily {
    Input,
    Output,
}

/// One word's group, element and register under its class's receive
/// law. Laws: FIREFFACE-UCX-PROTOCOL-SPEC appendix A (UcxUfx),
/// UCX II §9 (UsbH19), UFX II §9 (UfxP), DIGIFACE-USB §9 (Hm).
fn classify(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    input_count: usize,
    output_count: usize,
    address: u16,
) -> (DumpGroup, Option<u32>, Option<u16>, Option<ChannelFamily>) {
    use crate::profile::DumpDecoder;
    match decoder {
        DumpDecoder::UcxUfx => {
            let block = address >> 8;
            let register = address & 0xff;
            // Products 4 and `0x0a` carry sequential blocks
            // (inputs, then outputs) and matrix coefficient
            // words at `0x4000` and above; product 6 carries
            // the pair-table blocks below.
            let sequential = matches!(product, 4 | 0x0a);
            if sequential && address >= 0x4000 {
                (DumpGroup::Matrix, None, None, None)
            } else if (0x3f10..=0x3f2d).contains(&address) || (0x3f50..=0x3f6d).contains(&address) {
                (
                    DumpGroup::BytePair,
                    None,
                    Some(address - 0x3f00),
                    None,
                )
            } else if (0x3f32..=0x3f42).contains(&address) {
                (
                    DumpGroup::Recording,
                    None,
                    Some(address - 0x3f32),
                    None,
                )
            } else if address >= 0x3f00 {
                (
                    DumpGroup::Global,
                    None,
                    Some(address - 0x3f00),
                    None,
                )
            } else if address >= 0x3c00 {
                // The settings register is the full address.
                (DumpGroup::Settings, None, Some(address), None)
            } else if sequential && (block as usize) < input_count + output_count {
                // Sequential blocks: the block is the unified
                // channel element. An output block word at a
                // stand-alone record register (`0xa0`/`0xc0`/
                // `0xe0` families) is an input-mix record.
                let element = u32::from(block);
                if (block as usize) >= input_count
                    && matches!(register & 0xe0, 0xa0 | 0xc0 | 0xe0)
                {
                    (
                        DumpGroup::InputMix,
                        Some(element),
                        Some(register),
                        None,
                    )
                } else if (block as usize) < input_count {
                    (
                        DumpGroup::Channel,
                        Some(element),
                        Some(register),
                        Some(ChannelFamily::Input),
                    )
                } else {
                    (
                        DumpGroup::Channel,
                        Some(element),
                        Some(register),
                        Some(ChannelFamily::Output),
                    )
                }
            } else if block <= 0x11 {
                (
                    DumpGroup::Channel,
                    Some(u32::from(block)),
                    Some(register),
                    Some(ChannelFamily::Input),
                )
            } else if (0x12..=0x23).contains(&block) {
                let pair = OUTPUT_BLOCKS
                    .iter()
                    .position(|&base| base == block & !1)
                    .expect("output block pair");
                let element = (pair * 2 + usize::from(block & 1)) as u32;
                if matches!(register & 0xe0, 0xa0 | 0xc0 | 0xe0) {
                    (
                        DumpGroup::InputMix,
                        Some(element),
                        Some(register),
                        None,
                    )
                } else {
                    (
                        DumpGroup::Channel,
                        Some(element),
                        Some(register),
                        Some(ChannelFamily::Output),
                    )
                }
            } else {
                (DumpGroup::Other, None, None, None)
            }
        }
        DumpDecoder::UsbH19 => {
            if address < 0x2000 {
                // Channel in stream bits 22..28, register in bits
                // 16..21 of the stream word.
                (
                    DumpGroup::Channel,
                    Some(u32::from((address >> 6) & 0x7f)),
                    Some(address & 0x3f),
                    None,
                )
            } else if address < 0x3000 {
                (DumpGroup::Matrix, None, None, None)
            } else if address < 0x3080 {
                (
                    DumpGroup::Settings,
                    None,
                    Some(address - 0x3000),
                    None,
                )
            } else if address <= 0x317f {
                (DumpGroup::Global, None, Some(address - 0x3080), None)
            } else if address <= 0x3281 {
                (
                    DumpGroup::BytePair,
                    None,
                    Some(address - 0x3180),
                    None,
                )
            } else if address < 0x3380 {
                (DumpGroup::Other, None, None, None)
            } else if address <= 0x3481 {
                (
                    DumpGroup::BytePair,
                    None,
                    Some(address - 0x3380),
                    None,
                )
            } else if address < 0x3580 {
                // `0x3482..0x357f` has no receiver branch.
                (DumpGroup::Other, None, None, None)
            } else if address <= 0x35cf {
                (
                    DumpGroup::Recording,
                    None,
                    Some(address - 0x3580),
                    None,
                )
            } else if address <= 0x384f {
                let rel = address - 0x35d0;
                (
                    DumpGroup::OutputDsp,
                    Some(u32::from(rel / 0x20)),
                    Some(rel % 0x20),
                    None,
                )
            } else {
                (DumpGroup::Other, None, None, None)
            }
        }
        DumpDecoder::UfxP => {
            if address < 0x3000 {
                (
                    DumpGroup::Channel,
                    Some(u32::from(address / 0x30)),
                    Some(address % 0x30),
                    None,
                )
            } else if (0x3000..=0x309f).contains(&address) {
                (
                    DumpGroup::Settings,
                    None,
                    Some(address - 0x3000),
                    None,
                )
            } else if (0x3200..=0x3207).contains(&address) {
                (DumpGroup::Global, None, Some(address - 0x3200), None)
            } else if (0x3264..=0x332b).contains(&address) {
                (DumpGroup::BytePair, None, Some(address - 0x3264), None)
            } else if (0x332c..=0x33f3).contains(&address) {
                (DumpGroup::BytePair, None, Some(address - 0x332c), None)
            } else if (0x33f4..=0x3425).contains(&address) {
                (
                    DumpGroup::Recording,
                    None,
                    Some(address - 0x33f4),
                    None,
                )
            } else if (0x3426..=0x3fe5).contains(&address) {
                let rel = address - 0x3426;
                (
                    DumpGroup::OutputDsp,
                    Some(u32::from(rel / 0x20)),
                    Some(rel % 0x20),
                    None,
                )
            } else if address >= 0x4000 {
                (DumpGroup::Matrix, None, None, None)
            } else {
                (DumpGroup::Other, None, None, None)
            }
        }
        DumpDecoder::Hm => {
            if address < 0x3b60 {
                (
                    DumpGroup::Channel,
                    Some(u32::from(address / 0x26)),
                    Some(address % 0x26),
                    None,
                )
            } else if address <= 0x3cb5 {
                (
                    DumpGroup::Settings,
                    Some(u32::from(address / 0x26)),
                    Some(address - 0x3b60),
                    None,
                )
            } else if address <= 0x3cdb {
                (
                    DumpGroup::Global,
                    Some(u32::from(address / 0x26)),
                    Some(address - 0x3cb6),
                    None,
                )
            } else if (410 * 0x26..422 * 0x26).contains(&u32::from(address)) {
                (
                    DumpGroup::BytePair,
                    Some(u32::from(address / 0x26)),
                    Some(address % 0x26),
                    None,
                )
            } else if address > 0x6fff {
                (DumpGroup::Matrix, None, None, None)
            } else if (0x4000..0x4000 + 0x1bd8).contains(&address) {
                let rel = address - 0x4000;
                (
                    DumpGroup::OutputDsp,
                    Some(u32::from(rel / 0x24)),
                    Some(rel % 0x24),
                    None,
                )
            } else {
                (DumpGroup::Other, None, None, None)
            }
        }
        // The Df class states no startup dump, so no address
        // classifies into a stored-state group.
        DumpDecoder::Df => (DumpGroup::Other, None, None, None),
    }
}

/// Layer 3: the field meaning and stored value of one word.
///
/// The packed classes carry one unified channel index: an
/// element below the input count is an input word, an element
/// from the input count to the input plus output counts is an
/// output word, and beyond them no family applies. The UCX
/// class carries its family from its block ranges. The scan
/// runs in ascending field order and the first matching field
/// wins. The stored value is the signed word divided by the
/// descriptor factor, except field 0, which stores its signed
/// word verbatim. Laws: FIREFFACE-UCX-PROTOCOL-SPEC appendix A
/// receive descriptors (UcxUfx), UCX II section 9 (UsbH19),
/// UFX II section 9 (UfxP), DIGIFACE-USB section 9 (Hm). The
/// A first-matched input field with runtime flag bit 0 set
/// carries no word at or above its class's element threshold
/// (see [`super::descriptors::flag_bit0_threshold`]); the check
/// runs on the first-matched field before every receive remap.
#[allow(clippy::too_many_arguments)]
fn label_word(
    decoder: crate::profile::DumpDecoder,
    product: u32,
    input_count: usize,
    output_count: usize,
    descriptors: &super::descriptors::DescriptorSet,
    address: u16,
    value: u16,
    group: DumpGroup,
    element: Option<u32>,
    register: Option<u16>,
    family: Option<ChannelFamily>,
) -> (Option<FieldLabel>, Option<f32>) {
    use crate::profile::DumpDecoder;
    let signed = f32::from(value as i16);
    let first_match = |rows: &[super::descriptors::DescriptorEntry],
                       key: u16,
                       bound: u16|
     -> Option<super::descriptors::DescriptorEntry> {
        rows.iter()
            .filter(|entry| entry.register == key && entry.field < bound)
            .min_by_key(|entry| entry.field)
            .copied()
    };
    let scaled = |entry: &super::descriptors::DescriptorEntry| {
        if entry.field == 0 {
            signed
        } else {
            signed / entry.factor
        }
    };
    match group {
        DumpGroup::Channel => {
            let (Some(element), Some(register)) = (element, register) else {
                return (None, None);
            };
            let element = element as usize;
            let is_input = match family {
                Some(ChannelFamily::Input) => true,
                Some(ChannelFamily::Output) => false,
                None => element < input_count,
            };
            let is_output = match family {
                Some(ChannelFamily::Output) => true,
                Some(ChannelFamily::Input) => false,
                None => !is_input && element < input_count + output_count,
            };
            if is_input {
                let Some(entry) = first_match(&descriptors.input, register, 0x33) else {
                    return (None, None);
                };
                if super::descriptors::FLAG_BIT0_FIELDS.contains(&entry.field)
                    && element
                        >= super::descriptors::flag_bit0_threshold(decoder, product)
                {
                    return (None, None);
                }
                let mut field = entry.field;
                match decoder {
                    DumpDecoder::UsbH19 if field == 4 && element < 2 => {
                        if matches!(product, 0x24 | 0x25) {
                            field = 0x0d;
                        } else if product == 0x2b {
                            field = 0x14;
                        }
                    }
                    DumpDecoder::UfxP if entry.field == 4 && element >= 8 => {
                        field = 0x0d;
                    }
                    DumpDecoder::UcxUfx if entry.field == 4 => {
                        if product == 0x0a && element > 7 {
                            return (None, None);
                        }
                        field = match product {
                            6 if element < 4 => 5,
                            0x0a if element <= 7 => 5,
                            4 if (8..=11).contains(&element) => 5,
                            _ => 4,
                        };
                    }
                    DumpDecoder::UcxUfx if entry.field == 13 => {
                        field = match product {
                            6 if (2..=3).contains(&element) => 4,
                            0x0a if element <= 7 => 4,
                            _ => 13,
                        };
                    }
                    _ => {}
                }
                // A retargeted field carries its own factor.
                let factor = descriptors
                    .input
                    .iter()
                    .find(|row| row.field == field)
                    .map(|row| row.factor)
                    .unwrap_or(entry.factor);
                let value_scaled = if field == 0 {
                    signed
                } else {
                    signed / factor
                };
                (Some(FieldLabel::Field(field)), Some(value_scaled))
            } else if is_output {
                // The UsbH19 receiver handles output registers 0
                // and 1 before its output scan; every other class
                // scans first and applies them only on no match.
                if matches!(decoder, DumpDecoder::UsbH19) {
                    match register {
                        0 => return (Some(FieldLabel::OutputVolume), Some(signed * 0.1)),
                        1 => return (Some(FieldLabel::OutputBalance), Some(signed * 0.01)),
                        _ => {}
                    }
                }
                if let Some(entry) = first_match(&descriptors.output, register, 0x35) {
                    return (Some(FieldLabel::Field(entry.field)), Some(scaled(&entry)));
                }
                match register {
                    0 => (Some(FieldLabel::OutputVolume), Some(signed * 0.1)),
                    1 => (Some(FieldLabel::OutputBalance), Some(signed * 0.01)),
                    _ => (None, None),
                }
            } else {
                (None, None)
            }
        }
        DumpGroup::Settings => {
            let Some(register) = register else {
                return (None, None);
            };
            // UsbH19 and UcxUfx settings rows carry the absolute
            // address; the UfxP and Hm rows carry address minus
            // their base.
            let key = match decoder {
                DumpDecoder::UsbH19 | DumpDecoder::UcxUfx => address,
                _ => register,
            };
            let Some(entry) = first_match(&descriptors.settings, key, 0x42) else {
                return (None, None);
            };
            // Settings field 0x1a is received as a float: wire
            // values -1 and 0 store 0.0, values 1 and 2 store
            // 1.0, and every other wire value stores nothing.
            // Laws: UCX II section 9, UFX II section 9,
            // DIGIFACE-USB section 9, UCX appendix A receive
            // specials.
            if entry.field == 0x1a {
                return match value {
                    0 | 0xffff => (Some(FieldLabel::Field(0x1a)), Some(0.0)),
                    1 | 2 => (Some(FieldLabel::Field(0x1a)), Some(1.0)),
                    _ => (None, None),
                };
            }
            (Some(FieldLabel::Field(entry.field)), Some(scaled(&entry)))
        }
        DumpGroup::OutputDsp => {
            let Some(register) = register else {
                return (None, None);
            };
            match first_match(&descriptors.output_dsp, register, u16::MAX) {
                Some(entry) => (Some(FieldLabel::Field(entry.field)), Some(scaled(&entry))),
                None => (None, None),
            }
        }
        _ => (None, None),
    }
}

/// Which comparison groups a decode call includes.
#[derive(Clone, Copy, Debug)]
pub struct CompareOptions {
    /// Compare the reverb and echo settings.  The GUI scene carries them;
    /// the typed TCS-state document does not yet.
    pub effects: bool,
    /// Compare the shared line-output and Phones reference group words.
    /// The typed store keeps the per-output leaves; the output write path is
    /// still open.
    pub output_reference: bool,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            effects: true,
            output_reference: true,
        }
    }
}

impl UcxDump {
    pub fn new(words: HashMap<u16, u16>) -> Self {
        Self { words }
    }

    fn input(&self, idx: usize, offset: u16) -> Option<u16> {
        self.words.get(&(((idx as u16) << 8) | offset)).copied()
    }

    fn output(&self, pair: usize, side: usize, offset: u16) -> Option<u16> {
        let block = *OUTPUT_BLOCKS.get(pair)? + side as u16;
        self.words.get(&((block << 8) | offset)).copied()
    }

    fn signed(word: u16) -> i16 {
        word as i16
    }

    fn tenths_db(word: u16) -> f32 {
        Self::signed(word) as f32 / 10.0
    }

    fn db_to_linear(db: f32) -> f32 {
        if db >= 6.0 {
            2.0
        } else if db <= -65.0 {
            0.0
        } else {
            10f32.powf(db / 20.0)
        }
    }

    /// Compare the dump with `scene` and return human-readable differences.
    /// The dump's known fields are also applied to a clone of the scene.
    pub fn differences_into(&self, scene: &mut Scene) -> Vec<String> {
        self.differences_with(scene, CompareOptions::default())
    }

    /// Compare the values the startup dialogs own.
    ///
    /// The effect block is part of the same upload and the typed TCS-state
    /// carries it as monitor fields.
    pub fn startup_differences_into(&self, scene: &mut Scene) -> Vec<String> {
        self.differences_with(
            scene,
            CompareOptions {
                effects: true,
                output_reference: true,
            },
        )
    }

    /// Seed the host-only fields from the dump: the input and output
    /// pair links and the reverb/echo blocks.  These fields take the
    /// unit's value silently under both startup answers and are never
    /// dialog items.  Seeding the comparison base makes the chosen
    /// document carry the unit values, so a TotalControl answer writes
    /// the same values back.
    pub fn seed_host_only(&self, scene: &mut Scene) {
        for pair in 0..9 {
            if let Some(word) = self.input(pair * 2, 0x02) {
                if pair >= scene.settings.input_pair_link.len() {
                    scene.settings.input_pair_link.resize(pair + 1, true);
                }
                scene.settings.input_pair_link[pair] = word != 0;
            }
            if let Some(word) = self
                .words
                .get(&((OUTPUT_BLOCKS[pair] << 8) | 0x04))
                .copied()
            {
                if pair >= scene.settings.output_link.len() {
                    scene.settings.output_link.resize(pair + 1, true);
                }
                scene.settings.output_link[pair] = word != 0;
            }
        }
        if let Some(reverb) = scene.settings.reverb.as_mut() {
            apply_reverb(&self.words, reverb);
        }
        if let Some(echo) = scene.settings.echo.as_mut() {
            apply_echo(&self.words, echo);
        }
        if let Some(word) = self.words.get(&ucx::global::MUTE_ENABLE).copied() {
            scene.settings.output_mute_enable = word != 0;
        }
    }

    fn differences_with(
        &self,
        scene: &mut Scene,
        options: CompareOptions,
    ) -> Vec<String> {
        let mut out = Vec::new();
        if self.words.is_empty() {
            return out;
        }
        // The link state is the precondition for reading a strip.  Compare
        // and apply it before the pair normalisation, then compare only the
        // member the linked read projection serves.  A saved split on a unit
        // that reports a join must not hide the saved odd strip; a saved join
        // on a unit that reports a split must not lose the unit's odd values.
        // Input stereo/mono link (`0xNN02`).  The dump carries one word per
        // input channel; both channels of a pair agree.  The link is
        // seed-only: the unit's link state is taken silently (the base
        // is seeded in `UcxComparison::build`), never a dialog item.
        let mut link_changes = Vec::new();
        for pair in 0..9 {
            let Some(word) = self.input(pair * 2, 0x02) else {
                continue;
            };
            let linked = word != 0;
            let current = scene
                .settings
                .input_pair_link
                .get(pair)
                .copied()
                .unwrap_or(true);
            if current != linked {
                link_changes.push((pair, linked));
            }
        }
        for (pair, linked) in link_changes {
            if pair >= scene.settings.input_pair_link.len() {
                scene
                    .settings
                    .input_pair_link
                    .resize(pair + 1, true);
            }
            scene.settings.input_pair_link[pair] = linked;
        }

        // Output link (`0xNN04`).  Both sides of the pair carry the word;
        // the left side is the comparison source.  Seed-only, like the
        // input links above.
        let mut output_link_changes = Vec::new();
        for pair in 0..9 {
            let Some(word) = self
                .words
                .get(&((OUTPUT_BLOCKS[pair] << 8) | 0x04))
                .copied()
            else {
                continue;
            };
            let linked = word != 0;
            let current = scene
                .settings
                .output_link
                .get(pair)
                .copied()
                .unwrap_or(true);
            if current != linked {
                output_link_changes.push((pair, linked));
            }
        }
        for (pair, linked) in output_link_changes {
            if pair >= scene.settings.output_link.len() {
                scene.settings.output_link.resize(pair + 1, true);
            }
            scene.settings.output_link[pair] = linked;
        }

        // Compare against the same pair-normalised model that the apply
        // path writes, using the link state the unit just established.
        scene.normalize_linked_pairs();
        let input_links: Vec<bool> = (0..scene.inputs.len().min(18))
            .map(|idx| {
                scene
                    .settings
                    .input_pair_link
                    .get(idx / 2)
                    .copied()
                    .unwrap_or(true)
            })
            .collect();
        let output_links: Vec<bool> = (0..9)
            .map(|pair| {
                scene
                    .settings
                    .output_link
                    .get(pair)
                    .copied()
                    .unwrap_or(true)
            })
            .collect();

        for (idx, input) in scene.inputs.iter_mut().enumerate().take(18) {
            let hidden = input_links.get(idx).copied().unwrap_or(true) && idx % 2 == 1;
            if idx < 4 {
                if let Some(word) = self.input(idx, 0x07) {
                    // One decoder for wire word 0xNN07: the dump, the live
                    // state stream and the readable-state projection all
                    // round to the device step (1 dB on AN1/2, 0.5 dB on
                    // AN3/4).  Truncating here reported a half-step gain
                    // the unit does not hold.
                    let addr = ((idx as u16) << 8) | 0x07;
                    let gain = super::device::Fireface::ucx_gain_from_state(addr, word)
                        .map(|(_, gain)| gain)
                        .unwrap_or(0);
                    if input.gain != Some(gain) {
                        let old = input
                            .gain
                            .map(|g| format!("{g}"))
                            .unwrap_or_else(|| "-".into());
                        out.push(format!(
                            "AN{} gain: device {gain}, TotalControl {old}",
                            idx + 1
                        ));
                        input.gain = Some(gain);
                    }
                }
            }
            if !hidden {
                if let Some(word) = self.input(idx, 0x08) {
                    if idx < 2 {
                        let phantom = word & 1 != 0;
                        if input.phantom != phantom {
                            out.push(format!(
                                "AN{} 48 V: device {phantom}, TotalControl {}",
                                idx + 1,
                                input.phantom
                            ));
                            input.phantom = phantom;
                        }
                    } else if (2..4).contains(&idx) {
                        if let Some(level) = InputLevel::from_code(word) {
                            if input.level != Some(level) {
                                out.push(format!(
                                    "AN{} Level: device {:?}, TotalControl {:?}",
                                    idx + 1,
                                    level,
                                    input.level
                                ));
                                input.level = Some(level);
                                input.ref_level = level.code();
                            }
                        }
                    }
                }
                if let Some(word) = self.input(idx, 0x09) {
                    let on = word != 0;
                    if input.instrument != on {
                        out.push(format!(
                            "AN{} Inst: device {on}, TotalControl {}",
                            idx + 1,
                            input.instrument
                        ));
                        input.instrument = on;
                    }
                }
                if let Some(word) = self.input(idx, 0x0a) {
                    let on = word != 0;
                    if input.autoset != on {
                        out.push(format!(
                            "AN{} AutoSet: device {on}, TotalControl {}",
                            idx + 1,
                            input.autoset
                        ));
                        input.autoset = on;
                    }
                }
                if let Some(word) = self.input(idx, 0x00) {
                    let mute = word != 0;
                    if input.mute != mute {
                        out.push(format!(
                            "AN{} mute: device {mute}, TotalControl {}",
                            idx + 1,
                            input.mute
                        ));
                        input.mute = mute;
                    }
                }
                if let Some(word) = self.input(idx, 0x03) {
                    let on = word != 0;
                    if input.record != on {
                        out.push(format!(
                            "AN{} record: device {on}, TotalControl {}",
                            idx + 1,
                            input.record
                        ));
                        input.record = on;
                    }
                }
                if let Some(word) = self.input(idx, 0x01) {
                    let db = Self::tenths_db(word);
                    // The device reports an off FX send at -65 dB.  The host
                    // stores the off sentinel at -300 dB.  Both mean off.
                    let both_off = input.fx_send_db <= -65.0 && db <= -65.0;
                    if !both_off && (input.fx_send_db - db).abs() > TENTHS_TOLERANCE {
                        out.push(format!(
                            "AN{} FX send: device {db:.1} dB, TotalControl {:.1} dB",
                            idx + 1,
                            input.fx_send_db
                        ));
                        input.fx_send_db = db;
                    }
                }
            }
            if let Some(word) = self.input(idx, 0x06) {
                let phase = word != 0;
                if input.phase != phase {
                    out.push(format!(
                        "AN{} phase: device {phase}, TotalControl {}",
                        idx + 1,
                        input.phase
                    ));
                    input.phase = phase;
                }
            }
            if !hidden {
                if let Some(word) = self.input(idx, 0x05) {
                    let ms = word != 0;
                    if input.ms_proc != ms {
                        out.push(format!(
                            "AN{} MS: device {ms}, TotalControl {}",
                            idx + 1,
                            input.ms_proc
                        ));
                        input.ms_proc = ms;
                    }
                }
                if let Some(eq) = input.eq.as_mut() {
                    apply_eq(&|off| self.input(idx, off), &format!("AN{}", idx + 1), eq, &mut out);
                }
                if let Some(dyn_) = input.dynamics.as_mut() {
                    apply_dynamics(&|off| self.input(idx, off), &format!("AN{}", idx + 1), dyn_, &mut out);
                }

            }
        }

        // The even member's `phase_r` readout mirrors the odd member's
        // own phase field seeded above.
        for pair in 0..scene.inputs.len() / 2 {
            let right_phase = scene.inputs[pair * 2 + 1].phase;
            scene.inputs[pair * 2].phase_r = right_phase;
        }

        // Input reference group 5-8 (`0x0407`..`0x0707`).  One code drives
        // inputs 4..7; the per-channel leaves are its projection.
        if let Some(word) = self.words.get(&0x0407).copied() {
            if word != scene.settings.line_in_ref_58 {
                out.push(format!(
                    "AN5-8 reference: device {}, TotalControl {}",
                    input_reference_label(word),
                    input_reference_label(scene.settings.line_in_ref_58)
                ));
                scene.settings.line_in_ref_58 = word;
                for idx in 4..8 {
                    if let Some(input) = scene.inputs.get_mut(idx) {
                        input.ref_level = word;
                        input.level = InputLevel::from_code(word);
                    }
                }
            }
        }

        // Output reference (`0xNN08`).  The Phones pair has its own code;
        // the three line-output pairs share one group code, so they produce
        // one difference item and one applied value.
        if options.output_reference {
        if let Some(word) = self
            .words
            .get(&((OUTPUT_BLOCKS[0] << 8) | 0x08))
            .copied()
        {
            if word != scene.settings.phones_ref {
                out.push(format!(
                    "Phones reference: device {}, TotalControl {}",
                    output_reference_label(word),
                    output_reference_label(scene.settings.phones_ref)
                ));
                scene.settings.phones_ref = word;
                for idx in 0..2 {
                    if let Some(output) = scene.outputs.get_mut(idx) {
                        output.ref_level = word as u8;
                    }
                }
            }
        }
        let mut line_reference = None;
        for pair in 1..=3 {
            if let Some(word) = self
                .words
                .get(&((OUTPUT_BLOCKS[pair] << 8) | 0x08))
                .copied()
            {
                if word != scene.settings.line_out_ref {
                    line_reference = Some(word);
                }
            }
        }
        if let Some(word) = line_reference {
            out.push(format!(
                "Line outputs reference: device {}, TotalControl {}",
                output_reference_label(word),
                output_reference_label(scene.settings.line_out_ref)
            ));
            scene.settings.line_out_ref = word;
            // One group code drives AN 1/2, AN 3/4 and AN 5/6 together.
            for idx in 2..8 {
                if let Some(output) = scene.outputs.get_mut(idx) {
                    output.ref_level = word as u8;
                }
            }
        }
        }

        for pair in 0..9 {
            for side in 0..2 {
                let idx = pair * 2 + side;
                let Some(output) = scene.outputs.get_mut(idx) else {
                    continue;
                };
                let hidden =
                    output_links.get(pair).copied().unwrap_or(true) && side == 1;
                if !hidden {
                    if let Some(word) = self.output(pair, side, 0x00) {
                        let db = Self::tenths_db(word);
                        let volume = Self::db_to_linear(db);
                        // Compare in dB with the cell tolerance: a linear
                        // threshold is finer than one device step at high
                        // levels and coarser at low levels.
                        if (linear_db(output.volume) - db).abs() > TENTHS_TOLERANCE {
                            out.push(format!(
                                "output {idx} volume: device {db:.1} dB, TotalControl {:.1} dB",
                                linear_db(output.volume)
                            ));
                            output.volume = volume;
                        }
                    }
                    if let Some(word) = self.output(pair, side, 0x01) {
                        let balance = Self::signed(word).clamp(-100, 100) as i8;
                        if output.balance != balance {
                            out.push(format!(
                                "output {idx} balance: device {balance}, TotalControl {}",
                                output.balance
                            ));
                            output.balance = balance;
                        }
                    }
                    if let Some(word) = self.output(pair, side, 0x02) {
                        // Bit 0 is mute; bit 1 marks this pair as Main Out.
                        let mute = word & 1 != 0;
                        if output.mute != mute {
                            out.push(format!(
                                "output {idx} mute: device {mute}, TotalControl {}",
                                output.mute
                            ));
                            output.mute = mute;
                        }
                    }
                    if let Some(word) = self.output(pair, side, 0x03) {
                        let db = Self::tenths_db(word);
                        if (output.fx_return_db - db).abs() > TENTHS_TOLERANCE {
                            out.push(format!(
                                "output {idx} FX return: device {db:.1} dB, TotalControl {:.1} dB",
                                output.fx_return_db
                            ));
                            output.fx_return_db = db;
                        }
                    }
                }
                if let Some(word) = self.output(pair, side, 0x07) {
                    let phase = word != 0;
                    if side == 0 {
                        if output.phase_l != phase {
                            out.push(format!(
                                "output {idx} phase L: device {phase}, TotalControl {}",
                                output.phase_l
                            ));
                            output.phase_l = phase;
                        }
                    } else if output.phase_r != phase {
                        out.push(format!(
                            "output {idx} phase R: device {phase}, TotalControl {}",
                            output.phase_r
                        ));
                        output.phase_r = phase;
                    }
                }
                if !hidden {
                    let label = format!("output {idx}");
                    if let Some(eq) = output.eq.as_mut() {
                        apply_eq(&|off| self.output(pair, side, off), &label, eq, &mut out);
                    }
                    if let Some(dyn_) = output.dynamics.as_mut() {
                        apply_dynamics(&|off| self.output(pair, side, off), &label, dyn_, &mut out);
                    }
                }
            }
        }

        if options.effects {
            if let Some(reverb) = scene.settings.reverb.as_mut() {
                apply_reverb(&self.words, reverb);
            }
            if let Some(echo) = scene.settings.echo.as_mut() {
                apply_echo(&self.words, echo);
            }
        }

        // Control Room. The Main Out and Speaker B assignments, the
        // Speaker B switch, Dim and the output-mute enable are host-owned
        // runtime state. The upload carries only their resulting words,
        // and TotalMix FX preserves the host monitor state across an
        // upload instead of resolving it from the unit. None of them is
        // a startup difference here: the chosen document's monitor state
        // is written by the load, and the live Speaker B switch is seeded
        // from the unit at capture. The output-mute enable is a
        // persisted leaf seeded from the unit at capture and written
        // back by the load; it is never a dialog item.
        //
        // Mono (`0x3f9e`) is not read here: the host Mono leaf keeps
        // its document value under both answers, and the live switch
        // is seeded from the unit at capture.
        out
    }

    /// The stored input-mix record for one hardware input into one output
    /// pair.  `pair` is the internal output pair (0 = Phones, 1 = AN 1/2).
    /// The dump carries one block per output pair; the record is the two
    /// words `level, pan` at the addresses listed in the UCX protocol
    /// specification, appendix A.
    pub fn input_mix_record(&self, pair: usize, input: usize) -> Option<(u16, u16)> {
        // The record address law lives in the protocol module so the
        // writer and this reader cannot drift apart.
        let level_reg = ucx::input_mix_record_reg(pair, input)?;
        let level = self.words.get(&level_reg)?;
        let pan = self.words.get(&(level_reg + 1))?;
        Some((*level, *pan))
    }

    /// Every stored input-mix record as `(input, pair, level_tenths, pan)`.
    ///
    /// `pair` is the internal output pair.  A missing record is omitted.
    pub fn stored_input_mix(&self) -> Vec<(usize, usize, i16, i8)> {
        let mut out = Vec::new();
        for pair in 0..9 {
            for input in 0..18 {
                if let Some((level, pan)) = self.input_mix_record(pair, input) {
                    out.push((
                        input,
                        pair,
                        (level as i16) >> 4,
                        (pan as i16).clamp(-100, 100) as i8,
                    ));
                }
            }
        }
        out
    }

    pub fn apply_to_scene(&self, scene: &mut Scene) -> Vec<String> {
        self.differences_into(scene)
    }
}

/// The label of one UCX input reference code.  Inputs 5-8 share the same
/// three codes as inputs 3/4.
fn input_reference_label(code: u16) -> String {
    InputLevel::from_code(code)
        .map(|level| level.label().to_string())
        .unwrap_or_else(|| format!("code {code}"))
}

/// The label of one UCX output reference code.  Line outputs and Phones use
/// the same three codes: 0 -10 dBV, 1 +4 dBu, 2 Hi Gain.
fn output_reference_label(code: u16) -> String {
    match code {
        0 => "-10 dBV".into(),
        1 => "+4 dBu".into(),
        2 => "Hi Gain".into(),
        _ => format!("code {code}"),
    }
}

/// The GUI's output-pair label, in TotalControl's Phones-first pair order.
pub fn output_pair_label(pair: usize) -> &'static str {
    match pair {
        0 => "Phones 7/8",
        1 => "AN 1/2",
        2 => "AN 3/4",
        3 => "AN 5/6",
        4 => "SPDIF",
        5 => "AS 1/2",
        6 => "ADAT 3/4",
        7 => "ADAT 5/6",
        8 => "ADAT 7/8",
        _ => "output pair",
    }
}

fn apply_eq(
    word: &dyn Fn(u16) -> Option<u16>,
    label: &str,
    eq: &mut InputEq,
    out: &mut Vec<String>,
) {
    if let Some(w) = word(0x20) {
        let on = w != 0;
        if eq.low_cut_enabled != on {
            out.push(format!("{label} low cut: device {on}, TotalControl {}", eq.low_cut_enabled));
            eq.low_cut_enabled = on;
        }
    }
    {
        if let Some(w) = word(0x21) {
            if eq.low_cut_freq_hz != w {
                out.push(format!(
                    "{label} low cut frequency: device {w} Hz, TotalControl {} Hz",
                    eq.low_cut_freq_hz
                ));
                eq.low_cut_freq_hz = w;
            }
        }
        if let Some(w) = word(0x22) {
            let slope = match w {
                0 => 6,
                1 => 12,
                2 => 18,
                3 => 24,
                _ => 6,
            };
            if eq.low_cut_slope_db_oct != slope {
                out.push(format!(
                    "{label} low cut slope: device {slope} dB/oct, TotalControl {} dB/oct",
                    eq.low_cut_slope_db_oct
                ));
                eq.low_cut_slope_db_oct = slope;
            }
        }
    }
    if let Some(w) = word(0x40) {
        let on = w != 0;
        if eq.enabled != on {
            out.push(format!("{label} EQ: device {on}, TotalControl {}", eq.enabled));
            eq.enabled = on;
        }
    }
    for band in 0..3 {
        let (type_off, gain_off, freq_off, q_off) = match band {
            0 => (0x41, 0x42, 0x43, 0x44),
            1 => (0x40, 0x45, 0x46, 0x47),
            _ => (0x48, 0x49, 0x4a, 0x4b),
        };
        // Read the gain first: an Off band is the host's bypass and the unit
        // encodes it as Bell at 0 dB, so the type comparison needs the
        // device gain.
        if let Some(w) = word(gain_off) {
            let db = (w as i16) as f32 / 10.0;
            if (eq.bands[band].gain_db - db).abs() > TENTHS_TOLERANCE {
                out.push(format!(
                    "{label} EQ band {} gain: device {db:.1} dB, TotalControl {:.1} dB",
                    band + 1,
                    eq.bands[band].gain_db
                ));
                eq.bands[band].gain_db = db;
            }
        }
        if band != 1 {
            if let Some(w) = word(type_off) {
                let kind = match (band, w) {
                    (0, 1) => EqBandType::LowShelf,
                    (2, 1) => EqBandType::HighShelf,
                    (2, 2) => EqBandType::LowPass,
                    _ => EqBandType::Bell,
                };
                let off_is_bell = eq.bands[band].band_type == EqBandType::Off
                    && kind == EqBandType::Bell
                    && eq.bands[band].gain_db.abs() < 0.05;
                if !off_is_bell && eq.bands[band].band_type != kind {
                    out.push(format!(
                        "{label} EQ band {} type: device {:?}, TotalControl {:?}",
                        band + 1,
                        kind,
                        eq.bands[band].band_type
                    ));
                    eq.bands[band].band_type = kind;
                }
            }
        }
        if let Some(w) = word(freq_off) {
            if eq.bands[band].freq_hz != w {
                out.push(format!(
                    "{label} EQ band {} frequency: device {w} Hz, TotalControl {} Hz",
                    band + 1,
                    eq.bands[band].freq_hz
                ));
                eq.bands[band].freq_hz = w;
            }
        }
        if let Some(w) = word(q_off) {
            let q = w as f32 / 10.0;
            if (eq.bands[band].q - q).abs() > TENTHS_TOLERANCE {
                out.push(format!(
                    "{label} EQ band {} Q: device {q:.1}, TotalControl {:.1}",
                    band + 1,
                    eq.bands[band].q
                ));
                eq.bands[band].q = q;
            }
        }
    }
}

fn apply_dynamics(
    word: &dyn Fn(u16) -> Option<u16>,
    label: &str,
    dyn_: &mut Dynamics,
    out: &mut Vec<String>,
) {
    if let Some(w) = word(0x60) {
        let on = w != 0;
        if dyn_.on != on {
            out.push(format!("{label} dynamics: device {on}, TotalControl {}", dyn_.on));
            dyn_.on = on;
        }
    }
    if let Some(w) = word(0x61) {
        let db = (w as i16) as f32 / 10.0;
        if (dyn_.gain_db - db).abs() > TENTHS_TOLERANCE {
            out.push(format!("{label} dynamics gain: device {db:.1} dB, TotalControl {:.1} dB", dyn_.gain_db));
            dyn_.gain_db = db;
        }
    }
    if let Some(w) = word(0x62) {
        // The wire value is raw milliseconds.
        let ms = w;
        if dyn_.attack_ms != ms {
            out.push(format!("{label} dynamics attack: device {ms} ms, TotalControl {} ms", dyn_.attack_ms));
            dyn_.attack_ms = ms;
        }
    }
    if let Some(w) = word(0x63) {
        let ms = w;
        if dyn_.release_ms != ms {
            out.push(format!("{label} dynamics release: device {ms} ms, TotalControl {} ms", dyn_.release_ms));
            dyn_.release_ms = ms;
        }
    }
    if let Some(w) = word(0x64) {
        let db = (w as i16) as f32 / 10.0;
        if (dyn_.comp_threshold_db - db).abs() > TENTHS_TOLERANCE {
            out.push(format!("{label} compressor threshold: device {db:.1} dB, TotalControl {:.1} dB", dyn_.comp_threshold_db));
            dyn_.comp_threshold_db = db;
        }
    }
    if let Some(w) = word(0x65) {
        let ratio = w as f32 / 10.0;
        if (dyn_.comp_ratio - ratio).abs() > TENTHS_TOLERANCE {
            out.push(format!("{label} compressor ratio: device {ratio:.1}, TotalControl {:.1}", dyn_.comp_ratio));
            dyn_.comp_ratio = ratio;
        }
    }
    if let Some(w) = word(0x66) {
        let db = (w as i16) as f32 / 10.0;
        if (dyn_.exp_threshold_db - db).abs() > TENTHS_TOLERANCE {
            out.push(format!("{label} expander threshold: device {db:.1} dB, TotalControl {:.1} dB", dyn_.exp_threshold_db));
            dyn_.exp_threshold_db = db;
        }
    }
    if let Some(w) = word(0x67) {
        let ratio = w as f32 / 10.0;
        if (dyn_.exp_ratio - ratio).abs() > TENTHS_TOLERANCE {
            out.push(format!("{label} expander ratio: device {ratio:.1}, TotalControl {:.1}", dyn_.exp_ratio));
            dyn_.exp_ratio = ratio;
        }
    }
    if let Some(w) = word(0x80) {
        let on = w != 0;
        if dyn_.auto_level != on {
            out.push(format!("{label} AutoLevel: device {on}, TotalControl {}", dyn_.auto_level));
            dyn_.auto_level = on;
        }
    }
    {
        if let Some(w) = word(0x81) {
            let db = w as f32 / 10.0;
            if (dyn_.auto_max_gain_db - db).abs() > TENTHS_TOLERANCE {
                out.push(format!("{label} AutoLevel max gain: device {db:.1} dB, TotalControl {:.1} dB", dyn_.auto_max_gain_db));
                dyn_.auto_max_gain_db = db;
            }
        }
        if let Some(w) = word(0x82) {
            let db = w as f32 / 10.0;
            if (dyn_.auto_headroom_db - db).abs() > TENTHS_TOLERANCE {
                out.push(format!("{label} AutoLevel headroom: device {db:.1} dB, TotalControl {:.1} dB", dyn_.auto_headroom_db));
                dyn_.auto_headroom_db = db;
            }
        }
        if let Some(w) = word(0x83) {
            let rise = w as f32 / 10.0;
            if (dyn_.auto_rise_s - rise).abs() > TENTHS_TOLERANCE {
                out.push(format!("{label} AutoLevel rise: device {rise:.1} s, TotalControl {:.1} s", dyn_.auto_rise_s));
                dyn_.auto_rise_s = rise;
            }
        }
    }
}

fn scaled_u16(scaled: f32) -> u16 {
    scaled.round().max(0.0) as u16
}

fn scaled_u8(scaled: f32) -> u8 {
    scaled.round().clamp(0.0, 255.0) as u8
}

/// Seed one output's RoomEQ slot from its labeled output-DSP
/// fields (`0x35`..`0x54`). Field meanings are the vendor
/// parameter-name table: field `0x35` is the enable, fields
/// `0x37`..`0x51` are the nine bands' frequency, Q and gain in
/// consecutive triples, and fields `0x52`, `0x53` and `0x54`
/// are the type codes of bands 1, 8 and 9. Gains and Q factors
/// arrive scaled by 10 and frequencies in Hz, so the scaled
/// values are already model units. Field `0x36` is the output
/// delay; `apply_packed_records` seeds it into the output's
/// delay slot, not into this block.
fn apply_packed_roomeq(fields: &HashMap<u16, f32>, room: &mut RoomEq) {
    if let Some(&scaled) = fields.get(&0x35) {
        room.enabled = scaled != 0.0;
    }
    let band_fields: [(u16, u16, u16); 9] = [
        (0x37, 0x38, 0x39),
        (0x3a, 0x3b, 0x3c),
        (0x3d, 0x3e, 0x3f),
        (0x40, 0x41, 0x42),
        (0x43, 0x44, 0x45),
        (0x46, 0x47, 0x48),
        (0x49, 0x4a, 0x4b),
        (0x4c, 0x4d, 0x4e),
        (0x4f, 0x50, 0x51),
    ];
    for (band, (freq_field, q_field, gain_field)) in band_fields.into_iter().enumerate() {
        if let Some(&scaled) = fields.get(&freq_field) {
            room.bands[band].freq_hz = scaled_u16(scaled);
        }
        if let Some(&scaled) = fields.get(&q_field) {
            room.bands[band].q = scaled;
        }
        if let Some(&scaled) = fields.get(&gain_field) {
            room.bands[band].gain_db = scaled;
        }
    }
    for (band, type_field) in [(0usize, 0x52u16), (7, 0x53), (8, 0x54)] {
        if let Some(&scaled) = fields.get(&type_field) {
            room.bands[band].type_code = Some(scaled.round() as i32);
        }
    }
}

/// Seed one strip's EQ and dynamics slots from its labeled
/// loop-DSP fields (`0x15`..`0x2f`, the shared descriptor
/// template in FIREFFACE-UCX-PROTOCOL-SPEC appendix A). The
/// scaled values are already model units: the packed factors
/// are 1.0 for frequencies, enables, slope and band types and
/// 10.0 for gains, thresholds, Q and ratios, and
/// attack/release are raw milliseconds. Application order
/// mirrors the UCX compare path (`apply_eq`/`apply_dynamics`):
/// a band's gain lands before its type, and a Bell type at
/// 0 dB keeps an Off band Off.
fn apply_packed_dsp(
    fields: &HashMap<u16, f32>,
    eq: Option<&mut InputEq>,
    dynamics: Option<&mut Dynamics>,
) {
    let get = |field: u16| fields.get(&field).copied();
    if let Some(mut eq) = eq {
        if let Some(scaled) = get(0x15) {
            eq.low_cut_enabled = scaled != 0.0;
        }
        if let Some(scaled) = get(0x18) {
            eq.low_cut_freq_hz = scaled_u16(scaled);
        }
        if let Some(scaled) = get(0x17) {
            eq.low_cut_slope_db_oct = match scaled.round() as i32 {
                0 => 6,
                1 => 12,
                2 => 18,
                3 => 24,
                _ => 6,
            };
        }
        if let Some(scaled) = get(0x16) {
            eq.enabled = scaled != 0.0;
        }
        let band_fields: [(u16, u16, u16); 3] = [
            (0x19, 0x1a, 0x1b),
            (0x1c, 0x1d, 0x1e),
            (0x1f, 0x20, 0x21),
        ];
        for (band, (freq_field, q_field, gain_field)) in band_fields.into_iter().enumerate() {
            if let Some(db) = get(gain_field) {
                eq.bands[band].gain_db = db;
            }
            let type_field = match band {
                0 => Some(0x22),
                2 => Some(0x23),
                _ => None,
            };
            if let Some(type_field) = type_field {
                if let Some(scaled) = get(type_field) {
                    let kind = match (band, scaled.round() as i32) {
                        (0, 1) => EqBandType::LowShelf,
                        (2, 1) => EqBandType::HighShelf,
                        (2, 2) => EqBandType::LowPass,
                        _ => EqBandType::Bell,
                    };
                    let off_is_bell = eq.bands[band].band_type == EqBandType::Off
                        && kind == EqBandType::Bell
                        && eq.bands[band].gain_db.abs() < 0.05;
                    if !off_is_bell {
                        eq.bands[band].band_type = kind;
                    }
                }
            }
            if let Some(scaled) = get(freq_field) {
                eq.bands[band].freq_hz = scaled_u16(scaled);
            }
            if let Some(q) = get(q_field) {
                eq.bands[band].q = q;
            }
        }
    }
    if let Some(dyn_) = dynamics {
        if let Some(scaled) = get(0x25) {
            dyn_.on = scaled != 0.0;
        }
        if let Some(db) = get(0x29) {
            dyn_.gain_db = db;
        }
        if let Some(scaled) = get(0x2a) {
            dyn_.attack_ms = scaled_u16(scaled);
        }
        if let Some(scaled) = get(0x2b) {
            dyn_.release_ms = scaled_u16(scaled);
        }
        if let Some(db) = get(0x2c) {
            dyn_.comp_threshold_db = db;
        }
        if let Some(ratio) = get(0x2d) {
            dyn_.comp_ratio = ratio;
        }
        if let Some(db) = get(0x2e) {
            dyn_.exp_threshold_db = db;
        }
        if let Some(ratio) = get(0x2f) {
            dyn_.exp_ratio = ratio;
        }
        if let Some(scaled) = get(0x24) {
            dyn_.auto_level = scaled != 0.0;
        }
        if let Some(db) = get(0x26) {
            dyn_.auto_max_gain_db = db;
        }
        if let Some(db) = get(0x27) {
            dyn_.auto_headroom_db = db;
        }
        if let Some(rise) = get(0x28) {
            dyn_.auto_rise_s = rise;
        }
    }
}

/// Seed the Reverb block from packed-class settings labels. The
/// scaled values are block-3 units (TOTALCONTROL-MIXER-STATE-SPEC):
/// reverb time is seconds and width is 0..1, where the model stores
/// 0.1 s units and 0..100. A dump without its version word uses
/// version 1000, the host constructor word (see
/// `reverb_fifteen_name_generation`).
fn apply_packed_reverb(
    effects: &HashMap<u16, f32>,
    product: u32,
    version: Option<u8>,
    reverb: &mut Reverb,
) {
    let version = version.map(u16::from).unwrap_or(1000);
    let fifteen = crate::presets::reverb_fifteen_name_generation(product, version);
    reverb.room_scale_by_kind = crate::presets::room_scale_init(product, version);
    if let Some(&wire) = effects.get(&0x2d) {
        let wire = wire.round().clamp(0.0, 14.0) as u8;
        reverb.kind = crate::presets::algorithm_wire_to_leaf_gen(wire, fifteen);
    }
    if let Some(&scaled) = effects.get(&0x2c) {
        reverb.on = scaled != 0.0;
    }
    if let Some(&scaled) = effects.get(&0x2e) {
        reverb.pre_delay_ms = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x2f) {
        reverb.low_cut_hz = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x30) {
        reverb.high_cut_hz = scaled_u16(scaled);
        reverb.high_cut_by_kind[reverb.kind as usize] = f32::from(reverb.high_cut_hz);
    }
    if let Some(&scaled) = effects.get(&0x31) {
        reverb.attack_ms = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x32) {
        reverb.hold_ms = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x33) {
        reverb.release_ms = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x34) {
        reverb.room_scale = scaled;
        reverb.room_scale_by_kind[reverb.kind as usize] = scaled;
    }
    if let Some(&scaled) = effects.get(&0x35) {
        reverb.reverb_time_ds = scaled_u16(scaled * 10.0);
    }
    if let Some(&scaled) = effects.get(&0x36) {
        reverb.high_damp_hz = scaled_u16(scaled);
    }
    if let Some(&scaled) = effects.get(&0x37) {
        reverb.smoothness = scaled_u8(scaled);
    }
    if let Some(&scaled) = effects.get(&0x38) {
        reverb.volume_db = scaled;
    }
    if let Some(&scaled) = effects.get(&0x39) {
        reverb.width = scaled * 100.0;
    }
}

/// Seed the Echo block from packed-class settings labels. Delay is
/// seconds and width is 0..1 in block-3 units; the model stores
/// milliseconds and 0..100.
fn apply_packed_echo(effects: &HashMap<u16, f32>, echo: &mut Echo) {
    if let Some(&scaled) = effects.get(&0x3a) {
        echo.on = scaled != 0.0;
    }
    if let Some(&scaled) = effects.get(&0x3b) {
        echo.kind = scaled_u8(scaled);
    }
    if let Some(&scaled) = effects.get(&0x3c) {
        echo.delay_ms = scaled_u16(scaled * 1000.0);
    }
    if let Some(&scaled) = effects.get(&0x3d) {
        echo.feedback = scaled_u8(scaled);
    }
    if let Some(&scaled) = effects.get(&0x3e) {
        echo.high_cut = scaled_u8(scaled);
    }
    if let Some(&scaled) = effects.get(&0x3f) {
        echo.volume_db = scaled;
    }
    if let Some(&scaled) = effects.get(&0x40) {
        echo.width = scaled * 100.0;
    }
}

fn apply_reverb(words: &HashMap<u16, u16>, reverb: &mut Reverb) {
    let get = |addr: u16| words.get(&addr).copied();
    // UCX (product 6): the version word is this dump's 0x3f00 high
    // byte, defaulting to the host constructor word (1000). The
    // room-scale table is reseeded for the unit's reverb generation
    // before the dumped word overwrites the current kind's entry.
    let version = get(0x3f00).map(|word| (word >> 8) as u16).unwrap_or(1000);
    reverb.room_scale_by_kind = crate::presets::room_scale_init(6, version);
    if let Some(w) = get(0x3c00) {
        let on = w != 0;
        if reverb.on != on {
            reverb.on = on;
        }
    }
    if let Some(w) = get(0x3c01) {
        // UCX (product 6): the permutation applies only at DSP
        // SW >= 25; the version word is this dump's 0x3f00 high
        // byte, defaulting to the host constructor word (1000).
        let version = get(0x3f00).map(|word| (word >> 8) as u16).unwrap_or(1000);
        let fifteen = crate::presets::reverb_fifteen_name_generation(6, version);
        let kind = crate::presets::algorithm_wire_to_leaf_gen(w as u8, fifteen);
        if reverb.kind != kind {
            reverb.kind = kind;
        }
    }
    if let Some(w) = get(0x3c02) {
        if reverb.pre_delay_ms != w {
            reverb.pre_delay_ms = w;
        }
    }
    if let Some(w) = get(0x3c03) {
        if reverb.low_cut_hz != w {
            reverb.low_cut_hz = w;
        }
    }
    if let Some(w) = get(0x3c04) {
        let scale = w as f32 / 100.0;
        // Factor 100 is outside the scaled range, so the 0.006
        // threshold applies unscaled in host units.
        if (reverb.room_scale - scale).abs() > 0.006 {
            reverb.room_scale = scale;
        }
        reverb.room_scale_by_kind[reverb.kind as usize] = reverb.room_scale;
    }
    if let Some(w) = get(0x3c05) {
        if reverb.attack_ms != w {
            reverb.attack_ms = w;
        }
    }
    if let Some(w) = get(0x3c06) {
        if reverb.hold_ms != w {
            reverb.hold_ms = w;
        }
    }
    if let Some(w) = get(0x3c07) {
        if reverb.release_ms != w {
            reverb.release_ms = w;
        }
    }
    if let Some(w) = get(0x3c08) {
        if reverb.high_cut_hz != w {
            reverb.high_cut_hz = w;
        }
        reverb.high_cut_by_kind[reverb.kind as usize] = reverb.high_cut_hz as f32;
    }
    if let Some(w) = get(0x3c09) {
        if reverb.reverb_time_ds != w {
            reverb.reverb_time_ds = w;
        }
    }
    if let Some(w) = get(0x3c0a) {
        if reverb.high_damp_hz != w {
            reverb.high_damp_hz = w;
        }
    }
    if let Some(w) = get(0x3c0b) {
        let smooth = w as u8;
        if reverb.smoothness != smooth {
            reverb.smoothness = smooth;
        }
    }
    if let Some(w) = get(0x3c0c) {
        let db = (w as i16) as f32 / 10.0;
        if (reverb.volume_db - db).abs() > TENTHS_TOLERANCE {
            reverb.volume_db = db;
        }
    }
    if let Some(w) = get(0x3c0d) {
        let width = w as f32;
        if (reverb.width - width).abs() > 0.05 {
            reverb.width = width;
        }
    }
}

fn apply_echo(words: &HashMap<u16, u16>, echo: &mut Echo) {
    let get = |addr: u16| words.get(&addr).copied();
    if let Some(w) = get(0x3c20) {
        let on = w != 0;
        if echo.on != on {
            echo.on = on;
        }
    }
    if let Some(w) = get(0x3c21) {
        let kind = w as u8;
        if echo.kind != kind {
            echo.kind = kind;
        }
    }
    if let Some(w) = get(0x3c22) {
        // Register 0x3c22 is 0.01 s units; the model stores milliseconds.
        let ms = w.saturating_mul(10);
        if echo.delay_ms != ms {
            echo.delay_ms = ms;
        }
    }
    if let Some(w) = get(0x3c23) {
        let feedback = w as u8;
        if echo.feedback != feedback {
            echo.feedback = feedback;
        }
    }
    if let Some(w) = get(0x3c24) {
        let cut = w as u8;
        if echo.high_cut != cut {
            echo.high_cut = cut;
        }
    }
    if let Some(w) = get(0x3c25) {
        let db = (w as i16) as f32 / 10.0;
        if (echo.volume_db - db).abs() > TENTHS_TOLERANCE {
            echo.volume_db = db;
        }
    }
    if let Some(w) = get(0x3c26) {
        let width = w as f32;
        if (echo.width - width).abs() > 0.05 {
            echo.width = width;
        }
    }
}

fn linear_db(v: f32) -> f32 {
    if v <= 0.0 {
        -65.0
    } else {
        20.0 * v.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{ChannelType, InputChannel, InputEq, OutputChannel, PlaybackChannel};
    use std::collections::HashMap;

    #[test]
    fn dump_db_to_linear_carries_the_minus_65_to_plus_6_law() {
        assert_eq!(UcxDump::db_to_linear(-65.0), 0.0);
        assert_eq!(UcxDump::db_to_linear(-300.0), 0.0);
        assert_eq!(UcxDump::db_to_linear(6.0), 2.0);
        assert_eq!(UcxDump::db_to_linear(12.0), 2.0);
        assert_eq!(UcxDump::db_to_linear(0.0), 1.0);
        assert!((UcxDump::db_to_linear(-20.0) - 0.1).abs() < 1e-6);
    }

    fn scene() -> Scene {
        let mut scene = Scene::new("test");
        for idx in 0..18 {
            scene.inputs.push(InputChannel::new(
                idx,
                &format!("AN{}", idx + 1),
                ChannelType::Line,
                9,
            ));
            scene
                .outputs
                .push(OutputChannel::new(idx, &format!("OUT {idx}")));
        }
        scene
    }

    #[test]
    fn an_off_fx_send_is_the_same_at_minus_65_and_minus_300() {
        let mut scene = scene();
        scene.inputs[0].fx_send_db = -300.0;
        let mut words = HashMap::new();
        words.insert(0x0001, (-650i16) as u16);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(scene.inputs[0].fx_send_db, -300.0);
    }

    #[test]
    fn a_sub_step_output_volume_difference_does_not_report() {
        let mut scene = scene();
        // Host -0.94 dB rounds to the device word -0.9 dB. The 0.04 dB
        // rounding difference is inside the 0.06 dB cell tolerance.
        let host = 10f32.powf(-0.94 / 20.0);
        scene.outputs[0].volume = host;
        let mut words = HashMap::new();
        words.insert(0x1800, (-9i16) as u16);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(scene.outputs[0].volume, host);
    }

    #[test]
    fn a_full_step_output_volume_difference_reports_and_applies() {
        let mut scene = scene();
        scene.outputs[0].volume = 10f32.powf(-1.0 / 20.0);
        let mut words = HashMap::new();
        words.insert(0x1800, (-9i16) as u16);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(
            diff.iter().any(|s| s.contains("output 0 volume")),
            "{diff:?}"
        );
        let device = 10f32.powf(-0.9 / 20.0);
        assert!((scene.outputs[0].volume - device).abs() < 1e-6);
    }

    #[test]
    fn input_record_enable_is_compared_and_applied() {
        let mut scene = scene();
        scene.inputs[0].record = false;
        let mut words = HashMap::new();
        words.insert(0x0003, 1);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.iter().any(|s| s.contains("AN1 record")), "{diff:?}");
        assert!(scene.inputs[0].record);
    }

    #[test]
    fn control_room_speaker_b_is_host_state_not_a_difference() {
        let mut scene = scene();
        scene.settings.main_out = Some(1);
        scene.settings.main_b_out = Some(2);
        scene.settings.speaker_b = false;
        let mut words = HashMap::new();
        // DSP pair 1 = AN 3/4 = host pair 2. The assignment and the switch
        // are host-owned: the upload's resulting word neither reports a
        // difference nor moves the stored assignment.
        words.insert(0x3d00, 1);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(!scene.settings.speaker_b);
        assert_eq!(scene.settings.main_b_out, Some(2));
    }

    #[test]
    fn control_room_monitor_mutes_are_not_differences() {
        let mut scene = scene();
        scene.settings.main_out = Some(1);
        scene.settings.main_b_out = Some(2);
        scene.settings.speaker_b = false;
        let mut words = HashMap::new();
        // Main AN 1/2 audible, Speaker B AN 3/4 also audible. The monitor
        // mute bits follow from the host assignments and the switch, so
        // they are derived words, not startup differences.
        for addr in [0x1202, 0x1302, 0x1402, 0x1502] {
            words.insert(addr, 0);
        }
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(
            !diff.iter().any(|s| s.contains("monitor mute")),
            "{diff:?}"
        );
    }

    #[test]
    fn control_room_mono_is_not_compared() {
        let mut scene = scene();
        scene.settings.mono = false;
        let mut words = HashMap::new();
        words.insert(0x3f9e, 0x0002);
        words.insert(0x3f98, 0x83ff);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(!scene.settings.mono);
    }

    #[test]
    fn control_room_output_mute_enable_is_not_a_difference() {
        let mut scene = scene();
        let mut words = HashMap::new();
        words.insert(0x3d01, 0);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
    }

    #[test]
    fn control_room_dim_is_host_state_not_a_difference() {
        let mut scene = scene();
        scene.settings.dim = false;
        let mut words = HashMap::new();
        words.insert(0x3d03, 1);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(!scene.settings.dim);
    }

    #[test]
    fn input_gain_word_rounds_to_the_device_step_like_the_state_stream() {
        let mut scene = scene();
        scene.inputs[0].gain = Some(22);
        scene.inputs[2].gain = Some(12);
        let mut words = HashMap::new();
        // 21.5 dB on AN1 rounds to the 22 dB step; 5.8 dB on AN3 rounds
        // to the 6.0 dB step. Truncation reported both as a step low.
        words.insert(0x0007, 215);
        words.insert(0x0207, 58);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(
            !diff.iter().any(|s| s.contains("gain")),
            "half-step gain words must not report: {diff:?}"
        );
        assert_eq!(scene.inputs[0].gain, Some(22));
        assert_eq!(scene.inputs[2].gain, Some(12));
    }

    #[test]
    fn disabled_dynamics_parameters_are_compared() {
        let mut scene = scene();
        scene.settings.input_pair_link = vec![false; 9];
        scene.settings.output_link = vec![false; 9];
        scene.inputs[0].dynamics = Some(crate::channel::Dynamics {
            on: false,
            gain_db: 3.0,
            ..Default::default()
        });
        let mut words = HashMap::new();
        // Retained parameters are compared like enabled ones: every
        // matched word is pre-applied before the enabled word decides.
        words.insert(0x0060, 0);
        words.insert(0x0061, 90);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(
            diff.iter().any(|s| s.contains("dynamics gain")),
            "{diff:?}"
        );
        assert_eq!(scene.inputs[0].dynamics.unwrap().gain_db, 9.0);
    }

    #[test]
    fn saved_dump_decodes_known_fields() {
        let text = include_str!("../../tests/fixtures/ucx-dump-scene.txt");
        let mut words = HashMap::new();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let addr = u16::from_str_radix(parts.next().unwrap(), 16).unwrap();
            let value = u16::from_str_radix(parts.next().unwrap(), 16).unwrap();
            words.insert(addr, value);
        }
        let dump = UcxDump::new(words);
        assert_eq!(dump.input(0, 0x20), Some(1));
        assert_eq!(dump.input(1, 0x20), Some(1));
        assert_eq!(dump.input(0, 0x40), Some(1));
        assert_eq!(dump.input(1, 0x40), Some(1));
        assert_eq!(dump.input(0, 0x01), Some((-650i16) as u16));
        // 0x18 is Phones, 0x12 is AN1/2.
        assert_eq!(dump.output(0, 0, 0x03), Some((-455i16) as u16));
        assert_eq!(dump.output(1, 0, 0x03), Some(0));
        assert_eq!(dump.output(1, 0, 0x00), Some((-122i16) as u16));
    }

    #[test]
    fn linked_pairs_compare_against_the_left_values_and_clamped_fx_return() {
        let mut scene = scene();
        scene.settings.input_pair_link = vec![true, false, false];
        scene.inputs[0].eq = Some(InputEq {
            enabled: true,
            low_cut_enabled: true,
            ..Default::default()
        });
        scene.inputs[1].eq = Some(InputEq::default());
        scene.settings.output_link = vec![true; 9];
        scene.outputs[0].fx_return_db = -45.5;
        scene.outputs[1].fx_return_db = -45.5;
        scene.outputs[2].fx_return_db = 6.0;
        scene.outputs[3].fx_return_db = 6.0;

        let mut words = HashMap::new();
        // Linked AN1/2: both sides carry the left EQ/low-cut state.
        words.insert(0x0020, 1);
        words.insert(0x0120, 1);
        words.insert(0x0040, 1);
        words.insert(0x0140, 1);
        // 0x18 is Phones, 0x12 is AN1/2.  AN1/2's +6.0 dB request is
        // clamped to the unit's 0 dB maximum.
        words.insert(0x1803, (-455i16) as u16);
        words.insert(0x1903, (-455i16) as u16);
        words.insert(0x1203, 0);
        words.insert(0x1303, 0);

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
    }

    #[test]
    fn a_device_split_keeps_the_saved_odd_strip() {
        let mut scene = scene();
        scene.settings.input_pair_link = vec![true, false, false];
        scene.inputs[0].eq = Some(InputEq {
            enabled: true,
            low_cut_enabled: true,
            ..Default::default()
        });
        scene.inputs[1].eq = Some(InputEq::default());

        let mut words = HashMap::new();
        // The saved pair is linked; the unit reports it split.
        words.insert(0x0002, 0);
        words.insert(0x0102, 0);
        // The unit carries the saved split strips: AN1 on, AN2 off.
        words.insert(0x0020, 1);
        words.insert(0x0120, 0);
        words.insert(0x0040, 1);
        words.insert(0x0140, 0);

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(
            !diff.iter().any(|item| item.contains("link")),
            "the link state is seed-only, never an item: {diff:?}"
        );
        assert_eq!(scene.settings.input_pair_link[0], false);
        assert!(
            !diff.iter().any(|item| item.contains("AN2 EQ")),
            "the saved odd strip was normalised before the split was known: {diff:?}"
        );
        assert_eq!(scene.inputs[1].eq.unwrap().enabled, false);
    }

    #[test]
    fn a_linked_pair_reports_one_visible_reference_level() {
        let mut scene = scene();
        scene.settings.input_pair_link = vec![true, true, true, false];
        scene.inputs[2].level = Some(InputLevel::Plus4dBu);
        scene.inputs[3].level = Some(InputLevel::Plus4dBu);

        let mut words = HashMap::new();
        // AN3/4 is linked and the unit reports LoGain on both sides.
        words.insert(0x0202, 1);
        words.insert(0x0302, 1);
        words.insert(0x0208, InputLevel::LoGain.code());
        words.insert(0x0308, InputLevel::LoGain.code());

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert_eq!(
            diff.iter()
                .filter(|item| item.contains(" Level:"))
                .count(),
            1,
            "a linked pair has one visible level control: {diff:?}"
        );
        assert!(diff.iter().any(|item| item.contains("AN3 Level")), "{diff:?}");
        assert!(
            !diff.iter().any(|item| item.contains("AN4 Level")),
            "the hidden odd member was compared as a second control: {diff:?}"
        );
        assert_eq!(scene.inputs[2].level, Some(InputLevel::LoGain));
    }

    #[test]
    fn the_input_5_8_reference_is_one_group() {
        let mut scene = scene();
        scene.settings.line_in_ref_58 = InputLevel::Plus4dBu.code();
        for idx in 4..8 {
            scene.inputs[idx].ref_level = InputLevel::Plus4dBu.code();
            scene.inputs[idx].level = Some(InputLevel::Plus4dBu);
        }
        let mut words = HashMap::new();
        // The unit reports LoGain for the whole 5-8 group.  The per-channel
        // 0x08 word is not a reference control on these channels.
        words.insert(0x0407, InputLevel::LoGain.code());
        words.insert(0x0408, 0);

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert_eq!(
            diff.iter()
                .filter(|item| item.contains("AN5-8 reference"))
                .count(),
            1,
            "{diff:?}"
        );
        assert!(!diff.iter().any(|item| item.contains("AN5 Level")), "{diff:?}");
        assert_eq!(scene.settings.line_in_ref_58, InputLevel::LoGain.code());
        for idx in 4..8 {
            assert_eq!(scene.inputs[idx].ref_level, InputLevel::LoGain.code());
            assert_eq!(scene.inputs[idx].level, Some(InputLevel::LoGain));
        }
    }

    #[test]
    fn the_output_reference_groups_are_one_item_each() {
        let mut scene = scene();
        scene.settings.line_out_ref = 1;
        scene.settings.phones_ref = 1;
        let mut words = HashMap::new();
        for addr in [0x1208, 0x1408, 0x1608, 0x1808] {
            words.insert(addr, 0);
        }

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert_eq!(
            diff.iter()
                .filter(|item| item.contains("Line outputs reference"))
                .count(),
            1,
            "{diff:?}"
        );
        assert_eq!(
            diff.iter()
                .filter(|item| item.contains("Phones reference"))
                .count(),
            1,
            "{diff:?}"
        );
        assert_eq!(scene.settings.line_out_ref, 0);
        assert_eq!(scene.settings.phones_ref, 0);
        for idx in 2..8 {
            assert_eq!(scene.outputs[idx].ref_level, 0);
        }
        for idx in 0..2 {
            assert_eq!(scene.outputs[idx].ref_level, 0);
        }
    }

    #[test]
    fn dump_decodes_dsp_and_globals() {
        let mut scene = scene();
        scene.inputs[0].eq = Some(InputEq::default());
        scene.inputs[0].dynamics = Some(Dynamics::default());
        scene.settings.reverb = Some(Reverb::default());
        scene.settings.echo = Some(Echo::default());
        let mut words = HashMap::new();
        words.insert(0x0020, 1);
        words.insert(0x0021, 120);
        words.insert(0x0022, 2);
        words.insert(0x0040, 1);
        words.insert(0x0041, 1);
        words.insert(0x0042, 30);
        words.insert(0x0043, 100);
        words.insert(0x0044, 10);
        words.insert(0x0060, 1);
        words.insert(0x0061, (-30i16) as u16);
        words.insert(0x0062, 20);
        words.insert(0x0063, 300);
        words.insert(0x0064, (-200i16) as u16);
        words.insert(0x0065, 20);
        words.insert(0x0066, (-600i16) as u16);
        words.insert(0x0067, 15);
        words.insert(0x0080, 1);
        words.insert(0x0081, 60);
        words.insert(0x0082, 80);
        words.insert(0x0083, 50);
        words.insert(0x3c00, 1);
        words.insert(0x3c01, 3);
        words.insert(0x3c02, 50);
        words.insert(0x3c04, 150);
        words.insert(0x3c0d, 75);
        words.insert(0x3c20, 1);
        words.insert(0x3c21, 2);
        words.insert(0x3c22, 70);
        words.insert(0x3c23, 30);
        words.insert(0x3c25, (-120i16) as u16);
        words.insert(0x3c26, 80);

        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(!diff.is_empty());
        let eq = scene.inputs[0].eq.unwrap();
        assert!(eq.low_cut_enabled);
        assert_eq!(eq.low_cut_freq_hz, 120);
        assert_eq!(eq.low_cut_slope_db_oct, 18);
        assert_eq!(eq.bands[0].band_type, EqBandType::LowShelf);
        assert!((eq.bands[0].gain_db - 3.0).abs() < 0.01);
        assert_eq!(eq.bands[0].freq_hz, 100);
        assert!((eq.bands[0].q - 1.0).abs() < 0.01);
        let dyn_ = scene.inputs[0].dynamics.unwrap();
        assert!(dyn_.on && dyn_.auto_level);
        assert!((dyn_.gain_db + 3.0).abs() < 0.01);
        assert_eq!(dyn_.attack_ms, 20);
        assert_eq!(dyn_.release_ms, 300);
        assert!((dyn_.comp_ratio - 2.0).abs() < 0.01);
        assert!((dyn_.exp_ratio - 1.5).abs() < 0.01);
        let reverb = scene.settings.reverb.unwrap();
        assert!(reverb.on);
        assert_eq!(reverb.kind, 3);
        assert_eq!(reverb.pre_delay_ms, 50);
        assert!((reverb.room_scale - 1.5).abs() < 0.01);
        assert!((reverb.width - 75.0).abs() < 0.01);
        let echo = scene.settings.echo.unwrap();
        assert!(echo.on);
        assert_eq!(echo.kind, 2);
        assert_eq!(echo.delay_ms, 700);
        assert_eq!(echo.feedback, 30);
        assert!((echo.volume_db + 12.0).abs() < 0.01);
        assert!((echo.width - 80.0).abs() < 0.01);
    }

    #[test]
    fn output_mode_bit_one_is_not_the_output_mute_bit() {
        let mut scene = scene();
        scene.outputs[2].mute = false;
        let mut words = HashMap::new();
        // AN1's 0xNN02 = 2 is monitor-muted.  The dump does not decode the
        // mode word, so it must not be mistaken for output mute bit 0.
        words.insert(0x1202, 2);
        let diff = UcxDump::new(words).differences_into(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
    }

    #[test]
    fn the_input_mix_record_maps_the_internal_pair_indices() {
        let mut words = HashMap::new();
        // Phones is internal pair 0; AN 1/2 is internal pair 1.
        words.insert(0x18a0, ucx::fader_level(-60));
        words.insert(0x18a1, 50);
        words.insert(0x12a0, ucx::fader_level(-120));
        words.insert(0x12a1, (-20i16) as u16);
        let dump = UcxDump::new(words);
        assert_eq!(
            dump.input_mix_record(0, 0),
            Some((ucx::fader_level(-60), 50))
        );
        assert_eq!(
            dump.input_mix_record(1, 0),
            Some((ucx::fader_level(-120), (-20i16) as u16))
        );
        assert_eq!(dump.input_mix_record(2, 0), None);
        let records = dump.stored_input_mix();
        assert!(records.contains(&(0, 0, -60, 50)));
        assert!(records.contains(&(0, 1, -120, -20)));
    }

    // --- Generalized decoder: synthetic fixtures only. ---

    use crate::profile::{DumpDecoder, WordDumpSpec};

    fn spec(decoder: DumpDecoder, sentinel: u16, minimum_words: usize) -> WordDumpSpec {
        WordDumpSpec {
            request: (0x3e04, 0x67cd),
            completion_sentinel: sentinel,
            minimum_words,
            window_ticks: 179,
            decoder,
        }
    }

    /// A packed stream word with odd parity, as the packed classes
    /// receive it: address bits 16..30, value low 16, parity bit 31.
    fn packed(address: u16, value: u16) -> u32 {
        let mut word = (u32::from(address) << 16) | u32::from(value);
        if word.count_ones() % 2 == 0 {
            word |= 1 << 31;
        }
        word
    }

    fn label_of(dump: &DecodedDump, address: u16) -> (Option<FieldLabel>, Option<f32>) {
        let word = record(dump, address);
        (word.field, word.scaled)
    }

    fn record<'a>(dump: &'a DecodedDump, address: u16) -> &'a DecodedWord {
        dump.records
            .iter()
            .find(|r| r.address == address)
            .unwrap_or_else(|| panic!("no record for {address:#x}"))
    }

    #[test]
    fn a_ucxufx_matrix_send_round_trips_through_the_packed_decode() {
        let spec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        let to_stream = |words: &[u32]| -> Vec<u32> {
            words
                .iter()
                .map(|&word| packed((word >> 16) as u16, word as u16))
                .collect()
        };
        // Input source 2 to destination 3 at -6 dB, pan 0.25:
        // the tenths level and pan records decode exactly.
        let send = super::super::packed::ucxufx_matrix_words(30, 2, 3, -6.0, 0.25, true);
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UcxUfx, &to_stream(&send), &spec, 0x0a, 30, 30);
        let (level, pan) = dump.matrix_level_pan(3, 2);
        assert_eq!(level, Some(-6.0));
        assert_eq!(pan, Some(0.25));
        assert!(!dump.matrix_overflow);
        // A later coefficient word for the same cell (0 dB) does
        // not overwrite the preferred tenths level record.
        let mut stream = to_stream(&send);
        stream.push(packed(0x40c2, 0x9000));
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UcxUfx, &stream, &spec, 0x0a, 30, 30);
        assert_eq!(dump.matrix_level_pan(3, 2), (Some(-6.0), Some(0.25)));
        // A playback source carries only the coefficient word;
        // it decodes at the playback source index.
        let send = super::super::packed::ucxufx_matrix_words(30, 30, 3, -6.0, 0.25, true);
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UcxUfx, &to_stream(&send), &spec, 0x0a, 30, 30);
        let (level, pan) = dump.matrix_level_pan(3, 30);
        assert!((level.unwrap() + 6.0).abs() < 0.02, "{level:?}");
        assert_eq!(pan, None);
        // Sequential blocks: block 33 is output 3, block 2 is
        // input 2, and an output-block record register at
        // `0xe0` and above classifies as an input-mix record.
        let stream = vec![packed(0x2102, 10), packed(0x0207, 20), packed(0x21e2, 0x0198)];
        let dump = DecodedDump::decode_packed(DumpDecoder::UcxUfx, &stream, &spec, 0x0a, 30, 30);
        let output = record(&dump, 0x2102);
        assert_eq!(output.group, DumpGroup::Channel);
        assert_eq!(output.element, Some(33));
        assert_eq!(output.register, Some(2));
        let input = record(&dump, 0x0207);
        assert_eq!(input.group, DumpGroup::Channel);
        assert_eq!(input.element, Some(2));
        let mix = record(&dump, 0x21e2);
        assert_eq!(mix.group, DumpGroup::InputMix);
        assert_eq!(mix.element, Some(33));
    }

    #[test]
    fn usb_h19_packed_decode_classifies_and_checks_parity() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        // Channel 3, register 9; a settings word; the version word;
        // a matrix word. A bad-parity word must be dropped.
        let bad = packed(0x0100, 7) & !(1 << 31);
        let bad = if bad.count_ones() % 2 == 0 { bad } else { bad ^ (1 << 31) };
        let stream = vec![
            packed((3 << 6) | 9, 120),
            packed(0x3055, 1),
            packed(0x3080, 0x1204),
            packed(0x2100, 0x0030),
            bad,
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x12));
        assert_eq!(dump.raw_stream.len(), 5);
        assert!(!dump.words.contains_key(&0x0100));
        let channel = record(&dump, (3 << 6) | 9);
        assert_eq!(channel.group, DumpGroup::Channel);
        assert_eq!(channel.element, Some(3));
        assert_eq!(channel.register, Some(9));
        assert_eq!(channel.value, 120);
        let settings = record(&dump, 0x3055);
        assert_eq!(settings.group, DumpGroup::Settings);
        assert_eq!(settings.register, Some(0x55));
        assert_eq!(record(&dump, 0x3080).group, DumpGroup::Global);
        assert_eq!(record(&dump, 0x2100).group, DumpGroup::Matrix);
    }

    #[test]
    fn ufxp_packed_decode_uses_the_0x30_divisor() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let stream = vec![
            packed(2 * 0x30 + 9, 42),
            packed(0x3054, 1),
            packed(0x3200, 0x3600),
            packed(0x3300, 0x00ff),
            packed(0x3426 + 0x20 + 3, 9),
            packed(0x4100, 1),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x36));
        let channel = record(&dump, 2 * 0x30 + 9);
        assert_eq!(channel.group, DumpGroup::Channel);
        assert_eq!(channel.element, Some(2));
        assert_eq!(channel.register, Some(9));
        assert_eq!(record(&dump, 0x3054).register, Some(0x54));
        assert_eq!(record(&dump, 0x3200).group, DumpGroup::Global);
        assert_eq!(record(&dump, 0x3300).group, DumpGroup::BytePair);
        let dsp = record(&dump, 0x3426 + 0x20 + 3);
        assert_eq!(dsp.group, DumpGroup::OutputDsp);
        assert_eq!(dsp.element, Some(1));
        assert_eq!(dsp.register, Some(3));
        assert_eq!(record(&dump, 0x4100).group, DumpGroup::Matrix);
    }

    #[test]
    fn hm_packed_decode_uses_the_0x26_divisor() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let stream = vec![
            packed(5 * 0x26 + 4, 11),
            packed(0x3b60, 2),
            packed(0x3cb6, 0x0e00),
            packed(410 * 0x26 + 1, 0x0102),
            packed(0x4000 + 0x24 + 5, 8),
            packed(0x7100, 3),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x0e));
        let channel = record(&dump, 5 * 0x26 + 4);
        assert_eq!(channel.group, DumpGroup::Channel);
        assert_eq!(channel.element, Some(5));
        assert_eq!(channel.register, Some(4));
        let settings = record(&dump, 0x3b60);
        assert_eq!(settings.group, DumpGroup::Settings);
        assert_eq!(settings.element, Some(400));
        let global = record(&dump, 0x3cb6);
        assert_eq!(global.group, DumpGroup::Global);
        assert_eq!(global.register, Some(0));
        assert_eq!(record(&dump, 410 * 0x26 + 1).group, DumpGroup::BytePair);
        let dsp = record(&dump, 0x4000 + 0x24 + 5);
        assert_eq!(dsp.group, DumpGroup::OutputDsp);
        assert_eq!(dsp.element, Some(1));
        assert_eq!(dsp.register, Some(5));
        assert_eq!(record(&dump, 0x7100).group, DumpGroup::Matrix);
    }

    #[test]
    fn usb_h19_matrix_words_decompose_level_and_pan_halves() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        // Destination 2, source 3. Level and pan share the
        // address; the half rides value bit 15 and the sign
        // rides value bit 14 above the low 15 bits.
        let address = 0x2000 | (2 << 6) | 3;
        let stream = vec![
            packed(address, 0x7ff1),
            packed(address, 0x8032),
            packed(0x3080, 0x1204),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        assert_eq!(dump.matrix.len(), 2);
        let (level, pan) = dump.matrix_level_pan(2, 3);
        assert!((level.unwrap() + 1.5).abs() < 1e-6);
        assert!((pan.unwrap() - 0.5).abs() < 1e-6);
        assert!(!dump.matrix_overflow);
        // Destination 8 is at the output count: it stores
        // nothing and marks the early end.
        let stream = vec![
            packed(0x2000 | (8 << 6), 1),
            packed(0x3080, 0x1204),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        assert!(dump.matrix.is_empty());
        assert!(dump.matrix_overflow);
    }

    #[test]
    fn ufxp_matrix_words_decompose_source_destination_and_halves() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        // Source 5. Address bits 0..5 carry the destination
        // base above value bit 15; value bits 13..14 select
        // the row (level at the base, pan at the base, level
        // at the next destination, pan at the next), and the
        // value is the low 13 bits sign-extended from bit 12.
        let address = 0x4000 | (5 << 6) | 3;
        let stream = vec![
            // Destination base 7, level row: -2.5 dB.
            packed(address, 0x9fe7),
            // Destination base 6, pan row: 40.
            packed(address, 0x2028),
            packed(0x3200, 0x3600),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        assert_eq!(dump.matrix.len(), 2);
        let (level, _) = dump.matrix_level_pan(7, 5);
        assert!((level.unwrap() + 2.5).abs() < 1e-6);
        let (_, pan) = dump.matrix_level_pan(6, 5);
        assert!((pan.unwrap() - 0.4).abs() < 1e-6);
        assert!(!dump.matrix_overflow);
        // Destination pair 0x5e ends the window early.
        let stream = vec![
            packed(0x4000 | (5 << 6) | 0x2f, 1),
            packed(0x3200, 0x3600),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        assert!(dump.matrix.is_empty());
        assert!(dump.matrix_overflow);
    }

    #[test]
    fn hm_matrix_words_decompose_row_column_and_halves() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        // Source (row) 9, destination (column) 0x25. The
        // destination low nibble rides value bits 12..15 and
        // survives the 11-bit sign extension of a negative
        // level. The half rides value bit 11.
        let address = 0x7000 | (9 << 4) | 2;
        let stream = vec![
            packed(address, 0x57f6),
            packed(address, 0x5819),
            packed(0x3cb6, 0x0e00),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        assert_eq!(dump.matrix.len(), 2);
        let (level, pan) = dump.matrix_level_pan(0x25, 9);
        assert!((level.unwrap() + 1.0).abs() < 1e-6);
        assert!((pan.unwrap() - 0.25).abs() < 1e-6);
        assert!(!dump.matrix_overflow);
    }

    #[test]
    fn packed_matrix_records_seed_volumes_and_pans_usb_h19() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let stream = vec![
            packed(0x3080, 0x1200),
            // Destination pair 0 (even destination 0), source 2:
            // level -6.0 dB, pan -0.25.
            packed(0x2000 | (0 << 6) | 2, 0x7fc4),
            packed(0x2000 | (0 << 6) | 2, 0xffe7),
            // Destination pair 1 (even destination 2), source 2:
            // level -1.5 dB, pan +0.5.
            packed(0x2000 | (2 << 6) | 2, 0x7ff1),
            packed(0x2000 | (2 << 6) | 2, 0x8032),
            // Playback source 8 (input count 8), destination 0:
            // level -65.0 dB, which is off.
            packed(0x2000 | (0 << 6) | 8, 0x7d76),
        ];
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        scene.playbacks.push(PlaybackChannel::new(0, "PB 1", 9));
        scene.inputs[2].volumes[0] = 0.9;
        scene.inputs[2].pans[0] = 33;
        scene.playbacks[0].volumes[0] = 0.7;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!((scene.inputs[2].volumes[0] - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[2].pans[0], -25);
        assert!((scene.inputs[2].volumes[1] - 10f32.powf(-1.5 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[2].pans[1], 50);
        assert_eq!(scene.playbacks[0].volumes[0], 0.0);
    }

    #[test]
    fn packed_matrix_records_seed_odd_destinations_of_a_split_output_pair_usb_h19() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let stream = vec![
            packed(0x3080, 0x1200),
            // Pair 0 even destination 0, source 2: level -6.0 dB,
            // pan -0.25.
            packed(0x2000 | (0 << 6) | 2, 0x7fc4),
            packed(0x2000 | (0 << 6) | 2, 0xffe7),
            // Pair 0 odd destination 1, source 2: level -20.0 dB,
            // pan +0.75.
            packed(0x2000 | (1 << 6) | 2, 0x7f38),
            packed(0x2000 | (1 << 6) | 2, 0x804b),
            // Pair 1 even destination 2, source 2: level -1.5 dB.
            // The pair is linked, so its odd records seed nothing.
            packed(0x2000 | (2 << 6) | 2, 0x7ff1),
            packed(0x2000 | (3 << 6) | 2, 0x7f38),
            // Playback source 8, pair 0 odd destination 1:
            // level -12.0 dB.
            packed(0x2000 | (1 << 6) | 8, 0x7f88),
        ];
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        scene.playbacks.push(PlaybackChannel::new(0, "PB 1", 9));
        scene.settings.output_link = vec![false];
        scene.inputs[2].set_odd_volume(1, Some(0.5));
        scene.inputs[2].set_odd_pan(1, Some(10));
        scene.playbacks[0].volumes[0] = 0.7;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!((scene.inputs[2].volumes[0] - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[2].pans[0], -25);
        assert_eq!(
            scene.inputs[2].odd_volumes[0],
            Some(10f32.powf(-20.0 / 20.0))
        );
        assert_eq!(scene.inputs[2].odd_pans[0], Some(75));
        assert!((scene.inputs[2].send_volume(0, true).unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(scene.inputs[2].send_pan(0, true), Some(75));
        assert!((scene.inputs[2].volumes[1] - 10f32.powf(-1.5 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[2].odd_volumes[1], None);
        assert_eq!(scene.inputs[2].odd_pans[1], None);
        assert_eq!(
            scene.inputs[2].send_volume(1, true),
            scene.inputs[2].volumes.get(1).copied()
        );
        assert_eq!(scene.playbacks[0].volumes[0], 0.7);
        assert!((scene.playbacks[0].send_volume(0, true).unwrap()
            - 10f32.powf(-12.0 / 20.0))
        .abs()
            < 1e-6);
    }

    #[test]
    fn packed_matrix_records_collapse_a_linked_source_pair_ufxp() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        // Source 4, destination pair 3, even destination 6:
        // level -2.5 dB. The destination base rides address bits
        // 0..5 above value bit 15; value bits 13..14 select the
        // row within the base.
        let even_source = 0x4000 | (4 << 6) | 3;
        let odd_source = 0x4000 | (5 << 6) | 3;
        let stream = vec![
            // Even source, base 6 level row: -2.5 dB.
            packed(even_source, 0x1fe7),
            // Even source, base 6 pan row: 40.
            packed(even_source, 0x2028),
            // The odd members carry a different level; neither
            // fills a slot while both pairs are linked by
            // default. Odd source, base 7 level and pan rows.
            packed(odd_source, 0x9fe7),
            packed(odd_source, 0xa028),
            packed(0x3200, 0x3600),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        let mut scene = scene();
        scene.inputs[5].volumes[3] = 0.33;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        // The linked source pair collapses to source 4's cell at
        // the pair's even destination, so both members seed from
        // it.
        assert!((scene.inputs[4].volumes[3] - 10f32.powf(-2.5 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[4].pans[3], 40);
        assert!((scene.inputs[5].volumes[3] - 10f32.powf(-2.5 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.inputs[5].pans[3], 40);
    }

    #[test]
    fn packed_matrix_records_seed_a_playback_source_hm() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let address = 0x7000 | (9 << 4);
        let stream = vec![
            packed(address, 0x07f6),
            packed(address, 0x0819),
            packed(0x3cb6, 0x0e00),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        let mut scene = scene();
        scene.playbacks.push(PlaybackChannel::new(0, "PB 1", 9));
        scene.playbacks.push(PlaybackChannel::new(1, "PB 2", 9));
        scene.playbacks[1].volumes[0] = 0.11;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!((scene.playbacks[1].volumes[0] - 10f32.powf(-1.0 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.playbacks[1].pans[0], 25);
        // Playback sources are not pair-collapsed, so playback 0
        // keeps its unrouted slot.
        assert_eq!(scene.playbacks[0].volumes[0], 0.0);
    }

    #[test]
    fn ucx_word_decode_reads_the_version_word_and_applies_to_a_scene() {
        let mut spec = spec(DumpDecoder::UcxUfx, 0x3d46, 2);
        spec.request = (0x3f99, 0x0812);
        let mut words = HashMap::new();
        words.insert(0x3f00, 0x2a00);
        words.insert(0x3d46, 1);
        words.insert(0x1800, (-9i16) as u16);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 6, 18, 18);
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x2a));
        assert!(dump.raw_stream.is_empty());

        let mut scene = scene();
        scene.outputs[0].volume = 10f32.powf(-1.0 / 20.0);
        let diff = dump.apply_to_scene(&mut scene);
        assert!(
            diff.iter().any(|s| s.contains("output 0 volume")),
            "{diff:?}"
        );
    }

    fn ucx_words(pairs: &[(u16, u16)]) -> HashMap<u16, u16> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn ucx_labels_fields_properties_and_settings() {
        let spec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        let words = ucx_words(&[
            (0x3f00, 0x2a00),
            (0x0007, 300),
            (0x0407, 300),
            (0x0208, 1),
            (0x0008, 1),
            (0x0002, 1),
            (0x0000, 1),
            (0x1200, (-100i16) as u16),
            (0x1201, 50),
            (0x1202, 1),
            (0x1203, (-50i16) as u16),
            (0x1800, (-50i16) as u16),
            (0x3c00, 1),
            (0x3d03, 1),
            (0x3d04, (-20i16) as u16),
            (0x3c24, 10),
            (0x3c26, 250),
            (0x18a0, 0xfc40),
        ]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 6, 18, 18);
        assert_eq!(dump.version, Some(0x2a));
        // Product 6 inputs 0-3 carry register 0x07 in field 5,
        // at its factor 10; inputs 4 and above carry field 4.
        assert_eq!(label_of(&dump, 0x0007), (Some(FieldLabel::Field(5)), Some(30.0)));
        assert_eq!(
            label_of(&dump, 0x0407),
            (Some(FieldLabel::Field(4)), Some(300.0))
        );
        // Product 6 inputs 2-3 carry register 0x08 in field 4.
        assert_eq!(
            label_of(&dump, 0x0208),
            (Some(FieldLabel::Field(4)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x0008),
            (Some(FieldLabel::Field(13)), Some(1.0))
        );
        // Field 0 stores its signed word verbatim.
        assert_eq!(
            label_of(&dump, 0x0002),
            (Some(FieldLabel::Field(0)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x0000),
            (Some(FieldLabel::Field(2)), Some(1.0))
        );
        // Output registers 0 and 1 have no head row.
        assert_eq!(
            label_of(&dump, 0x1200),
            (Some(FieldLabel::OutputVolume), Some(-10.0))
        );
        assert_eq!(
            label_of(&dump, 0x1201),
            (Some(FieldLabel::OutputBalance), Some(0.5))
        );
        assert_eq!(
            label_of(&dump, 0x1202),
            (Some(FieldLabel::Field(2)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x1203),
            (Some(FieldLabel::Field(3)), Some(-5.0))
        );
        assert_eq!(
            label_of(&dump, 0x1800),
            (Some(FieldLabel::OutputVolume), Some(-5.0))
        );
        // Settings rows match by full address. Version 0x2a
        // carries the settings tail: field 62 at `0x3c24` wins
        // over field 63, and field 64 sits at `0x3c26`.
        assert_eq!(
            label_of(&dump, 0x3c00),
            (Some(FieldLabel::Field(44)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x3d03),
            (Some(FieldLabel::Field(26)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x3d04),
            (Some(FieldLabel::Field(31)), Some(-2.0))
        );
        assert_eq!(
            label_of(&dump, 0x3c24),
            (Some(FieldLabel::Field(62)), Some(10.0))
        );
        assert_eq!(
            label_of(&dump, 0x3c26),
            (Some(FieldLabel::Field(64)), Some(2.5))
        );
        let mix = record(&dump, 0x18a0);
        assert_eq!(mix.group, DumpGroup::InputMix);
        assert_eq!(mix.element, Some(0));
        assert_eq!((mix.field, mix.scaled), (None, None));
        let version = record(&dump, 0x3f00);
        assert_eq!(version.group, DumpGroup::Global);
    }

    #[test]
    fn ucx_product4_and_product0x0a_sets_label_by_version() {
        let spec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        // Product 4, version band `0x65..0x77`: the static head
        // applies, field 5 carries factor 1.0, and the settings
        // tail does not apply.
        let words = ucx_words(&[
            (0x3f00, 0x7000),
            (0x0004, 1),
            (0x0005, 30),
            (0x0000, 1),
            (0x3c24, 10),
            (0x3c26, 250),
        ]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 4, 18, 18);
        assert_eq!(
            label_of(&dump, 0x0004),
            (Some(FieldLabel::Field(7)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x0005),
            (Some(FieldLabel::Field(4)), Some(30.0))
        );
        assert_eq!(
            label_of(&dump, 0x0000),
            (Some(FieldLabel::Field(0)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x3c24),
            (Some(FieldLabel::Field(63)), Some(1.0))
        );
        assert_eq!(label_of(&dump, 0x3c26), (None, None));

        // Product 4 above version `0x8b` writes field 6 at
        // register `0x0a`.
        let words = ucx_words(&[(0x3f00, 0x9000), (0x000a, 1), (0x0002, 1)]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 4, 18, 18);
        assert_eq!(
            label_of(&dump, 0x000a),
            (Some(FieldLabel::Field(6)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x0002),
            (Some(FieldLabel::Field(0)), Some(1.0))
        );

        // Product `0x0a` inputs 0-7 carry register `0x07` in
        // field 5; fields 15 and 16 keep register `0xffff`, so
        // registers `0x03` and `0x04` select no input field.
        let words = ucx_words(&[(0x3f00, 0x2000), (0x0007, 300), (0x0003, 1), (0x0004, 1)]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 0x0a, 18, 18);
        assert_eq!(label_of(&dump, 0x0007), (Some(FieldLabel::Field(5)), Some(30.0)));
        assert_eq!(label_of(&dump, 0x0003), (None, None));
        assert_eq!(label_of(&dump, 0x0004), (None, None));
    }

    #[test]
    fn usb_h19_labels_fields_properties_and_settings() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let out0 = 8 << 6;
        let stream = vec![
            packed(0x3080, 0x1200),
            packed(9, 30),
            packed((2 << 6) | 9, 30),
            packed((1 << 6) | 1, (-25i16) as u16),
            packed((1 << 6) | 2, (-7i16) as u16),
            packed(out0, (-100i16) as u16),
            packed(out0 | 1, 50),
            packed(out0 | 2, 12),
            packed(0x3055, 1),
            packed(0x3054, (-20i16) as u16),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        // Product 0x25 inputs 0-1 carry register 9 in field 0x0d.
        assert_eq!(label_of(&dump, 9), (Some(FieldLabel::Field(0x0d)), Some(30.0)));
        assert_eq!(
            label_of(&dump, (2 << 6) | 9),
            (Some(FieldLabel::Field(0x04)), Some(30.0))
        );
        assert_eq!(
            label_of(&dump, (1 << 6) | 1),
            (Some(FieldLabel::Field(0x0b)), Some(-2.5))
        );
        // Field 0 stores its signed word verbatim.
        assert_eq!(
            label_of(&dump, (1 << 6) | 2),
            (Some(FieldLabel::Field(0x00)), Some(-7.0))
        );
        assert_eq!(
            label_of(&dump, out0),
            (Some(FieldLabel::OutputVolume), Some(-10.0))
        );
        assert_eq!(
            label_of(&dump, out0 | 1),
            (Some(FieldLabel::OutputBalance), Some(0.5))
        );
        assert_eq!(
            label_of(&dump, out0 | 2),
            (Some(FieldLabel::Field(0x02)), Some(12.0))
        );
        // Settings field 0x1a is received as a float.
        assert_eq!(
            label_of(&dump, 0x3055),
            (Some(FieldLabel::Field(0x1a)), Some(1.0))
        );
        assert_eq!(
            label_of(&dump, 0x3054),
            (Some(FieldLabel::Field(0x1b)), Some(-2.0))
        );
    }

    #[test]
    fn settings_float_wire_values_follow_the_receive_law() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        // Field 0x1a at address 0x3055: -1 and 0 store 0.0, 1 and
        // 2 store 1.0, and every other wire value stores nothing.
        for (wire, expected) in [
            (0xffffu16, Some(0.0)),
            (0, Some(0.0)),
            (1, Some(1.0)),
            (2, Some(1.0)),
            (3, None),
            ((-2i16) as u16, None),
        ] {
            let stream = vec![packed(0x3080, 0x1200), packed(0x3055, wire)];
            let dump =
                DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
            let expected_label = expected.map(|_| FieldLabel::Field(0x1a));
            assert_eq!(
                label_of(&dump, 0x3055),
                (expected_label, expected),
                "wire value {wire:#x}"
            );
        }
    }

    #[test]
    fn usb_h19_bpfx_and_shared_tail_sets_label_by_product() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let stream = vec![
            packed(0x3080, 0x1200),
            packed(7, 40),
            packed((3 << 6) | 7, 40),
        ];
        let bpfx = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x2b, 8, 8);
        assert_eq!(label_of(&bpfx, 7), (Some(FieldLabel::Field(0x14)), Some(40.0)));
        assert_eq!(
            label_of(&bpfx, (3 << 6) | 7),
            (Some(FieldLabel::Field(0x04)), Some(40.0))
        );

        let tail_stream = vec![
            packed(0x3080, 0x1200),
            packed(5, 11),
            packed(0x20, 13),
            packed(0x3001, 17),
        ];
        let tail = DecodedDump::decode_packed(DumpDecoder::UsbH19, &tail_stream, &spec, 0x22, 8, 8);
        assert_eq!(label_of(&tail, 5), (Some(FieldLabel::Field(0x04)), Some(11.0)));
        assert_eq!(label_of(&tail, 0x20), (Some(FieldLabel::Field(0x16)), Some(13.0)));
        assert_eq!(
            label_of(&tail, 0x3001),
            (Some(FieldLabel::Field(0x22)), Some(17.0))
        );
        let aes = DecodedDump::decode_packed(DumpDecoder::UsbH19, &tail_stream, &spec, 0x26, 8, 8);
        assert_eq!(label_of(&aes, 5), (Some(FieldLabel::Field(0x14)), Some(11.0)));
    }

    #[test]
    fn ufxp_labels_reg9_volume_settings_and_gated_dsp() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let out0 = 12 * 0x30;
        let stream = vec![
            packed(0x3200, 0x3600),
            packed(9, 10),
            packed(8 * 0x30 + 9, 10),
            packed(out0, (-50i16) as u16),
            packed(out0 + 9, 7),
            packed(0x3054, 0),
            packed(0x3426, 250),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 12, 8);
        assert_eq!(label_of(&dump, 9), (Some(FieldLabel::Field(0x04)), Some(10.0)));
        assert_eq!(
            label_of(&dump, 8 * 0x30 + 9),
            (Some(FieldLabel::Field(0x0d)), Some(10.0))
        );
        assert_eq!(
            label_of(&dump, out0),
            (Some(FieldLabel::OutputVolume), Some(-5.0))
        );
        // Version 0x36 > 0x0e installs the tails on product 0x1f.
        assert_eq!(
            label_of(&dump, out0 + 9),
            (Some(FieldLabel::Field(0x34)), Some(7.0))
        );
        assert_eq!(
            label_of(&dump, 0x3054),
            (Some(FieldLabel::Field(0x1a)), Some(0.0))
        );
        assert_eq!(
            label_of(&dump, 0x3426),
            (Some(FieldLabel::Field(0x36)), Some(2.5))
        );
    }

    #[test]
    fn ufxp_product_0x28_register_increments_apply() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let out0 = 8 * 0x30;
        let stream = vec![
            packed(0x3200, 0x3600),
            packed(5, 100),
            packed(13, 8),
            packed(out0 + 9, 21),
            packed(out0 + 10, 7),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x28, 8, 8);
        // Input entry 4 (field 0x10) moves from register 4 to 5.
        assert_eq!(label_of(&dump, 5), (Some(FieldLabel::Field(0x10)), Some(100.0)));
        // Every loop entry moves by one: field 0x15 sits at register 13.
        assert_eq!(label_of(&dump, 13), (Some(FieldLabel::Field(0x15)), Some(8.0)));
        // Output entry 6 (field 0x04) moves from register 8 to 9.
        assert_eq!(
            label_of(&dump, out0 + 9),
            (Some(FieldLabel::Field(0x04)), Some(21.0))
        );
        // The gated tails carry field 0x34 at register 0x0a.
        assert_eq!(
            label_of(&dump, out0 + 10),
            (Some(FieldLabel::Field(0x34)), Some(7.0))
        );
    }

    #[test]
    fn hm_gated_settings_and_version_gated_dsp_apply() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let early = vec![
            packed(0x3cb6, 0x0e00),
            packed(0x3b60 + 152, 10),
            packed(0x4000, 250),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &early, &spec, 8, 8, 8);
        // Version < 0x35 installs field 0x11 at register 152, factor 0.5.
        assert_eq!(
            label_of(&dump, 0x3b60 + 152),
            (Some(FieldLabel::Field(0x11)), Some(20.0))
        );
        assert_eq!(label_of(&dump, 0x4000), (None, None));

        let out0 = 8 * 0x26;
        let late = vec![
            packed(0x3cb6, 0x3500),
            packed(0x4000, 250),
            packed(out0 + 6, 9),
            packed(out0 + 7, 50),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &late, &spec, 8, 8, 8);
        assert_eq!(
            label_of(&dump, 0x4000),
            (Some(FieldLabel::Field(0x36)), Some(2.5))
        );
        assert_eq!(
            label_of(&dump, out0 + 6),
            (Some(FieldLabel::Field(0x34)), Some(9.0))
        );
        assert_eq!(
            label_of(&dump, out0 + 7),
            (Some(FieldLabel::Field(0x05)), Some(0.5))
        );
    }

    #[test]
    fn flag_bit0_fields_carry_no_word_at_or_above_the_threshold() {
        // UsbH19: element 8 and above (field 5 at register 8).
        let bspec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let stream = vec![
            packed(0x3080, 0x1200),
            packed((7 << 6) | 8, 50),
            packed((8 << 6) | 8, 50),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &bspec, 0x25, 16, 8);
        assert_eq!(
            label_of(&dump, (7 << 6) | 8),
            (Some(FieldLabel::Field(5)), Some(5.0))
        );
        assert_eq!(label_of(&dump, (8 << 6) | 8), (None, None));

        // UfxP: element 12 and above.
        let uspec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let stream = vec![
            packed(0x3200, 0x3600),
            packed(11 * 0x30 + 8, 50),
            packed(12 * 0x30 + 8, 50),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &uspec, 0x1f, 16, 8);
        assert_eq!(
            label_of(&dump, 11 * 0x30 + 8),
            (Some(FieldLabel::Field(5)), Some(5.0))
        );
        assert_eq!(label_of(&dump, 12 * 0x30 + 8), (None, None));

        // Hm product 8: elements 0-1 only (field 5 at register 5);
        // product 7: no element carries the field.
        let hspec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let stream = vec![
            packed(0x3cb6, 0x3500),
            packed(1 * 0x26 + 5, 50),
            packed(2 * 0x26 + 5, 50),
            packed(5, 50),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &hspec, 8, 8, 8);
        assert_eq!(
            label_of(&dump, 1 * 0x26 + 5),
            (Some(FieldLabel::Field(5)), Some(5.0))
        );
        assert_eq!(label_of(&dump, 2 * 0x26 + 5), (None, None));
        assert_eq!(
            label_of(&dump, 5),
            (Some(FieldLabel::Field(5)), Some(5.0))
        );
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &hspec, 7, 8, 8);
        assert_eq!(label_of(&dump, 5), (None, None));

        // UcxUfx product 6: element 8 and above (field 4 at register 7).
        let xspec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        let words = ucx_words(&[(0x3f00, 0x2a00), (0x0707, 300), (0x0807, 300)]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &xspec, 6, 18, 18);
        assert_eq!(
            label_of(&dump, 0x0707),
            (Some(FieldLabel::Field(4)), Some(300.0))
        );
        assert_eq!(label_of(&dump, 0x0807), (None, None));

        // UcxUfx product 4: element 12 and above.
        let words = ucx_words(&[(0x3f00, 0x9000), (0x0b07, 30), (0x0c07, 30)]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &xspec, 4, 18, 18);
        assert_eq!(
            label_of(&dump, 0x0b07),
            (Some(FieldLabel::Field(5)), Some(30.0))
        );
        assert_eq!(label_of(&dump, 0x0c07), (None, None));
    }

    #[test]
    fn usb_h19_output_dsp_bytepair_and_global_ranges_classify() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let stream = vec![
            packed(0x3080, 0x1c00),
            packed(0x35d0, 250),
            packed(0x3180, 1),
            packed(0x3380, 2),
            packed(0x3086, 3),
            packed(0x3580, 4),
            packed(0x3282, 5),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let dsp = record(&dump, 0x35d0);
        assert_eq!(dsp.group, DumpGroup::OutputDsp);
        assert_eq!((dsp.element, dsp.register), (Some(0), Some(0)));
        assert_eq!(
            (dsp.field, dsp.scaled),
            (Some(FieldLabel::Field(0x36)), Some(2.5))
        );
        assert_eq!(record(&dump, 0x3180).group, DumpGroup::BytePair);
        assert_eq!(record(&dump, 0x3380).group, DumpGroup::BytePair);
        let global = record(&dump, 0x3086);
        assert_eq!(global.group, DumpGroup::Global);
        assert_eq!(global.register, Some(6));
        let recording = record(&dump, 0x3580);
        assert_eq!(recording.group, DumpGroup::Recording);
        assert_eq!(recording.register, Some(0));
        assert_eq!(record(&dump, 0x3282).group, DumpGroup::Other);
    }

    #[test]
    fn ufxp_recording_range_classifies_and_product28_reg10_remaps() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let stream = vec![
            packed(0x3200, 0x3600),
            packed(0x332b, 1),
            packed(0x332c, 1),
            packed(0x33f3, 1),
            packed(0x33f4, 2),
            packed(8 * 0x30 + 10, 10),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x28, 16, 8);
        // The two byte-pair arrays restart their register
        // numbering at their own bases.
        assert_eq!(record(&dump, 0x332b).register, Some(0xc7));
        assert_eq!(record(&dump, 0x332c).register, Some(0));
        assert_eq!(record(&dump, 0x33f3).group, DumpGroup::BytePair);
        let recording = record(&dump, 0x33f4);
        assert_eq!(recording.group, DumpGroup::Recording);
        assert_eq!(recording.register, Some(0));
        // Product 0x28 carries field 4 at register 10; inputs 8 and
        // above remap it to field 0x0d.
        assert_eq!(
            label_of(&dump, 8 * 0x30 + 10),
            (Some(FieldLabel::Field(0x0d)), Some(10.0))
        );
    }

    #[test]
    fn receive_remap_scopes_by_product() {
        // UsbH19: the field-4 word at inputs 0-1 retargets on
        // products 0x24/0x25 (field 0x0d) and 0x2b (field 0x14).
        let uspec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let words_at = |product: u32, element: u16, register: u16| {
            let stream = vec![
                packed(0x3080, 0x1200),
                packed((element << 6) | register, 7),
            ];
            let dump =
                DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &uspec, product, 16, 8);
            label_of(&dump, (element << 6) | register).0
        };
        assert_eq!(words_at(0x24, 1, 5), Some(FieldLabel::Field(0x0d)));
        assert_eq!(words_at(0x24, 2, 5), Some(FieldLabel::Field(4)));
        assert_eq!(words_at(0x25, 1, 9), Some(FieldLabel::Field(0x0d)));
        assert_eq!(words_at(0x25, 2, 9), Some(FieldLabel::Field(4)));
        assert_eq!(words_at(0x2b, 0, 7), Some(FieldLabel::Field(0x14)));
        assert_eq!(words_at(0x2b, 2, 7), Some(FieldLabel::Field(4)));

        // UcxUfx product 4: register 0x07 at inputs 8-11 is
        // field 5; the other inputs carry field 4.
        let xspec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        let label_at = |product: u32, version: u16, element: u16, register: u16| {
            let words = ucx_words(&[
                (0x3f00, version),
                ((element << 8) | register, 30),
            ]);
            let dump = DecodedDump::decode_words(
                DumpDecoder::UcxUfx,
                words,
                &xspec,
                product,
                18,
                18,
            );
            label_of(&dump, (element << 8) | register)
        };
        assert_eq!(
            label_at(4, 0x9000, 8, 0x07),
            (Some(FieldLabel::Field(5)), Some(30.0))
        );
        assert_eq!(
            label_at(4, 0x9000, 7, 0x07),
            (Some(FieldLabel::Field(4)), Some(30.0))
        );
        // UcxUfx register 0x08: field 13 retargets to field 4 at
        // product 6 inputs 2-3 and product 0x0a inputs 0-7.
        assert_eq!(
            label_at(6, 0x2000, 2, 0x08),
            (Some(FieldLabel::Field(4)), Some(30.0))
        );
        assert_eq!(
            label_at(6, 0x2000, 4, 0x08),
            (Some(FieldLabel::Field(13)), Some(30.0))
        );
        assert_eq!(
            label_at(0x0a, 0x2000, 7, 0x08),
            (Some(FieldLabel::Field(4)), Some(30.0))
        );
        assert_eq!(
            label_at(0x0a, 0x2000, 8, 0x08),
            (Some(FieldLabel::Field(13)), Some(30.0))
        );
    }

    #[test]
    fn packed_seeding_populates_usb_h19_scene_from_labeled_records() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let neg = |v: i16| v as u16;
        let stream = vec![
            packed(0x3080, 0x1200),
            // Input 0: mute (reg 0), FX send (reg 1), link (reg 2),
            // MS (reg 6), preamp gain (reg 8): 21.5 dB rounds to 22.
            packed(0 << 6 | 0, 1),
            packed(0 << 6 | 1, neg(-100)),
            packed(0 << 6 | 2, 1),
            packed(0 << 6 | 6, 1),
            packed(0 << 6 | 8, 215),
            // Input 1 phase (reg 7).
            packed(1 << 6 | 7, 1),
            // Input 2: record (reg 3), Inst (reg 0x0b), link off.
            packed(2 << 6 | 3, 1),
            packed(2 << 6 | 0x0b, 1),
            packed(2 << 6 | 2, 0),
            // Input 0 AutoSet (reg 0x0a).
            packed(0 << 6 | 0x0a, 1),
            // Output 0 (element 8): volume (reg 0) -10 dB, mute
            // (reg 2), FX return (reg 3) -20 dB, link (reg 4),
            // MS (reg 5). Output 1 phase (reg 8).
            packed(8 << 6 | 0, neg(-100)),
            packed(8 << 6 | 2, 1),
            packed(8 << 6 | 3, neg(-200)),
            packed(8 << 6 | 4, 0),
            packed(8 << 6 | 5, 1),
            packed(9 << 6 | 8, 1),
            // Settings: output-mute-enable off, Dim active at -20 dB.
            packed(0x3053, 0),
            packed(0x3055, 1),
            packed(0x3054, neg(-200)),
            // Reverb on, wire algorithm 4, room scale 1.5, time
            // 2.0 s, width 0.52. Echo on, delay 0.6 s, width 0.25.
            packed(0x3000, 1),
            packed(0x3001, 4),
            packed(0x3004, 150),
            packed(0x3009, 20),
            packed(0x300d, 52),
            packed(0x3014, 1),
            packed(0x3016, 600),
            packed(0x301a, 25),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        scene.settings.reverb = Some(Reverb::default());
        scene.settings.echo = Some(Echo::default());
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(scene.inputs[0].mute);
        assert_eq!(scene.inputs[0].fx_send_db, -10.0);
        assert_eq!(scene.inputs[0].gain, Some(22));
        assert!(scene.inputs[0].autoset);
        assert!(scene.inputs[0].ms_proc);
        assert!(scene.inputs[1].phase);
        assert!(scene.inputs[2].record);
        assert!(scene.inputs[2].instrument);
        assert_eq!(scene.settings.input_pair_link, vec![true, false]);
        assert!(scene.outputs[0].mute);
        assert!((scene.outputs[0].volume - 10f32.powf(-10.0 / 20.0)).abs() < 1e-6);
        assert_eq!(scene.outputs[0].fx_return_db, -20.0);
        assert!(scene.outputs[0].ms_proc);
        assert!(scene.outputs[1].phase_r);
        assert_eq!(scene.settings.output_link, vec![false]);
        assert!(!scene.settings.output_mute_enable);
        assert!(scene.settings.dim);
        assert_eq!(scene.settings.dim_amount_db, -20.0);
        let reverb = scene.settings.reverb.unwrap();
        assert!(reverb.on);
        // Wire 4 in the current generation is leaf 7.
        assert_eq!(reverb.kind, 7);
        assert_eq!(reverb.room_scale, 1.5);
        assert_eq!(reverb.room_scale_by_kind[7], 1.5);
        assert_eq!(reverb.reverb_time_ds, 20);
        assert_eq!(reverb.width, 52.0);
        let echo = scene.settings.echo.unwrap();
        assert!(echo.on);
        assert_eq!(echo.delay_ms, 600);
        assert_eq!(echo.width, 25.0);
    }

    #[test]
    fn legacy_generation_dump_seeds_the_high_room_scale_table() {
        // UCX at DSP SW 24 (legacy generation): the room-scale table is
        // reseeded with the high variant before the current kind's entry
        // is overwritten from the dump word. Wire 1 is leaf 1 here.
        let mut words = HashMap::new();
        words.insert(0x3f00u16, 24u16 << 8);
        words.insert(0x3c01u16, 1u16);
        words.insert(0x3c04u16, 175u16);
        let mut reverb = Reverb::default();
        apply_reverb(&words, &mut reverb);
        assert_eq!(reverb.kind, 1);
        assert_eq!(reverb.room_scale_by_kind[1], 1.75);
        assert_eq!(reverb.room_scale_by_kind[2], 3.0);
        assert_eq!(reverb.room_scale_by_kind[7], 3.0);
        assert_eq!(reverb.room_scale_by_kind[12], 3.0);
    }

    #[test]
    fn current_generation_dump_seeds_the_low_room_scale_table() {
        // UCX at DSP SW 26 (current generation): wire 4 is leaf 7; the
        // table is the low variant apart from the dumped kind's entry.
        let mut words = HashMap::new();
        words.insert(0x3f00u16, 26u16 << 8);
        words.insert(0x3c01u16, 4u16);
        words.insert(0x3c04u16, 150u16);
        let mut reverb = Reverb::default();
        apply_reverb(&words, &mut reverb);
        assert_eq!(reverb.kind, 7);
        assert_eq!(reverb.room_scale_by_kind[7], 1.5);
        assert_eq!(reverb.room_scale_by_kind[1], 2.0);
        assert_eq!(reverb.room_scale_by_kind[12], 2.0);
    }

    #[test]
    fn legacy_packed_dump_seeds_the_high_room_scale_table() {
        // UFX (product 4) before version 160: legacy generation.
        let mut effects = HashMap::new();
        effects.insert(0x2du16, 1.0f32);
        effects.insert(0x34u16, 1.75f32);
        let mut reverb = Reverb::default();
        apply_packed_reverb(&effects, 4, Some(159), &mut reverb);
        assert_eq!(reverb.room_scale_by_kind[1], 1.75);
        assert_eq!(reverb.room_scale_by_kind[2], 3.0);
        assert_eq!(reverb.room_scale_by_kind[12], 3.0);
    }

    #[test]
    fn packed_seeding_populates_loop_dsp_from_labeled_records() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let neg = |v: i16| v as u16;
        // Input 0 loop registers (UCX II loop table): LC enable
        // 0x0c, LC frequency 0x0d, LC slope 0x0e, EQ enable 0x0f,
        // band 1 type 0x10, band 1 gain 0x11, band 1 frequency
        // 0x12, band 1 Q 0x13, band 2 gain 0x14, band 2 frequency
        // 0x15, band 2 Q 0x16, band 3 type 0x17, band 3 gain
        // 0x18, band 3 frequency 0x19, band 3 Q 0x1a, dynamics
        // enable 0x1b, dynamics gain 0x1c, attack 0x1d, release
        // 0x1e, compressor threshold 0x1f, compressor ratio 0x20,
        // expander threshold 0x21, expander ratio 0x22, AutoLevel
        // enable 0x23, AutoLevel max gain 0x24, AutoLevel
        // headroom 0x25, AutoLevel rise 0x26.
        let mut stream = vec![packed(0x3080, 0x1200)];
        for (register, value) in [
            (0x0cu16, 1u16),
            (0x0d, 120),
            (0x0e, 2),
            (0x0f, 1),
            (0x10, 1),
            (0x11, 30),
            (0x12, 100),
            (0x13, 10),
            (0x14, neg(-15)),
            (0x15, 1000),
            (0x16, 7),
            (0x17, 2),
            (0x18, 0),
            (0x19, 5000),
            (0x1a, 7),
            (0x1b, 1),
            (0x1c, 90),
            (0x1d, 5),
            (0x1e, 250),
            (0x1f, neg(-300)),
            (0x20, 40),
            (0x21, neg(-600)),
            (0x22, 20),
            (0x23, 1),
            (0x24, 120),
            (0x25, 60),
            (0x26, 99),
        ] {
            stream.push(packed(0 << 6 | register, value));
        }
        // Output 0 (element 8): EQ enable (register 0x0f) and
        // dynamics gain (register 0x1c) 9 dB.
        stream.push(packed(8 << 6 | 0x0f, 1));
        stream.push(packed(8 << 6 | 0x1c, 90));
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        scene.inputs[0].eq = Some(InputEq::factory());
        scene.inputs[0].dynamics = Some(Dynamics::default());
        scene.outputs[0].eq = Some(InputEq::factory());
        scene.outputs[0].dynamics = Some(Dynamics::default());
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        let eq = scene.inputs[0].eq.unwrap();
        assert!(eq.low_cut_enabled);
        assert_eq!(eq.low_cut_freq_hz, 120);
        assert_eq!(eq.low_cut_slope_db_oct, 18);
        assert!(eq.enabled);
        assert_eq!(eq.bands[0].band_type, EqBandType::LowShelf);
        assert!((eq.bands[0].gain_db - 3.0).abs() < 0.01);
        assert_eq!(eq.bands[0].freq_hz, 100);
        assert!((eq.bands[0].q - 1.0).abs() < 0.01);
        assert!((eq.bands[1].gain_db + 1.5).abs() < 0.01);
        assert_eq!(eq.bands[1].freq_hz, 1000);
        assert!((eq.bands[1].q - 0.7).abs() < 0.01);
        assert_eq!(eq.bands[2].band_type, EqBandType::LowPass);
        assert!((eq.bands[2].gain_db).abs() < 0.01);
        assert_eq!(eq.bands[2].freq_hz, 5000);
        assert!((eq.bands[2].q - 0.7).abs() < 0.01);
        let dyn_ = scene.inputs[0].dynamics.unwrap();
        assert!(dyn_.on);
        assert!((dyn_.gain_db - 9.0).abs() < 0.01);
        assert_eq!(dyn_.attack_ms, 5);
        assert_eq!(dyn_.release_ms, 250);
        assert!((dyn_.comp_threshold_db + 30.0).abs() < 0.01);
        assert!((dyn_.comp_ratio - 4.0).abs() < 0.01);
        assert!((dyn_.exp_threshold_db + 60.0).abs() < 0.01);
        assert!((dyn_.exp_ratio - 2.0).abs() < 0.01);
        assert!(dyn_.auto_level);
        assert!((dyn_.auto_max_gain_db - 12.0).abs() < 0.01);
        assert!((dyn_.auto_headroom_db - 6.0).abs() < 0.01);
        assert!((dyn_.auto_rise_s - 9.9).abs() < 0.01);
        assert!(scene.outputs[0].eq.unwrap().enabled);
        assert!(
            (scene.outputs[0].dynamics.unwrap().gain_db - 9.0).abs() < 0.01
        );
    }

    #[test]
    fn packed_seeding_populates_roomeq_from_output_dsp_records() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        // Output element 0 registers (block base 0x35d0, stride
        // 0x20): register 0 is field 0x36, register 1 the RoomEQ
        // enable (field 0x35), register 2 the band 1 type (field
        // 0x52), registers 3..5 band 1 gain/frequency/Q (fields
        // 0x39/0x37/0x38), register 24 the band 8 type (field
        // 0x53), registers 28..31 the band 9 type/frequency/Q
        // (fields 0x54/0x4f/0x50). The version word 0x1c passes
        // the output-DSP block gate for product 0x25.
        let base = 0x35d0u16;
        let stream = vec![
            packed(0x3080, 0x1c00),
            packed(base + 1, 1),
            packed(base + 2, 1),
            packed(base + 3, 30),
            packed(base + 4, 100),
            packed(base + 5, 7),
            packed(base + 24, 2),
            packed(base + 28, 1),
            packed(base + 30, 8000),
            packed(base + 31, 14),
            // Element 1 carries only a disabled enable.
            packed(base + (1 << 5) + 1, 0),
        ];
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        let room = scene.outputs[0].roomeq.expect("roomeq seeded");
        assert!(room.enabled);
        assert!((room.bands[0].gain_db - 3.0).abs() < 0.01);
        assert_eq!(room.bands[0].freq_hz, 100);
        assert!((room.bands[0].q - 0.7).abs() < 0.01);
        assert_eq!(room.bands[0].type_code, Some(1));
        assert_eq!(room.bands[7].type_code, Some(2));
        assert_eq!(room.bands[8].freq_hz, 8000);
        assert!((room.bands[8].q - 1.4).abs() < 0.01);
        assert_eq!(room.bands[8].type_code, Some(1));
        assert_eq!(room.bands[1].type_code, None);
        let room1 = scene.outputs[1].roomeq.expect("roomeq seeded");
        assert!(!room1.enabled);
        assert!(scene.outputs[2].roomeq.is_none());
    }

    #[test]
    fn packed_seeding_populates_ufxp_scene_from_labeled_records() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let neg = |v: i16| v as u16;
        let stream = vec![
            packed(0x3200, 0x3600),
            // Input 0: mute (reg 0), link (reg 2).
            packed(0 * 0x30 + 0, 1),
            packed(0 * 0x30 + 2, 1),
            // Input 1: preamp gain (reg 8) 21.5 dB rounds to 22.
            packed(1 * 0x30 + 8, 215),
            // Output 0 (element 8): volume (reg 0) -10 dB.
            // Output 1 phase (reg 7).
            packed(8 * 0x30 + 0, neg(-100)),
            packed(9 * 0x30 + 7, 1),
            // Settings: output-mute-enable (reg 0x52) off, Dim
            // active (reg 0x54), dim amount (reg 0x53) -20 dB.
            packed(0x3052, 0),
            packed(0x3054, 1),
            packed(0x3053, neg(-200)),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        let mut scene = scene();
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(scene.inputs[0].mute);
        assert_eq!(scene.settings.input_pair_link, vec![true]);
        assert_eq!(scene.inputs[1].gain, Some(22));
        assert!((scene.outputs[0].volume - 10f32.powf(-10.0 / 20.0)).abs() < 1e-6);
        assert!(scene.outputs[1].phase_r);
        assert!(!scene.settings.output_mute_enable);
        assert!(scene.settings.dim);
        assert_eq!(scene.settings.dim_amount_db, -20.0);
    }

    #[test]
    fn packed_seeding_applies_the_hm_fx_send_suppression() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let neg = |v: i16| v as u16;
        let stream = vec![
            packed(0x3cb6, 0x0e00),
            // Input 0: mute (reg 0); FX send (reg 1) at 0 dB.
            packed(0 * 0x26 + 0, 1),
            packed(0 * 0x26 + 1, 0),
            // Input 1: FX send at -65 dB.
            packed(1 * 0x26 + 1, neg(-650)),
            // Input 2: FX send at -10 dB.
            packed(2 * 0x26 + 1, neg(-100)),
            // Input 3: phase (reg 4). Input 1: preamp gain
            // (reg 5) 30 dB; on product 8 a flag-bit-0 field
            // carries a word only at elements 0 and 1.
            packed(3 * 0x26 + 4, 1),
            packed(1 * 0x26 + 5, 300),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        let mut scene = scene();
        scene.inputs[0].fx_send_db = -0.02;
        scene.inputs[1].fx_send_db = -70.0;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(scene.inputs[0].mute);
        // Both values above -0.05, and both at or below -65.0:
        // the Hm receiver stores neither word.
        assert_eq!(scene.inputs[0].fx_send_db, -0.02);
        assert_eq!(scene.inputs[1].fx_send_db, -70.0);
        assert_eq!(scene.inputs[2].fx_send_db, -10.0);
        assert!(scene.inputs[3].phase);
        assert_eq!(scene.inputs[1].gain, Some(30));
    }

    #[test]
    fn packed_seeding_populates_reflevel_phantom_and_balance_usb_h19() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let neg = |v: i16| v as u16;
        let stream = vec![
            packed(0x3080, 0x1200),
            // Inputs 0-1 carry register 9 in field `0x0d` (48 V)
            // on product `0x25`.
            packed(0 << 6 | 9, 1),
            packed(1 << 6 | 9, 0),
            // Inputs 2 and above carry register 9 in field `0x04`
            // (the reference-level code).
            packed(2 << 6 | 9, 2),
            packed(3 << 6 | 9, 1),
            // Output 0 (element 8): balance (register 1) -30,
            // reference level (register 9, field `0x04`) code 3.
            // Output 1 (element 9): balance value 150 clamps to
            // +100.
            packed(8 << 6 | 1, neg(-30)),
            packed(8 << 6 | 9, 3),
            packed(9 << 6 | 1, 150),
        ];
        let dump =
            DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        let mut scene = scene();
        scene.inputs[1].phantom = true;
        scene.inputs[3].level = Some(InputLevel::Minus10dBV);
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(scene.inputs[0].phantom);
        assert!(!scene.inputs[1].phantom);
        assert_eq!(scene.inputs[2].ref_level, 2);
        assert_eq!(scene.inputs[2].level, Some(InputLevel::LoGain));
        assert_eq!(scene.inputs[3].ref_level, 1);
        assert_eq!(scene.inputs[3].level, Some(InputLevel::Plus4dBu));
        assert_eq!(scene.outputs[0].balance, -30);
        assert_eq!(scene.outputs[0].ref_level, 3);
        assert_eq!(scene.outputs[1].balance, 100);

        // Product `0x2b` carries register 7 on inputs 0-1 in
        // field `0x14` (pad).
        let pad_stream = vec![packed(0x3080, 0x1200), packed(0 << 6 | 7, 1)];
        let pad_dump =
            DecodedDump::decode_packed(DumpDecoder::UsbH19, &pad_stream, &spec, 0x2b, 8, 8);
        let mut pad_scene = scene.clone();
        pad_scene.inputs[0].phantom = false;
        let diff = pad_dump.apply_to_scene(&mut pad_scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(pad_scene.inputs[0].pad);
        assert!(!pad_scene.inputs[0].phantom);
    }

    #[test]
    fn packed_seeding_populates_reflevel_and_phantom_ufxp() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let stream = vec![
            packed(0x3200, 0x3600),
            // Inputs 0-7 carry register 9 in field `0x04` (the
            // reference-level code).
            packed(0 * 0x30 + 9, 1),
            // Inputs 8 and above carry register 9 in field `0x0d`
            // (48 V).
            packed(8 * 0x30 + 9, 1),
            packed(11 * 0x30 + 9, 0),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 12, 8);
        let mut scene = scene();
        scene.inputs[11].phantom = true;
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(scene.inputs[0].ref_level, 1);
        assert_eq!(scene.inputs[0].level, Some(InputLevel::Plus4dBu));
        assert!(scene.inputs[8].phantom);
        assert!(!scene.inputs[11].phantom);
    }

    #[test]
    fn packed_seeding_populates_phantom_hm() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        let stream = vec![
            packed(0x3cb6, 0x0e00),
            // Field `0x0d` (48 V) sits at register 6. On product
            // 8 a flag-bit-0 field carries a word only at
            // elements 0 and 1, so input 2 keeps its slot.
            packed(0 * 0x26 + 6, 1),
            packed(1 * 0x26 + 6, 1),
            packed(2 * 0x26 + 6, 1),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        let mut scene = scene();
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert!(scene.inputs[0].phantom);
        assert!(scene.inputs[1].phantom);
        assert!(!scene.inputs[2].phantom);
    }

    #[test]
    fn packed_seeding_populates_width_playchan_tails_delay_and_settings_ufxp() {
        let spec = spec(DumpDecoder::UfxP, 0x3200, 0);
        let neg = |v: i16| v as u16;
        let stream = vec![
            packed(0x3200, 0x3600),
            // Input 0: width (register 5, factor 100.0) -0.5,
            // play-channel (register 4) 3.
            packed(0 * 0x30 + 5, neg(-50)),
            packed(0 * 0x30 + 4, 3),
            // Output 0 (element 8): play-channel (register 6) 2,
            // crossfeed tail (register 9) code 4, gain tail
            // (register 0x0a, factor 100.0) 1.5.
            packed(8 * 0x30 + 6, 2),
            packed(8 * 0x30 + 9, 4),
            packed(8 * 0x30 + 0x0a, 150),
            // Output-DSP delay for output 0 (register 0,
            // factor 100.0): 2.5 ms.
            packed(0x3426, 250),
            // Settings: Main Mono (register 0x51) on, recall
            // volume (register 0x55, factor 10.0) -12 dB.
            packed(0x3051, 1),
            packed(0x3055, neg(-120)),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UfxP, &stream, &spec, 0x1f, 8, 8);
        let mut scene = scene();
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(scene.inputs[0].width, -0.5);
        assert_eq!(scene.inputs[0].play_channel, 3);
        assert_eq!(scene.outputs[0].play_channel, 2);
        assert_eq!(scene.outputs[0].crossfeed, 4);
        assert_eq!(scene.outputs[0].gain_value, 1.5);
        assert_eq!(scene.outputs[0].delay_ms, 2.5);
        assert!(scene.settings.mono);
        assert_eq!(scene.settings.recall_db, -12.0);
    }

    #[test]
    fn packed_seeding_populates_main_out_hm() {
        let spec = spec(DumpDecoder::Hm, 0x3cb6, 0);
        // Gated settings register `0x98` (field `0x11`, factor
        // 0.5) at address `0x3b60 + 0x98`. Wire 1 is output
        // channel 2, pair 1.
        let stream = vec![packed(0x3cb6, 0x0e00), packed(0x3bf8, 1)];
        let dump = DecodedDump::decode_packed(DumpDecoder::Hm, &stream, &spec, 8, 8, 8);
        let mut scene = scene();
        scene.settings.main_out = Some(0);
        let diff = dump.apply_to_scene(&mut scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(scene.settings.main_out, Some(1));

        // A negative wire value carries no assignment.
        let none_stream = vec![packed(0x3cb6, 0x0e00), packed(0x3bf8, 0xffff)];
        let none_dump =
            DecodedDump::decode_packed(DumpDecoder::Hm, &none_stream, &spec, 8, 8, 8);
        let mut none_scene = scene.clone();
        none_scene.settings.main_out = Some(2);
        let diff = none_dump.apply_to_scene(&mut none_scene);
        assert!(diff.is_empty(), "{diff:?}");
        assert_eq!(none_scene.settings.main_out, None);
    }

    #[test]
    fn ucx_product0x0a_reg7_above_input7_is_dropped_and_bytepairs_classify() {
        let spec = spec(DumpDecoder::UcxUfx, 0x3d46, 0);
        let words = ucx_words(&[
            (0x3f00, 0x2000),
            (0x0007, 300),
            (0x0807, 300),
            (0x3f10, 0x7070),
            (0x3f50, 0),
            (0x3f32, 1),
        ]);
        let dump = DecodedDump::decode_words(DumpDecoder::UcxUfx, words, &spec, 0x0a, 18, 18);
        assert_eq!(label_of(&dump, 0x0007), (Some(FieldLabel::Field(5)), Some(30.0)));
        assert_eq!(label_of(&dump, 0x0807), (None, None));
        assert_eq!(record(&dump, 0x3f10).group, DumpGroup::BytePair);
        assert_eq!(record(&dump, 0x3f50).group, DumpGroup::BytePair);
        let recording = record(&dump, 0x3f32);
        assert_eq!(recording.group, DumpGroup::Recording);
        assert_eq!(recording.register, Some(0));
    }

    #[test]
    fn packed_words_label_under_the_set_active_at_their_last_occurrence() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let out_tail = (8 << 6) | 10;
        let stream = vec![
            packed(0x3080, 0x1200),
            packed(out_tail, 7),
            packed(0x35d0, 250),
            packed(0x3080, 0x1c00),
            packed(0x35d0, 250),
        ];
        let dump = DecodedDump::decode_packed(DumpDecoder::UsbH19, &stream, &spec, 0x25, 8, 8);
        assert_eq!(dump.version, Some(0x1c));
        // Only before the change to version 0x1c: the old set has
        // no output tail at register 10, so it stays unlabeled.
        assert_eq!(label_of(&dump, out_tail), (None, None));
        // Repeated after the change: labeled under the new set.
        assert_eq!(
            (record(&dump, 0x35d0).field, record(&dump, 0x35d0).scaled),
            (Some(FieldLabel::Field(0x36)), Some(2.5))
        );
    }

    #[test]
    fn an_incomplete_dump_is_not_complete() {
        let spec = spec(DumpDecoder::UsbH19, 0x3080, 0);
        let dump = DecodedDump::decode_packed(
            DumpDecoder::UsbH19,
            &[packed(0x0040, 1)],
            &spec,
            0x25,
            8,
            8,
        );
        assert!(!dump.complete);
    }
}
