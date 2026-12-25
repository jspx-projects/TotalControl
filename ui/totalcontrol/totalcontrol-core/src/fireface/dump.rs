//! Decode the UCX full state dump into scene fields.
//!
//! The dump is requested with `0x3f99 = 0x0812`; see
//! `docs/spec/FIREFFACE-UCX-PROTOCOL-SPEC.md`, appendix A.

use std::collections::HashMap;

use crate::channel::{
    Dynamics, Echo, EqBandType, InputEq, InputLevel, Reverb,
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
        10f32.powf(db / 20.0)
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

fn apply_reverb(words: &HashMap<u16, u16>, reverb: &mut Reverb) {
    let get = |addr: u16| words.get(&addr).copied();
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
    use crate::channel::{ChannelType, InputChannel, InputEq, OutputChannel};
    use std::collections::HashMap;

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
}
