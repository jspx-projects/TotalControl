//! Recording device: setter closures run against it and become link
//! records or actions.  Shared by the GUI link client (Mirror setter
//! closures) and the TCS surface translators (OSC/MIDI messages).

use totalcontrol_core::channel::{EqBandType, InputEq, Sensitivity};
use totalcontrol_core::{
    ChannelId, DeviceSettings, Dynamics, Echo, Error, InputChannel, InputLevel, MockDevice,
    OutputChannel, PlaybackChannel, Reverb, RmeDevice, Scene, TalkbackConfig,
};

/// One non-record intent captured from a Mirror setter closure.
pub enum RecorderAction {
    AudioSetting(serde_json::Value),
    Trim { block: u8, index: usize, db: f32 },
    RecallAmount { db: f32 },
    Scene(Box<Scene>),
    ResetCode(i64),
}

/// A recording `RmeDevice`: setters delegate to an inner mock and
/// translate into link records or actions.  Getters read the mock.
pub struct Recorder {
    inner: MockDevice,
    pub records: Vec<crate::record::Record>,
    pub actions: Vec<RecorderAction>,
    /// Current cell flag words by (wire dest byte, source, playback),
    /// seeded from the served records so a solo toggle merges bit 6
    /// into the stored word instead of clobbering group bits with a
    /// literal 64/0.
    cell_flags: std::collections::HashMap<(u8, u8, bool), i32>,
}

fn kind_block(channel: totalcontrol_core::ChannelId) -> (u8, usize) {
    use totalcontrol_core::ChannelId;
    match channel {
        ChannelId::Input(i) => (0, i),
        ChannelId::Playback(i) => (1, i),
        ChannelId::Output(i) => (2, i),
    }
}

fn db_of(value: f32) -> f32 {
    if value <= 0.0 { -300.0 } else { (20.0 * value.log10()).clamp(-65.0, 6.0) }
}

fn cell_level(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    gain: f32,
) -> Option<crate::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(crate::payload::cell_level_record(block as u8, src as u8, pb, db_of(gain)))
}

fn cell_pan(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    pan: f32,
) -> Option<crate::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(crate::payload::cell_record(block as u8, src as u8, pb, 1, pan))
}

fn cell_flags(
    channel: totalcontrol_core::ChannelId,
    block: usize,
    flags: f32,
) -> Option<crate::record::Record> {
    use totalcontrol_core::ChannelId;
    let (src, pb) = match channel {
        ChannelId::Input(i) => (i, false),
        ChannelId::Playback(i) => (i, true),
        ChannelId::Output(_) => return None,
    };
    Some(crate::payload::cell_record(block as u8, src as u8, pb, 2, flags))
}

impl Recorder {
    pub fn new(model: &str) -> Recorder {
        // Exact profile dispatch (generic-audit B4): the inner mock
        // supplies topology for the recorded setters. An unknown
        // model has no honest topology here; fall back to the UCX
        // mock explicitly and say so, rather than substring-matching
        // a neighbour model (e.g. UCX II contains "UCX").
        match totalcontrol_core::profiles::by_model_name(model) {
            Some(profile) => Self::for_profile(profile.id),
            None => {
                eprintln!("recorder: no profile for model {model:?}; using UCX topology");
                Self::for_profile(totalcontrol_core::profile::ProfileId::UcxIf0)
            }
        }
    }

    /// A recorder whose topology comes from one exact profile id.
    pub fn for_profile(id: totalcontrol_core::profile::ProfileId) -> Recorder {
        let model = totalcontrol_core::profiles::profile(id).model_name;
        let inner = match MockDevice::open_for_profile(id) {
            Ok(device) => device,
            Err(e) => {
                eprintln!("recorder: mock for {model:?} failed ({e}); using UCX topology");
                MockDevice::open_ucx().expect("mock UCX opens")
            }
        };
        Recorder {
            inner,
            records: Vec::new(),
            actions: Vec::new(),
            cell_flags: std::collections::HashMap::new(),
        }
    }

    /// Seed the cell flag words from served records (field 2 cell
    /// records). The link client calls this before running a setter
    /// closure so flag writes merge instead of replacing.
    pub fn seed_cell_flags(&mut self, records: &[crate::record::Record]) {
        for (key, value) in records {
            if key[0] == 2 && key[3] & 0x40 != 0 {
                let pb = key[3] & 1 != 0;
                self.cell_flags
                    .insert((key[1], key[2], pb), crate::record::value_f32(value) as i32);
            }
        }
    }

    /// The flag word for one cell with the solo bit set or cleared,
    /// all other stored bits preserved, and remembered for the next
    /// write in this batch.
    fn merged_flags(&mut self, dest: u8, src: u8, pb: bool, solo: bool) -> f32 {
        let entry = self.cell_flags.entry((dest, src, pb)).or_insert(0);
        if solo {
            *entry |= 64;
        } else {
            *entry &= !64;
        }
        *entry as f32
    }


    /// Internal submix pair to its wire destination block.
    fn cell_dest(&self, internal_pair: usize) -> u8 {
        crate::addressing::DisplayOrder::from_pairs(self.inner.output_display_order())
            .dest_block(internal_pair, 0) as u8
    }

    fn order(&self) -> crate::addressing::DisplayOrder {
        crate::addressing::DisplayOrder::from_pairs(self.inner.output_display_order())
    }

    /// Internal output channel to its display wire channel.
    fn out_display(&self, internal: usize) -> usize {
        self.order().display_channel(internal)
    }

    /// Solo at a display pair, for surface translators whose
    /// submix state is in display numbering.  Converts to the
    /// internal pair the trait setter takes.
    pub fn set_solo_at_display(
        &mut self,
        channel: ChannelId,
        display_pair: usize,
        solo: bool,
    ) -> Result<(), Error> {
        let internal = self.order().internal_pair(display_pair);
        self.set_solo_at(channel, internal, solo)
    }

    /// Set the cue target by its wire slot code (0 = Main Out,
    /// 1..4 = Phones slots), for callers that know the assignment
    /// slots instead of a pair index.
    pub fn set_cue_target_code(&mut self, code: Option<usize>) -> Result<(), Error> {
        self.chan3(0x0019, code.map(|c| c as f32).unwrap_or(0.0));
        let settings = self.inner.settings();
        let pair = code.and_then(|c| match c {
            0 => settings.main_out,
            1 => settings.phones_out,
            2 => settings.phones_2_out,
            3 => settings.phones_3_out,
            4 => settings.phones_4_out,
            _ => None,
        });
        self.inner.set_cue_target(pair)
    }

    /// Set one Phones assignment (slot 1..4) by internal pair.  The wire
    /// carries the pair's base display channel on block-3 records
    /// 0x0013..=0x0016, as the server stores them.
    pub fn set_phones_assignment(
        &mut self,
        slot: usize,
        pair: Option<usize>,
    ) -> Result<(), Error> {
        let stored = pair.map(|p| self.out_display(p * 2));
        self.chan3(
            0x0012 + slot as u16,
            stored.map(|c| c as f32).unwrap_or(-1.0),
        );
        let settings = self.inner.settings_mut();
        match slot {
            1 => settings.phones_out = stored,
            2 => settings.phones_2_out = stored,
            3 => settings.phones_3_out = stored,
            4 => settings.phones_4_out = stored,
            _ => {
                return Err(Error::InvalidChannel(format!(
                    "phones slot {slot}"
                )))
            }
        }
        Ok(())
    }

    fn chan(&mut self, block: u8, idx: usize, prop: u16, v: f32) {
        // Output records are display-addressed on the wire.
        // Recorder setters receive internal indices.
        let idx = if block == 2 { self.out_display(idx) } else { idx };
        self.records.push(crate::payload::channel_record(block, idx as u8, prop, v));
    }
    fn chan_on(&mut self, block: u8, idx: usize, prop: u16, on: bool) {
        self.chan(block, idx, prop, if on { 1.0 } else { 0.0 });
    }
    fn chan3(&mut self, prop: u16, v: f32) {
        self.records.push(crate::payload::block3_record(prop, v));
    }
    fn audio(&mut self, key: &str, v: impl Into<serde_json::Value>) {
        self.actions
            .push(RecorderAction::AudioSetting(serde_json::json!({ key: v.into() })));
    }

    fn emit_eq(&mut self, block: u8, idx: usize, eq: &totalcontrol_core::channel::InputEq) {
        self.chan_on(block, idx, 0x0016, eq.enabled);
        self.chan_on(block, idx, 0x0015, eq.low_cut_enabled);
        self.chan(block, idx, 0x0018, eq.low_cut_freq_hz as f32);
        self.chan(block, idx, 0x0017, (eq.low_cut_slope_db_oct / 6).saturating_sub(1) as f32);
        let freqs = [0x0019u16, 0x001c, 0x001f];
        let qs = [0x001au16, 0x001d, 0x0020];
        let gains = [0x001bu16, 0x001e, 0x0021];
        for (i, band) in eq.bands.iter().enumerate() {
            self.chan(block, idx, freqs[i], band.freq_hz as f32);
            self.chan(block, idx, qs[i], band.q);
            self.chan(block, idx, gains[i], band.gain_db);
        }
        use totalcontrol_core::channel::EqBandType;
        self.chan(block, idx, 0x0022, if matches!(eq.bands[0].band_type, EqBandType::LowShelf) { 1.0 } else { 0.0 });
        self.chan(block, idx, 0x0023, match eq.bands[2].band_type {
            EqBandType::HighShelf => 1.0,
            EqBandType::LowPass => 2.0,
            _ => 0.0,
        });
    }

    fn emit_room_eq(&mut self, idx: usize, room: &totalcontrol_core::channel::RoomEq) {
        // Output-block properties reuse the output-DSP field
        // numbers: `0x35` enable, bands `0x37..=0x51` as
        // freq/Q/gain triples, types `0x52`/`0x53`/`0x54` on bands
        // 1, 8 and 9.  Values are model units.
        self.chan_on(2, idx, 0x0035, room.enabled);
        for (i, band) in room.bands.iter().enumerate() {
            let base = 0x0037u16 + (i as u16) * 3;
            self.chan(2, idx, base, band.freq_hz as f32);
            self.chan(2, idx, base + 1, band.q);
            self.chan(2, idx, base + 2, band.gain_db);
        }
        for (band, prop) in [(0usize, 0x0052u16), (7, 0x0053), (8, 0x0054)] {
            if let Some(code) = room.bands[band].type_code {
                self.chan(2, idx, prop, code as f32);
            }
        }
    }

    fn emit_dynamics(&mut self, block: u8, idx: usize, d: &totalcontrol_core::Dynamics) {
        self.chan_on(block, idx, 0x0025, d.on);
        self.chan_on(block, idx, 0x0024, d.auto_level);
        self.chan(block, idx, 0x0029, d.gain_db);
        self.chan(block, idx, 0x002a, d.attack_ms as f32);
        self.chan(block, idx, 0x002b, d.release_ms as f32);
        self.chan(block, idx, 0x002c, d.comp_threshold_db);
        self.chan(block, idx, 0x002d, d.comp_ratio);
        self.chan(block, idx, 0x002e, d.exp_threshold_db);
        self.chan(block, idx, 0x002f, d.exp_ratio);
        self.chan(block, idx, 0x0026, d.auto_max_gain_db);
        self.chan(block, idx, 0x0027, d.auto_headroom_db);
        self.chan(block, idx, 0x0028, d.auto_rise_s);
    }

    fn emit_reverb(&mut self, rev: &totalcontrol_core::Reverb) {
        self.chan3(0x002c, if rev.on { 1.0 } else { 0.0 });
        self.chan3(0x002e, rev.pre_delay_ms as f32);
        self.chan3(0x002f, rev.low_cut_hz as f32);
        self.chan3(0x0030, rev.high_cut_hz as f32);
        self.chan3(0x0031, rev.attack_ms as f32);
        self.chan3(0x0032, rev.hold_ms as f32);
        self.chan3(0x0033, rev.release_ms as f32);
        self.chan3(0x0034, rev.room_scale);
        // The algorithm goes last: selecting it restores the room
        // scale and high cut remembered for it on the server. The
        // values above are the GUI's current ones, unchanged by a
        // type switch, so emitting the algorithm after them keeps
        // the restoration authoritative. A full-state load keeps
        // the descriptor order instead (unproject.rs), where the
        // loaded room scale and high cut are authoritative.
        self.chan3(0x002d, rev.kind as f32);
        self.chan3(0x0035, rev.reverb_time_ds as f32 / 10.0);
        self.chan3(0x0036, rev.high_damp_hz as f32);
        self.chan3(0x0037, rev.smoothness as f32);
        self.chan3(0x0038, rev.volume_db);
        self.chan3(0x0039, rev.width / 100.0);
    }

    fn emit_echo(&mut self, echo: &totalcontrol_core::Echo) {
        self.chan3(0x003a, if echo.on { 1.0 } else { 0.0 });
        self.chan3(0x003b, echo.kind as f32);
        self.chan3(0x003c, echo.delay_ms as f32 / 1000.0);
        self.chan3(0x003d, echo.feedback as f32);
        self.chan3(0x003e, echo.high_cut as f32);
        self.chan3(0x003f, echo.volume_db);
        self.chan3(0x0040, echo.width / 100.0);
    }
}


use crate::payload::{
    block3_record, cell_level_record, cell_record, channel_record, fader_record,
};

impl RmeDevice for Recorder {
    fn model_name(&self) -> &str { self.inner.model_name() }
    fn reverb_generation_key(&self) -> totalcontrol_core::GenerationKey { self.inner.reverb_generation_key() }
    fn input_sync_status(&self) -> Vec<totalcontrol_core::InputSyncState> { self.inner.input_sync_status() }
    fn hardware_revision(&self) -> Option<u32> { self.inner.hardware_revision() }
    fn output_pair_count(&self) -> usize { self.inner.output_pair_count() }
    fn open() -> Result<Self, Error> { Ok(Self::new("Fireface UCX")) }
    fn inputs(&self) -> &[InputChannel] { self.inner.inputs() }
    fn inputs_mut(&mut self) -> &mut [InputChannel] { self.inner.inputs_mut() }
    fn playbacks(&self) -> &[PlaybackChannel] { self.inner.playbacks() }
    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] { self.inner.playbacks_mut() }
    fn outputs(&self) -> &[OutputChannel] { self.inner.outputs() }
    fn outputs_mut(&mut self) -> &mut [OutputChannel] { self.inner.outputs_mut() }
    fn settings(&self) -> &DeviceSettings { self.inner.settings() }
    fn settings_mut(&mut self) -> &mut DeviceSettings { self.inner.settings_mut() }
    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> { self.inner.volume(channel, output) }
    fn matrix_blocks_for_pair(&self, pair: usize) -> [usize; 2] { self.inner.matrix_blocks_for_pair(pair) }
    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> { self.inner.pan(channel, output) }
    fn mute(&self, channel: ChannelId) -> Result<bool, Error> { self.inner.mute(channel) }
    fn solo(&self, channel: ChannelId) -> Result<bool, Error> { self.inner.solo(channel) }
    fn capture_scene(&self) -> Scene { self.inner.capture_scene() }
    fn poll_events(&mut self) -> Result<(), Error> { self.inner.poll_events() }
    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        self.audio("word_clock_single_speed", on);
        self.inner.set_word_clock_single_speed(on)
    }
    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        self.audio("word_clock_termination", on);
        self.inner.set_word_clock_termination(on)
    }
    fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        self.audio("standalone_midi", on);
        self.inner.set_standalone_midi(on)
    }
    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        self.audio("spdif_professional", on);
        self.inner.set_spdif_professional(on)
    }
    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_in_ref", code);
        self.inner.set_line_in_ref(code)
    }
    fn set_line_in_ref_58(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_in_ref_58", code);
        self.inner.set_line_in_ref_58(code)
    }
    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("line_out_ref", code);
        self.inner.set_line_out_ref(code)
    }
    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        self.audio("phones_ref", code);
        self.inner.set_phones_ref(code)
    }
    fn set_current_submix(&mut self, dest: u8) -> Result<(), Error> {
        self.records.push(crate::payload::block5_record(
            0x0032,
            crate::record::f32_value(dest as f32),
        ));
        self.inner.set_current_submix(dest)
    }

    fn set_volume(&mut self, channel: ChannelId, output: usize, volume: f32) -> Result<(), Error> {
        match channel {
            ChannelId::Input(i) => {
                if output == crate::addressing::MAIN_PAIR {
                    self.records.push(crate::payload::main_level_record(i as u8, false, db_of(volume)));
                } else {
                    self.records.push(cell_level_record(self.cell_dest(output), i as u8, false, db_of(volume)));
                }
            }
            ChannelId::Playback(i) => {
                if output == crate::addressing::MAIN_PAIR {
                    self.records.push(crate::payload::main_level_record(i as u8, true, db_of(volume)));
                } else {
                    self.records.push(cell_level_record(self.cell_dest(output), i as u8, true, db_of(volume)));
                }
            }
            ChannelId::Output(i) => {
                self.records.push(fader_record(self.out_display(i) as u8, 0, db_of(volume)));
            }
        }
        let inner_output = if output == crate::addressing::MAIN_PAIR { 0 } else { output };
        self.inner.set_volume(channel, inner_output, volume)
    }
    fn clear_all_routings(&mut self) {
        self.actions.push(RecorderAction::ResetCode(1000));
        self.inner.clear_all_routings()
    }
    fn set_matrix_cell(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_matrix_cell(channel, block, gain)
    }
    fn set_split_source_fader(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_split_source_fader(channel, block, gain)
    }
    fn set_matrix_coefficient(&mut self, channel: ChannelId, block: usize, gain: f32) -> Result<(), Error> {
        { if let Some(r) = cell_level(channel, block, gain) { self.records.push(r); } }
        self.inner.set_matrix_coefficient(channel, block, gain)
    }
    fn set_pair_block_balance(&mut self, channel: ChannelId, block: usize, balance: i8) -> Result<(), Error> {
        { if let Some(r) = cell_pan(channel, block, balance as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_pair_block_balance(channel, block, balance)
    }
    /// A linked pair's level at a mono block is one pair-level record
    /// naming the pair base; the server derives both members'
    /// contributions from the stored pan.  The inner mock still splits
    /// into member cells for its own model.
    fn set_pair_block_level(&mut self, channel: ChannelId, block: usize, level: f32) -> Result<(), Error> {
        let base = match channel {
            ChannelId::Input(i) => ChannelId::Input(i & !1),
            ChannelId::Playback(i) => ChannelId::Playback(i & !1),
            ChannelId::Output(i) => ChannelId::Output(i & !1),
        };
        { if let Some(r) = cell_level(base, block, level) { self.records.push(r); } }
        self.inner.set_pair_block_level(channel, block, level)
    }
    /// A balance-knob gesture at a mono block is one pan record naming
    /// the pair base; the server rewrites both members' contributions
    /// from the stored level and the new pan.
    fn set_pair_block_pan(&mut self, channel: ChannelId, block: usize, pan: i8) -> Result<(), Error> {
        let base = match channel {
            ChannelId::Input(i) => ChannelId::Input(i & !1),
            ChannelId::Playback(i) => ChannelId::Playback(i & !1),
            ChannelId::Output(i) => ChannelId::Output(i & !1),
        };
        { if let Some(r) = cell_pan(base, block, pan as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_pair_block_pan(channel, block, pan)
    }
    /// A mono source's pan at one destination block is one pan record
    /// at that block; the inner mock stores it as the block balance.
    fn set_cell_pan(
        &mut self,
        channel: ChannelId,
        block: usize,
        pan: i8,
    ) -> Result<(), Error> {
        { if let Some(r) = cell_pan(channel, block, pan as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_cell_pan(channel, block, pan)
    }
    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        if output == crate::addressing::MAIN_PAIR {
            use totalcontrol_core::ChannelId;
            let (src, pb) = match channel {
                ChannelId::Input(i) => (i, false),
                ChannelId::Playback(i) => (i, true),
                ChannelId::Output(_) => {
                    return self.inner.set_pan(channel, output, pan);
                }
            };
            self.records.push(crate::payload::main_cell_record(
                src as u8,
                pb,
                1,
                pan as f32 / 100.0,
            ));
            return self.inner.set_pan(channel, 0, pan);
        }
        // An output's pan is its fader balance (block 4, field 1), not
        // a matrix cell pan: cell_pan has no output record, so without
        // this branch the write never leaves the GUI.
        if let ChannelId::Output(i) = channel {
            self.records
                .push(fader_record(self.out_display(i) as u8, 1, pan as f32 / 100.0));
            return self.inner.set_pan(channel, output, pan);
        }
        { if let Some(r) = cell_pan(channel, self.cell_dest(output) as usize, pan as f32 / 100.0) { self.records.push(r); } }
        self.inner.set_pan(channel, output, pan)
    }
    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        let (block, idx) = kind_block(channel);
        self.chan_on(block, idx, 0x0002, mute);
        self.inner.set_mute(channel, mute)
    }
    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        // Output solo has no channel leaf: property 0x0003 on an
        // output is its FX return. Output solo is the solo flag on
        // every source cell into that side's destination block,
        // fanned out here with each cell's other flag bits preserved.
        // Input and playback solo goes through set_solo_at.
        if let ChannelId::Output(idx) = channel {
            // One side only: a linked pair reaches both sides through
            // the trait's set_output_solo, which solos both members;
            // a split pair solos only the pressed side.
            let pair = idx / 2;
            let dest = self.cell_dest(pair) as usize + idx % 2;
            for i in 0..self.inner.inputs().len() {
                let flags = self.merged_flags((dest + 2) as u8, i as u8, false, solo);
                if let Some(r) = cell_flags(ChannelId::Input(i), dest, flags) {
                    self.records.push(r);
                }
            }
            for i in 0..self.inner.playbacks().len() {
                let flags = self.merged_flags((dest + 2) as u8, i as u8, true, solo);
                if let Some(r) = cell_flags(ChannelId::Playback(i), dest, flags) {
                    self.records.push(r);
                }
            }
        }
        self.inner.set_solo(channel, solo)
    }
    fn set_solo_at(&mut self, channel: ChannelId, pair: usize, solo: bool) -> Result<(), Error> {
        // `pair` is the internal output pair (the trait contract).
        // Solo rides the cell flags word, bit 64 set, on both
        // destination blocks of the pair, addressed by display
        // destination block.  The Main pseudo-pair writes the
        // Main row's flags cells.
        if pair == crate::addressing::MAIN_PAIR {
            use totalcontrol_core::ChannelId;
            let (src, pb) = match channel {
                ChannelId::Input(i) => (i, false),
                ChannelId::Playback(i) => (i, true),
                ChannelId::Output(_) => return self.inner.set_solo_at(channel, 0, solo),
            };
            let flags = self.merged_flags(0, src as u8, pb, solo);
            self.records.push(crate::payload::main_cell_record(src as u8, pb, 2, flags));
            return self.inner.set_solo_at(channel, 0, solo);
        }
        let base = self.cell_dest(pair) as usize;
        for side in 0..2usize {
            let dest = base + side;
            let (src, pb) = match channel {
                ChannelId::Input(i) => (i, false),
                ChannelId::Playback(i) => (i, true),
                ChannelId::Output(_) => break,
            };
            let flags = self.merged_flags((dest + 2) as u8, src as u8, pb, solo);
            if let Some(r) = cell_flags(channel, dest, flags) {
                self.records.push(r);
            }
        }
        self.inner.set_solo_at(channel, pair, solo)
    }
    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000d, on);
        self.inner.set_phantom(idx, on)
    }
    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0014, on);
        self.inner.set_pad(idx, on)
    }
    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000e, on);
        self.inner.set_instrument(idx, on)
    }
    fn set_input_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000e, on);
        self.inner.set_input_instrument(idx, on)
    }
    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.chan(0, idx, 0x0005, gain as f32);
        self.inner.set_gain(idx, gain)
    }
    fn set_input_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000d, on);
        self.inner.set_input_phantom(idx, on)
    }
    fn set_input_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0014, on);
        self.inner.set_input_pad(idx, on)
    }
    fn set_input_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.chan(0, idx, 0x0005, gain as f32);
        self.inner.set_input_gain(idx, gain)
    }
    fn set_input_level(&mut self, idx: usize, level: InputLevel) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, level.code() as f32);
        self.inner.set_input_level(idx, level)
    }
    fn set_autoset(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0010, on);
        self.inner.set_autoset(idx, on)
    }
    fn set_dynamics(&mut self, channel: ChannelId, dynamics: &Dynamics) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.emit_dynamics(b, i, dynamics); }
        self.inner.set_dynamics(channel, dynamics)
    }
    fn set_reverb(&mut self, reverb: &Reverb) -> Result<(), Error> {
        self.emit_reverb(reverb);
        self.inner.set_reverb(reverb)
    }
    fn set_echo(&mut self, echo: &Echo) -> Result<(), Error> {
        self.emit_echo(echo);
        self.inner.set_echo(echo)
    }
    fn set_fx_return(&mut self, output: usize, db: f32) -> Result<(), Error> {
        self.chan(2, output, 0x0003, db);
        self.inner.set_fx_return(output, db)
    }
    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.audio("pitch_percent", pitch_percent);
        self.inner.set_pitch(pitch_percent)
    }
    fn write_pitch_clock(&mut self, pitch_percent: f32) -> Result<(), Error> {
        self.audio("pitch_percent", pitch_percent);
        self.inner.write_pitch_clock(pitch_percent)
    }
    fn store_pitch_setting(&mut self, pitch_percent: f32) {
        self.audio("pitch_percent", pitch_percent);
        self.inner.store_pitch_setting(pitch_percent)
    }
    fn set_sample_rate(&mut self, rate: u32) -> Result<(), Error> {
        self.audio("sample_rate", rate);
        self.inner.set_sample_rate(rate)
    }
    fn set_sample_rate_idle(&mut self, rate: u32) -> Result<u32, Error> {
        self.audio("sample_rate", rate);
        self.inner.set_sample_rate_idle(rate)
    }
    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, out, 0x000c, on);
        self.inner.set_loopback(out, on)
    }
    fn set_loopback_channel(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, channel, 0x000c, on);
        self.inner.set_loopback_channel(channel, on)
    }
    fn set_ms_proc(&mut self, on: bool) -> Result<(), Error> {
        // Master MS applies to every input and playback channel; emit
        // the per-channel records so remote clients stay in sync.
        for i in 0..self.inner.inputs().len() {
            self.chan_on(0, i, 0x0008, on);
        }
        for i in 0..self.inner.playbacks().len() {
            self.chan_on(1, i, 0x0008, on);
        }
        self.inner.set_ms_proc(on)
    }
    fn set_input_record(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x000f, on);
        self.inner.set_input_record(idx, on)
    }
    fn set_input_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0008, on);
        self.inner.set_input_ms_proc(idx, on)
    }
    fn set_playback_ms_proc(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(1, idx, 0x0008, on);
        self.inner.set_playback_ms_proc(idx, on)
    }
    fn set_playback_phase(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(1, idx, 0x0007, on);
        self.inner.set_playback_phase(idx, on)
    }
    fn set_an12(&mut self, on: bool) -> Result<(), Error> {
        self.audio("an12", on);
        self.inner.set_an12(on)
    }
    fn set_dim(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x001a, if on { 1.0 } else { 0.0 });
        self.inner.set_dim(on)
    }
    fn set_dim_with(&mut self, on: bool, amount_db: f32) -> Result<(), Error> {
        self.chan3(0x001a, if on { 1.0 } else { 0.0 });
        self.chan3(0x001b, amount_db);
        self.inner.set_dim_with(on, amount_db)
    }
    fn set_main_recall(&mut self, db: f32) -> Result<(), Error> {
        self.chan3(0x001f, db);
        self.inner.set_main_recall(db)
    }
    fn set_recall_amount(&mut self, db: f32) -> Result<(), Error> {
        // Config only: the server stores the amount (no recall), then
        // broadcasts the settings diff to every client.
        self.actions.push(RecorderAction::RecallAmount { db });
        self.inner.set_recall_amount(db)
    }
    fn set_main_out(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.chan3(
            0x0011,
            pair.map(|p| self.out_display(p * 2) as f32).unwrap_or(-1.0),
        );
        self.inner.set_main_out(pair)
    }
    fn set_main_out_b(&mut self, pair: Option<usize>) -> Result<(), Error> {
        self.chan3(
            0x0012,
            pair.map(|p| self.out_display(p * 2) as f32).unwrap_or(-1.0),
        );
        self.inner.set_main_out_b(pair)
    }
    fn set_mute_fx(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0020, if on { 1.0 } else { 0.0 });
        self.inner.set_mute_fx(on)
    }
    fn set_external_input(&mut self, on: bool, source: Option<usize>, gain_db: f32) -> Result<(), Error> {
        // Source and gain land before enable: the server forces the
        // enable off while no source is assigned, so enable-first
        // would drop an engage that carries its first source.
        if on {
            self.chan3(0x0025, source.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x0026, gain_db);
            self.chan3(0x0024, 1.0);
        } else {
            self.chan3(0x0024, 0.0);
            self.chan3(0x0025, source.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x0026, gain_db);
        }
        self.inner.set_external_input(on, source, gain_db)
    }
    fn set_cue_target(&mut self, pair: Option<usize>) -> Result<(), Error> {
        // The wire carries the slot code (0 = Main Out, 1..4 = Phones
        // slots), not a pair index. Derive it from the assignments
        // this recorder's settings carry.
        let settings = self.inner.settings();
        let code = pair.and_then(|p| {
            if settings.main_out == Some(p) {
                Some(0)
            } else if settings.phones_out == Some(p) {
                Some(1)
            } else if settings.phones_2_out == Some(p) {
                Some(2)
            } else if settings.phones_3_out == Some(p) {
                Some(3)
            } else if settings.phones_4_out == Some(p) {
                Some(4)
            } else {
                None
            }
        });
        self.set_cue_target_code(code)
    }
    fn set_pfl(&mut self, channel: ChannelId, on: bool) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan_on(b, i, 0x000a, on); }
        self.inner.set_pfl(channel, on)
    }
    fn clear_pfl_except(&mut self, keep: ChannelId) {
        // Emit the per-channel PFL releases the exclusive listen implies.
        for i in 0..self.inner.inputs().len() {
            if keep != ChannelId::Input(i) {
                self.chan_on(0, i, 0x000a, false);
            }
        }
        for i in 0..self.inner.playbacks().len() {
            if keep != ChannelId::Playback(i) {
                self.chan_on(1, i, 0x000a, false);
            }
        }
        self.inner.clear_pfl_except(keep)
    }

    fn set_pfl_mode(&mut self, pfl: bool, exclusive: bool) -> Result<(), Error> {
        self.chan3(0x0023, if pfl { 1.0 } else { 0.0 });
        self.chan3(0x0041, if exclusive { 1.0 } else { 0.0 });
        self.inner.set_pfl_mode(pfl, exclusive)
    }
    fn set_talkback(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0027, if on { 1.0 } else { 0.0 });
        self.inner.set_talkback(on)
    }
    fn set_talkback_with(&mut self, on: bool, config: &TalkbackConfig) -> Result<(), Error> {
        // Source, dims and listenback land before enable, as for
        // External Input.
        if on {
            self.chan3(0x0028, config.source.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x002a, config.dim_db);
            self.chan3(0x0029, config.listenback.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x002b, config.listenback_dim_db);
            self.chan3(0x0027, 1.0);
        } else {
            self.chan3(0x0027, 0.0);
            self.chan3(0x0028, config.source.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x002a, config.dim_db);
            self.chan3(0x0029, config.listenback.map(|s| s as f32).unwrap_or(-1.0));
            self.chan3(0x002b, config.listenback_dim_db);
        }
        self.inner.set_talkback_with(on, config)
    }
    fn set_speaker_b(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0017, if on { 1.0 } else { 0.0 });
        self.inner.set_speaker_b(on)
    }
    fn set_mono(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0022, if on { 1.0 } else { 0.0 });
        self.inner.set_mono(on)
    }
    fn set_speaker_b_linked(&mut self, on: bool) -> Result<(), Error> {
        self.chan3(0x0010, if on { 1.0 } else { 0.0 });
        self.inner.set_speaker_b_linked(on)
    }
    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        self.audio("eq_for_record", on);
        self.inner.set_eq_for_record(on)
    }
    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.audio("optical_out_spdif", spdif);
        self.inner.set_optical_out_format(spdif)
    }
    fn set_optical1_format(&mut self, spdif: bool) -> Result<(), Error> {
        self.audio("optical1_spdif", spdif);
        self.inner.set_optical1_format(spdif)
    }
    fn set_optical2_format(&mut self, format: u16) -> Result<(), Error> {
        self.audio("optical2_format", format);
        self.inner.set_optical2_format(format)
    }
    fn set_cue(&mut self, channel: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, channel, 0x000a, on);
        // Activating or releasing the cue channel itself: the leaf
        // above only stores the PFL flag server-side.
        self.chan3(
            0x0018,
            if on {
                self.out_display(channel) as f32
            } else {
                -1.0
            },
        );
        self.inner.set_cue(channel, on)
    }
    fn set_input_link(&mut self, linked: bool) -> Result<(), Error> {
        self.audio("input_link", linked);
        self.inner.set_input_link(linked)
    }
    fn set_output_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(2, pair * 2, 0x0000, linked);
        self.inner.set_output_linked(pair, linked)
    }
    fn set_output_volume(&mut self, pair: usize, which: usize, volume: f32) -> Result<(), Error> {
        self.records.push(fader_record(self.out_display(pair * 2 + which) as u8, 0, db_of(volume)));
        self.inner.set_output_volume(pair, which, volume)
    }
    fn write_full_mixer(&mut self) -> Result<(), Error> {
        self.inner.write_full_mixer()
    }
    fn set_output_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(2, pair * 2 + which, 0x0002, mute);
        self.inner.set_output_mute(pair, which, mute)
    }
    fn apply_input_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        self.emit_eq(0, idx, eq);
        self.inner.apply_input_eq(idx, eq)
    }
    fn set_input_pair_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(0, pair * 2, 0x0000, linked);
        self.inner.set_input_pair_linked(pair, linked)
    }
    fn set_input_volume(&mut self, pair: usize, which: usize, output: usize, volume: f32) -> Result<(), Error> {
        if output == crate::addressing::MAIN_PAIR {
            self.records.push(crate::payload::main_level_record((pair * 2 + which) as u8, false, db_of(volume)));
            return self.inner.set_input_volume(pair, which, 0, volume);
        }
        self.records.push(cell_level_record((self.cell_dest(output) + which as u8) as u8, (pair * 2 + which) as u8, false, db_of(volume)));
        self.inner.set_input_volume(pair, which, output, volume)
    }
    fn set_input_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        if output == crate::addressing::MAIN_PAIR {
            self.records.push(crate::payload::main_cell_record((pair * 2) as u8, false, 1, balance as f32 / 100.0));
            return self.inner.set_input_balance(pair, 0, balance);
        }
        self.records.push(cell_record(self.cell_dest(output), (pair * 2) as u8, false, 1, balance as f32 / 100.0));
        self.inner.set_input_balance(pair, output, balance)
    }
    fn set_input_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(0, pair * 2 + which, 0x0002, mute);
        self.inner.set_input_mute(pair, which, mute)
    }
    fn set_playback_linked(&mut self, pair: usize, linked: bool) -> Result<(), Error> {
        self.chan_on(1, pair * 2, 0x0000, linked);
        self.inner.set_playback_linked(pair, linked)
    }
    fn set_playback_volume(&mut self, pair: usize, which: usize, output: usize, volume: f32) -> Result<(), Error> {
        if output == crate::addressing::MAIN_PAIR {
            self.records.push(crate::payload::main_level_record((pair * 2 + which) as u8, true, db_of(volume)));
            return self.inner.set_playback_volume(pair, which, 0, volume);
        }
        self.records.push(cell_level_record((self.cell_dest(output) + which as u8) as u8, (pair * 2 + which) as u8, true, db_of(volume)));
        self.inner.set_playback_volume(pair, which, output, volume)
    }
    fn set_playback_balance(&mut self, pair: usize, output: usize, balance: i8) -> Result<(), Error> {
        if output == crate::addressing::MAIN_PAIR {
            self.records.push(crate::payload::main_cell_record((pair * 2) as u8, true, 1, balance as f32 / 100.0));
            return self.inner.set_playback_balance(pair, 0, balance);
        }
        self.records.push(cell_record(self.cell_dest(output), (pair * 2) as u8, true, 1, balance as f32 / 100.0));
        self.inner.set_playback_balance(pair, output, balance)
    }
    fn set_playback_mute(&mut self, pair: usize, which: usize, mute: bool) -> Result<(), Error> {
        self.chan_on(1, pair * 2 + which, 0x0002, mute);
        self.inner.set_playback_mute(pair, which, mute)
    }
    fn set_trim(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.actions.push(RecorderAction::Trim { block: b, index: i, db }); }
        self.inner.set_trim(channel, db)
    }
    fn set_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0007, invert);
        self.inner.set_phase(idx, invert)
    }
    fn set_input_phase_right(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.chan_on(0, idx + 1, 0x0007, invert);
        self.inner.set_input_phase_right(idx, invert)
    }
    fn set_input_gain_right(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        self.chan(0, idx + 1, 0x0005, gain as f32);
        self.inner.set_input_gain_right(idx, gain)
    }
    fn set_output_phase(&mut self, idx: usize, invert: bool) -> Result<(), Error> {
        self.chan_on(2, idx, 0x0007, invert);
        self.inner.set_output_phase(idx, invert)
    }
    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        self.chan(2, output, 0x0011, if on { self.inner.settings().talk_channel.map(|c| c as f32).unwrap_or(0.0) } else { -1.0 });
        self.inner.set_talkback_receive(output, on)
    }
    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(2, idx, 0x0012, on);
        self.inner.set_no_trim(idx, on)
    }
    fn set_channel_name(&mut self, channel: ChannelId, name: &str) -> Result<(), Error> {
        // Served name chunks: a rename in this GUI reaches every other
        // TC GUI and TM Remote client as the channel name.
        let (block, idx) = kind_block(channel);
        let mut buf = [0u8; 16];
        for (i, b) in name.bytes().take(16).enumerate() {
            buf[i] = b;
        }
        for chunk in 0..4 {
            let mut v = [0u8; 4];
            v.copy_from_slice(&buf[chunk * 4..chunk * 4 + 4]);
            self.chan(block, idx, 0x0001 + ((chunk as u16) << 8), f32::from_le_bytes(v));
        }
        self.inner.set_channel_name(channel, name)
    }

    fn factory_channel_name(&self, channel: ChannelId) -> Option<String> {
        self.inner.factory_channel_name(channel)
    }

    fn set_fx_send(&mut self, db: f32) -> Result<(), Error> {
        // Master FX send applies per channel; mirror it per channel.
        let v = if db <= -65.0 { -300.0 } else { db };
        for i in 0..self.inner.inputs().len() {
            self.chan(0, i, 0x000b, v);
        }
        for i in 0..self.inner.playbacks().len() {
            self.chan(1, i, 0x000b, v);
        }
        self.inner.set_fx_send(db)
    }
    fn set_channel_fx_send(&mut self, channel: ChannelId, db: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan(b, i, 0x000b, if db <= -65.0 { -300.0 } else { db }); }
        self.inner.set_channel_fx_send(channel, db)
    }
    fn set_stereo_split(&mut self, pb: usize, split: bool) -> Result<(), Error> {
        self.chan_on(1, pb, 0x0000, !split);
        self.inner.set_stereo_split(pb, split)
    }
    fn set_width(&mut self, width: f32) -> Result<(), Error> {
        self.audio("width", width);
        self.inner.set_width(width)
    }
    fn set_channel_width(&mut self, channel: ChannelId, width: f32) -> Result<(), Error> {
        { let (b, i) = kind_block(channel); self.chan(b, i, 0x0009, width); }
        self.inner.set_channel_width(channel, width)
    }
    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, raw as f32);
        self.inner.set_ref_level(idx, raw)
    }
    fn set_eq_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0016, on);
        self.inner.set_eq_enabled(idx, on)
    }
    fn set_eq_band_type(&mut self, idx: usize, band: usize, band_type: EqBandType) -> Result<(), Error> {
        // The middle band has no type record on the wire; writing the
        // band-3 type property for it would corrupt band 3's type.
        match band.min(2) {
            0 => self.chan(0, idx, 0x0022, if matches!(band_type, EqBandType::LowShelf) { 1.0 } else { 0.0 }),
            2 => self.chan(0, idx, 0x0023, match band_type { EqBandType::HighShelf => 1.0, EqBandType::LowPass => 2.0, _ => 0.0 }),
            _ => {}
        }
        self.inner.set_eq_band_type(idx, band, band_type)
    }
    fn set_eq_band_freq(&mut self, idx: usize, band: usize, freq_hz: u16) -> Result<(), Error> {
        { let p = [0x0019u16,0x001cu16,0x001fu16][band.min(2)]; self.chan(0, idx, p, freq_hz as f32); }
        self.inner.set_eq_band_freq(idx, band, freq_hz)
    }
    fn set_eq_band_q(&mut self, idx: usize, band: usize, q: f32) -> Result<(), Error> {
        { let p = [0x001au16,0x001du16,0x0020u16][band.min(2)]; self.chan(0, idx, p, q); }
        self.inner.set_eq_band_q(idx, band, q)
    }
    fn set_eq_band_gain(&mut self, idx: usize, band: usize, gain_db: f32) -> Result<(), Error> {
        { let p = [0x001bu16,0x001eu16,0x0021u16][band.min(2)]; self.chan(0, idx, p, gain_db); }
        self.inner.set_eq_band_gain(idx, band, gain_db)
    }
    fn set_eq_low_cut_enabled(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.chan_on(0, idx, 0x0015, on);
        self.inner.set_eq_low_cut_enabled(idx, on)
    }
    fn set_eq_low_cut_freq(&mut self, idx: usize, freq_hz: u16) -> Result<(), Error> {
        self.chan(0, idx, 0x0018, freq_hz as f32);
        self.inner.set_eq_low_cut_freq(idx, freq_hz)
    }
    fn set_eq_low_cut_slope(&mut self, idx: usize, slope_db_oct: u8) -> Result<(), Error> {
        self.chan(0, idx, 0x0017, (slope_db_oct as f32 / 6.0 - 1.0).max(0.0));
        self.inner.set_eq_low_cut_slope(idx, slope_db_oct)
    }
    fn set_output_eq(&mut self, idx: usize, eq: &InputEq) -> Result<(), Error> {
        self.emit_eq(2, idx, eq);
        self.inner.set_output_eq(idx, eq)
    }
    fn set_room_eq(
        &mut self,
        idx: usize,
        room: &totalcontrol_core::channel::RoomEq,
    ) -> Result<(), Error> {
        self.emit_room_eq(idx, room);
        if let Some(out) = self.inner.outputs_mut().get_mut(idx) {
            out.roomeq = Some(*room);
            Ok(())
        } else {
            Err(Error::InvalidChannel(format!("output {idx}")))
        }
    }
    fn set_output_delay_ms(&mut self, idx: usize, ms: f32) -> Result<(), Error> {
        self.chan(2, idx, 0x0036, ms.max(0.0));
        if let Some(out) = self.inner.outputs_mut().get_mut(idx) {
            out.delay_ms = ms.max(0.0);
            Ok(())
        } else {
            Err(Error::InvalidChannel(format!("output {idx}")))
        }
    }
    fn set_output_gain_value(&mut self, idx: usize, v: f32) -> Result<(), Error> {
        self.chan(2, idx, 0x0005, v);
        if let Some(out) = self.inner.outputs_mut().get_mut(idx) {
            out.gain_value = v;
            Ok(())
        } else {
            Err(Error::InvalidChannel(format!("output {idx}")))
        }
    }
    fn set_sensitivity(&mut self, idx: usize, sensitivity: Sensitivity) -> Result<(), Error> {
        self.chan(0, idx, 0x0004, match sensitivity { Sensitivity::Minus10dBV => 0.0, Sensitivity::Plus4dBu => 1.0 });
        self.inner.set_sensitivity(idx, sensitivity)
    }
    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        self.audio("clock_source", source);
        self.inner.set_clock_source(source)
    }
    fn apply_scene(&mut self, scene: &Scene) -> Result<(), Error> {
        self.actions.push(RecorderAction::Scene(Box::new(scene.clone())));
        self.inner.apply_scene(scene)
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A typed scene as the blob_hex parameter of apply_scene_records.
pub fn scene_blob_hex(scene: &Scene) -> String {
    let records = crate::unproject::scene_to_records(scene);
    hex_encode(&crate::record::encode_records(&records))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_at_records_cell_flags_on_both_destination_blocks() {
        let mut rec = Recorder::new("Fireface UCX");
        // Internal pair 0 is Phones, display pair 3: destination
        // blocks 6 and 7 on the wire.
        rec.set_solo_at(ChannelId::Input(0), 0, true).unwrap();
        assert_eq!(rec.records.len(), 2);
        assert_eq!(
            rec.records[0],
            crate::payload::cell_record(6, 0, false, 2, 64.0)
        );
        assert_eq!(
            rec.records[1],
            crate::payload::cell_record(7, 0, false, 2, 64.0)
        );
        rec.records.clear();
        rec.set_solo_at(ChannelId::Playback(0), 0, false).unwrap();
        assert_eq!(
            rec.records[0],
            crate::payload::cell_record(6, 0, true, 2, 0.0)
        );
        // The display-pair entry point lands on the same cells.
        rec.records.clear();
        rec.set_solo_at_display(ChannelId::Input(0), 3, true).unwrap();
        assert_eq!(rec.records.len(), 2);
        assert_eq!(
            rec.records[0],
            crate::payload::cell_record(6, 0, false, 2, 64.0)
        );
    }

    #[test]
    fn pair_block_intents_emit_one_record_naming_the_pair_base() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_pair_block_level(ChannelId::Input(9), 7, 0.5).unwrap();
        assert_eq!(
            rec.records,
            vec![crate::payload::cell_level_record(7, 8, false, db_of(0.5))]
        );
        rec.records.clear();
        rec.set_pair_block_pan(ChannelId::Input(9), 7, 25).unwrap();
        assert_eq!(
            rec.records,
            vec![crate::payload::cell_record(7, 8, false, 1, 0.25)]
        );
    }

    #[test]
    fn cell_pan_intent_emits_one_record_at_its_block() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_cell_pan(ChannelId::Input(5), 8, 10).unwrap();
        rec.records.clear();
        rec.set_cell_pan(ChannelId::Input(5), 9, -25).unwrap();
        assert_eq!(
            rec.records,
            vec![crate::payload::cell_record(9, 5, false, 1, -0.25)]
        );
        assert_eq!(rec.cell_pan(ChannelId::Input(5), 9), Some(-25));
        assert_eq!(rec.cell_pan(ChannelId::Input(5), 8), Some(10));
    }

    #[test]
    fn output_balance_records_the_fader_balance_field() {
        let mut rec = Recorder::new("Fireface UCX");
        rec.set_pan(ChannelId::Output(2), 0, 25).unwrap();
        // Internal output 2 is display channel 0 (UCX display order
        // [1, 2, 3, 0, ...]); balance is fader field 1 at pan/100.
        assert_eq!(
            rec.records,
            vec![crate::payload::fader_record(0, 1, 0.25)]
        );
    }

    #[test]
    fn echo_and_reverb_widths_use_the_server_scales() {
        // The server law reads delay in seconds, high-cut as the
        // 0..5 enum, and both widths on a 0..1 scale (captured factory
        // presets in presets.rs). The recorder must emit those scales.
        let mut rec = Recorder::new("Fireface UCX");
        let echo = totalcontrol_core::Echo {
            delay_ms: 250,
            high_cut: 3,
            width: 60.0,
            ..Default::default()
        };
        // The inner mock rejects Echo; the records are emitted first.
        let _ = rec.set_echo(&echo);
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x003c, 0.25)));
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x003e, 3.0)));
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x0040, 0.6)));
        rec.records.clear();
        let rev = totalcontrol_core::Reverb {
            width: 80.0,
            ..Default::default()
        };
        let _ = rec.set_reverb(&rev);
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x0039, 0.8)));
    }

    #[test]
    fn cue_records_leaf_and_cue_channel() {
        let mut rec = Recorder::new("Fireface UCX");
        // Internal output 2 is display channel 0.
        let _ = rec.set_cue(2, true);
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x0018, 0.0)));
        rec.records.clear();
        let _ = rec.set_cue(2, false);
        assert!(rec
            .records
            .contains(&crate::payload::block3_record(0x0018, -1.0)));
    }

    #[test]
    fn output_solo_records_cell_flags_not_the_fx_return_leaf() {
        let mut rec = Recorder::new("Fireface UCX");
        let sources = rec.inner.inputs().len() + rec.inner.playbacks().len();
        rec.set_output_solo(0, 1, true).unwrap();
        // Pair 0 is linked, so both members solo: every source cell
        // into both destination blocks carries the solo flag, and no
        // record touches the output FX-return leaf (block 2, 0x0003).
        assert_eq!(rec.records.len(), sources * 2);
        assert!(rec.records.iter().all(|(key, value)| {
            key[0] == 2
                && (key[1] == 8 || key[1] == 9)
                && key[3] & 0x40 != 0
                && crate::record::value_f32(value) == 64.0
        }));
    }
}

