//! Surface messages: the GUI `Message` subset the OSC and MIDI
//! translators emit, translated to link records and actions against
//! a projected scene. The translators live in core and emit
//! `SurfaceMessage`; the `From` conversion below maps each variant
//! into this enum.

use totalcontrol_core::channel::{EqBandType, InputEq, InputLevel};
use totalcontrol_core::{ChannelId, Dynamics, Echo, Reverb, Scene, Sensitivity};
use totalcontrol_link::Recorder;
use totalcontrol_link::payload::{block3_record, channel_record};
use totalcontrol_link::record::Record;

use crate::mackie::MackieAction;
use crate::osc_rme::RmeToggle;

pub use totalcontrol_core::controllers::message::{EncoderStep, GroupLink};

#[derive(Debug, Clone)]
pub enum Message {
    VolumeChanged(ChannelId, usize, f32),
    PanChanged(ChannelId, usize, i8),
    Mute(ChannelId, bool),
    Solo(ChannelId, bool),
    Gain(usize, u32),
    GainRight(usize, u32),
    GainKnobPosition(usize, u32),
    Phantom(usize, bool),
    Pad(usize, bool),
    Instrument(usize, bool),
    Autoset(usize, bool),
    LevelChanged(usize, InputLevel),
    Sensitivity(usize, bool),
    TrimChanged(ChannelId, f32),
    EqEnabled(ChannelId, bool),
    EqBandType(ChannelId, usize, EqBandType),
    EqBandFreq(ChannelId, usize, u16),
    EqBandQ(ChannelId, usize, f32),
    EqBandGain(ChannelId, usize, f32),
    EqLowCutEnabled(ChannelId, bool),
    EqLowCutFreq(ChannelId, u16),
    EqLowCutSlope(ChannelId, u8),
    DynamicsEnabled(ChannelId, bool),
    DynamicsChanged(ChannelId, Dynamics),
    ReverbChanged(Reverb),
    EchoChanged(Echo),
    OscRmeFx { echo: bool, field: &'static str, value: f32 },
    /// One classic page-4 RoomEQ edit in model units.  `field` is
    /// one of `delay`, `volume_corr`, `gain`, `freq`, `q`, `type`;
    /// `band` is 0-based and used by the band fields.
    RoomEqField { output: usize, band: usize, field: &'static str, value: f32 },
    FxReturnChanged(usize, f32),
    FxSendChanged(ChannelId, f32),
    LoopbackChanged(usize, bool),
    StereoLinkChanged(ChannelId, bool),
    PitchChanged(f32),
    WidthChanged(f32),
    ChannelWidthChanged(ChannelId, f32),
    InputMsProcChanged(usize, bool),
    PlaybackMsProcChanged(usize, bool),
    PlaybackPhaseChanged(usize, bool),
    An12Changed(bool),
    InputLinkChanged(bool),
    EqForRecordChanged(bool),
    OpticalOutFormatChanged(bool),
    SpdifProfessionalChanged(bool),
    WordClockSingleSpeedChanged(bool),
    WordClockTerminationChanged(bool),
    CueChanged(ChannelId, bool),
    PhaseChanged(ChannelId, bool),
    InputPhaseRight(usize, bool),
    OutputPhaseChanged(usize, bool),
    NoTrimChanged(usize, bool),
    TalkbackReceiveChanged(usize, bool),
    RmeToggle(RmeToggle),
    RmeMasterVolume(f32),
    RmeGainRight(usize, u32),
    RmeSelect(ChannelId, bool),
    RmeRename(ChannelId, String),
    RmeDynamicsField { channel: ChannelId, field: &'static str, value: f32 },
    MackieAction(MackieAction),
    MackieHandshake(usize, [u8; 4]),
    MackiePanNudge(ChannelId, usize, i16),
    EncoderNudge { target: String, steps: i32, mode: EncoderStep },
    Undo,
    Redo,
    Dim(bool),
    SpeakerB(bool),
    ControlRoomRecall,
    ControlRoomMono(bool),
    ExternalInput(bool),
    TalkbackChanged(bool),
    SnapshotClicked(u8),
    LayoutClicked(u8),
    GroupLinkToggle(usize, GroupLink),
    SelectOutput(usize),
}

impl From<totalcontrol_core::controllers::message::SurfaceMessage> for Message {
    fn from(message: totalcontrol_core::controllers::message::SurfaceMessage) -> Message {
        use totalcontrol_core::controllers::message::SurfaceMessage as S;
        match message {
        S::VolumeChanged(f0, f1, f2) => Message::VolumeChanged(f0, f1, f2),
        S::PanChanged(f0, f1, f2) => Message::PanChanged(f0, f1, f2),
        S::Mute(f0, f1) => Message::Mute(f0, f1),
        S::Solo(f0, f1) => Message::Solo(f0, f1),
        S::Gain(f0, f1) => Message::Gain(f0, f1),
        S::RmeGainRight(f0, f1) => Message::RmeGainRight(f0, f1),
        S::Phantom(f0, f1) => Message::Phantom(f0, f1),
        S::LevelChanged(f0, f1) => Message::LevelChanged(f0, f1),
        S::TrimChanged(f0, f1) => Message::TrimChanged(f0, f1),
        S::EqBandType(f0, f1, f2) => Message::EqBandType(f0, f1, f2),
        S::EqBandFreq(f0, f1, f2) => Message::EqBandFreq(f0, f1, f2),
        S::EqBandQ(f0, f1, f2) => Message::EqBandQ(f0, f1, f2),
        S::EqBandGain(f0, f1, f2) => Message::EqBandGain(f0, f1, f2),
        S::EqLowCutFreq(f0, f1) => Message::EqLowCutFreq(f0, f1),
        S::EqLowCutSlope(f0, f1) => Message::EqLowCutSlope(f0, f1),
        S::FxReturnChanged(f0, f1) => Message::FxReturnChanged(f0, f1),
        S::FxSendChanged(f0, f1) => Message::FxSendChanged(f0, f1),
        S::ChannelWidthChanged(f0, f1) => Message::ChannelWidthChanged(f0, f1),
        S::RmeRename(f0, f1) => Message::RmeRename(f0, f1),
        S::RmeMasterVolume(f0) => Message::RmeMasterVolume(f0),
        S::RmeToggle(f0) => Message::RmeToggle(f0),
        S::RmeSelect(f0, f1) => Message::RmeSelect(f0, f1),
        S::SelectOutput(f0) => Message::SelectOutput(f0),
        S::CueChanged(f0, f1) => Message::CueChanged(f0, f1),
        S::MackieAction(f0) => Message::MackieAction(f0),
        S::MackiePanNudge(f0, f1, f2) => Message::MackiePanNudge(f0, f1, f2),
        S::MackieHandshake(f0, f1) => Message::MackieHandshake(f0, f1),
        S::ExternalInput(f0) => Message::ExternalInput(f0),
        S::Dim(f0) => Message::Dim(f0),
        S::SpeakerB(f0) => Message::SpeakerB(f0),
        S::ControlRoomMono(f0) => Message::ControlRoomMono(f0),
        S::TalkbackChanged(f0) => Message::TalkbackChanged(f0),
        S::SnapshotClicked(f0) => Message::SnapshotClicked(f0),
        S::LayoutClicked(f0) => Message::LayoutClicked(f0),
        S::GroupLinkToggle(f0, f1) => Message::GroupLinkToggle(f0, f1),
        S::RmeDynamicsField { channel, field, value } => Message::RmeDynamicsField { channel, field, value },
        S::OscRmeFx { echo, field, value } => Message::OscRmeFx { echo, field, value },
        S::RoomEqField { output, band, field, value } => Message::RoomEqField { output, band, field, value },
        S::EncoderNudge { target, steps, mode } => Message::EncoderNudge { target, steps, mode },
        S::ControlRoomRecall => Message::ControlRoomRecall,
        S::Undo => Message::Undo,
        S::Redo => Message::Redo,
        }
    }
}

pub struct SurfaceState {
    pub talkback_on: bool,
}

impl Default for SurfaceState {
    fn default() -> Self {
        SurfaceState { talkback_on: false }
    }
}

fn kind_block(cid: ChannelId) -> (u8, usize) {
    match cid {
        ChannelId::Input(i) => (0, i),
        ChannelId::Playback(i) => (1, i),
        ChannelId::Output(i) => (2, i),
    }
}

fn scene_eq(scene: &Scene, cid: ChannelId) -> InputEq {
    let eq = match cid {
        ChannelId::Input(i) => scene.inputs.get(i).and_then(|c| c.eq.clone()),
        ChannelId::Output(i) => scene.outputs.get(i).and_then(|c| c.eq.clone()),
        ChannelId::Playback(_) => None,
    };
    eq.unwrap_or_default()
}

/// Apply one classic page-4 RoomEQ edit: read the output's
/// current block from the scene, change the one field, and write
/// the block (or the single delay / gain-value record).
fn apply_room_eq_field(
    rec: &mut Recorder,
    scene: &Scene,
    output: usize,
    band: usize,
    field: &str,
    value: f32,
) {
    use totalcontrol_core::RmeDevice as _;
    match field {
        "delay" => {
            let _ = rec.set_output_delay_ms(output, value);
        }
        "volume_corr" => {
            let _ = rec.set_output_gain_value(output, value);
        }
        _ => {
            let mut room = scene
                .outputs
                .get(output)
                .and_then(|c| c.roomeq)
                .unwrap_or_default();
            let band = band.min(8);
            match field {
                "enable" => room.enabled = value >= 0.5,
                "gain" => room.bands[band].gain_db = value,
                "freq" => room.bands[band].freq_hz = value.round().max(0.0) as u16,
                "q" => room.bands[band].q = value,
                "type" => room.bands[band].type_code = Some(value.round() as i32),
                _ => return,
            }
            let _ = rec.set_room_eq(output, &room);
        }
    }
}

fn scene_dynamics(scene: &Scene, cid: ChannelId) -> Dynamics {
    let d = match cid {
        ChannelId::Input(i) => scene.inputs.get(i).and_then(|c| c.dynamics.clone()),
        ChannelId::Output(i) => scene.outputs.get(i).and_then(|c| c.dynamics.clone()),
        ChannelId::Playback(_) => None,
    };
    d.unwrap_or_default()
}

fn muted(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.mute),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.mute),
        ChannelId::Output(i) => scene.outputs.get(i).is_some_and(|c| c.mute),
    }
}

fn soloed(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.solo),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.solo),
        ChannelId::Output(i) => scene.outputs.get(i).is_some_and(|c| c.solo),
    }
}

fn pfl_value(scene: &Scene, cid: ChannelId) -> bool {
    match cid {
        ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.pfl),
        ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.pfl),
        ChannelId::Output(_) => false,
    }
}

/// Whether a classic solo write targets the Pfl cell: PFL
/// mode on an input/playback channel. The output bus keeps
/// Solo (its PFL-mode source is not decoded).
fn solo_is_pfl(scene: &Scene, cid: ChannelId) -> bool {
    scene.settings.pfl_mode && matches!(cid, ChannelId::Input(_) | ChannelId::Playback(_))
}

/// Translate one surface message.  Sensor reads come from `scene`;
/// records accumulate in `rec`; returned actions are (name, params)
/// for the link action dispatch.
pub fn translate(
    msg: &Message,
    scene: &Scene,
    rec: &mut Recorder,
    st: &mut SurfaceState,
    submix: usize,
) -> Vec<(String, serde_json::Value)> {
    use totalcontrol_core::RmeDevice as _;
    // `/3/reverbType` carries the wire index; convert through the
    // generation this unit speaks (scene model + stamped DSP word).
    let reverb_fifteen = totalcontrol_core::presets::reverb_fifteen_name_generation(
        totalcontrol_core::presets::reverb_product_id(&scene.model),
        if scene.settings.dsp_software_version == 0 {
            1000
        } else {
            scene.settings.dsp_software_version
        },
    );
    let mut actions: Vec<(String, serde_json::Value)> = Vec::new();
    macro_rules! act {
        ($name:expr, $params:expr) => {
            actions.push(($name.to_string(), $params))
        };
    }
    match msg {
        Message::VolumeChanged(cid, out, v) => {
            let _ = rec.set_volume(*cid, *out, *v);
        }
        Message::PanChanged(cid, out, pan) => {
            let _ = rec.set_pan(*cid, *out, *pan);
        }
        Message::Mute(cid, on) => {
            let _ = rec.set_mute(*cid, *on);
        }
        Message::Solo(cid, on) => {
            if solo_is_pfl(scene, *cid) {
                let _ = rec.set_pfl(*cid, *on);
            } else if matches!(cid, ChannelId::Output(_)) {
                let _ = rec.set_solo(*cid, *on);
            } else {
                // The surface submix is a display pair; the
                // Recorder converts it and flags both blocks.
                let _ = rec.set_solo_at_display(*cid, submix, *on);
            }
        }
        Message::Gain(idx, v) => {
            let _ = rec.set_gain(*idx, *v);
        }
        Message::GainRight(idx, v) => {
            let _ = rec.set_input_gain_right(*idx, *v);
        }
        Message::GainKnobPosition(idx, v) => {
            let _ = rec.set_gain(*idx, *v);
        }
        Message::Phantom(idx, on) => {
            let _ = rec.set_phantom(*idx, *on);
        }
        Message::Pad(idx, on) => {
            let _ = rec.set_pad(*idx, *on);
        }
        Message::Instrument(idx, on) => {
            let _ = rec.set_instrument(*idx, *on);
        }
        Message::Autoset(idx, on) => {
            let _ = rec.set_autoset(*idx, *on);
        }
        Message::LevelChanged(idx, level) => {
            let _ = rec.set_input_level(*idx, *level);
        }
        Message::Sensitivity(idx, plus4) => {
            let _ = rec.set_sensitivity(
                *idx,
                if *plus4 { Sensitivity::Plus4dBu } else { Sensitivity::Minus10dBV },
            );
        }
        Message::TrimChanged(cid, db) => {
            let (block, index) = kind_block(*cid);
            rec.actions.push(totalcontrol_link::RecorderAction::Trim { block, index, db: *db });
        }
        Message::EqEnabled(cid, on) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_enabled(*i, *on);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.enabled = *on;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqBandFreq(cid, band, freq) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_band_freq(*i, *band, *freq);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.bands[(*band).min(2)].freq_hz = *freq;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqBandQ(cid, band, q) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_band_q(*i, *band, *q);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.bands[(*band).min(2)].q = *q;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqBandGain(cid, band, gain) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_band_gain(*i, *band, *gain);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.bands[(*band).min(2)].gain_db = *gain;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqBandType(cid, band, ty) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_band_type(*i, *band, *ty);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.bands[(*band).min(2)].band_type = *ty;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqLowCutEnabled(cid, on) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_low_cut_enabled(*i, *on);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.low_cut_enabled = *on;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqLowCutFreq(cid, freq) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_low_cut_freq(*i, *freq);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.low_cut_freq_hz = *freq;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::EqLowCutSlope(cid, slope) => match cid {
            ChannelId::Input(i) => {
                let _ = rec.set_eq_low_cut_slope(*i, *slope);
            }
            cid => {
                let mut eq = scene_eq(scene, *cid);
                eq.low_cut_slope_db_oct = *slope;
                let _ = rec.set_output_eq(cid_index(*cid), &eq);
            }
        },
        Message::DynamicsEnabled(cid, on) => {
            let mut d = scene_dynamics(scene, *cid);
            d.on = *on;
            let _ = rec.set_dynamics(*cid, &d);
        }
        Message::DynamicsChanged(cid, d) => {
            let _ = rec.set_dynamics(*cid, d);
        }
        Message::ReverbChanged(r) => {
            let _ = rec.set_reverb(r);
        }
        Message::EchoChanged(e) => {
            let _ = rec.set_echo(e);
        }
        Message::OscRmeFx { echo, field, value } => {
            if *echo {
                let mut e = scene.settings.echo.clone().unwrap_or_default();
                match *field {
                    "on" => e.on = *value >= 0.5,
                    "type" => e.kind = (*value * 2.0).round().clamp(0.0, 2.0) as u8,
                    "delay" => e.delay_ms = (*value * 2000.0).round() as u16,
                    "feedback" => e.feedback = (*value * 100.0).round().clamp(0.0, 100.0) as u8,
                    "highcut" => e.high_cut = (*value * 5.0).round().clamp(0.0, 5.0) as u8,
                    "volume" => e.volume_db = value * 65.0 - 65.0,
                    "width" => e.width = (*value * 100.0).round().clamp(0.0, 100.0),
                    _ => {}
                }
                let _ = rec.set_echo(&e);
            } else {
                let mut r = scene.settings.reverb.clone().unwrap_or_default();
                match *field {
                    "on" => r.on = *value >= 0.5,
                    "type" => {
                        r.kind = totalcontrol_core::presets::algorithm_wire_to_leaf_gen(
                            value.round().clamp(0.0, 14.0) as u8,
                            reverb_fifteen,
                        )
                    }
                    "predelay" => r.pre_delay_ms = (*value * 999.0).round() as u16,
                    "lowcut" => r.low_cut_hz = (20.0 * 25.0f32.powf(value.clamp(0.0, 1.0))).round() as u16,
                    "highcut" => r.high_cut_hz = (2000.0 * 10.0f32.powf(value.clamp(0.0, 1.0))).round() as u16,
                    "roomscale" => r.room_scale = 0.5 + value.clamp(0.0, 1.0) * 2.5,
                    "attack" => r.attack_ms = (5.0 + value.clamp(0.0, 1.0) * 395.0).round() as u16,
                    "hold" => r.hold_ms = (5.0 + value.clamp(0.0, 1.0) * 395.0).round() as u16,
                    "release" => r.release_ms = (5.0 + value.clamp(0.0, 1.0) * 495.0).round() as u16,
                    "time" => r.reverb_time_ds = (1.0 + value.clamp(0.0, 1.0) * 49.0).round() as u16,
                    "highdamp" => r.high_damp_hz = (1000.0 * 20.0f32.powf(value.clamp(0.0, 1.0))).round() as u16,
                    "smooth" => r.smoothness = (*value * 100.0).round().clamp(0.0, 100.0) as u8,
                    "width" => r.width = (*value * 100.0).round().clamp(0.0, 100.0),
                    "volume" => r.volume_db = value * 65.0 - 65.0,
                    _ => {}
                }
                let _ = rec.set_reverb(&r);
            }
        }
        Message::RoomEqField { output, band, field, value } => {
            apply_room_eq_field(rec, scene, *output, *band, field, *value);
        }
        Message::FxReturnChanged(out, db) => {
            let _ = rec.set_fx_return(*out, *db);
        }
        Message::FxSendChanged(cid, db) => {
            let _ = rec.set_channel_fx_send(*cid, *db);
        }
        Message::LoopbackChanged(out, on) => {
            let _ = rec.set_loopback(*out, *on);
        }
        Message::StereoLinkChanged(cid, on) => {
            let pair = cid_index(*cid) / 2;
            match cid {
                ChannelId::Input(_) => {
                    let _ = rec.set_input_pair_linked(pair, *on);
                }
                ChannelId::Playback(_) => {
                    let _ = rec.set_playback_linked(pair, *on);
                }
                ChannelId::Output(_) => {
                    let _ = rec.set_output_linked(pair, *on);
                }
            }
        }
        Message::PitchChanged(p) => {
            let _ = rec.set_pitch(*p);
        }
        Message::WidthChanged(w) => {
            let _ = rec.set_width(*w);
        }
        Message::ChannelWidthChanged(cid, w) => {
            let _ = rec.set_channel_width(*cid, *w);
        }
        Message::InputMsProcChanged(idx, on) => {
            let _ = rec.set_input_ms_proc(*idx, *on);
        }
        Message::PlaybackMsProcChanged(idx, on) => {
            let _ = rec.set_playback_ms_proc(*idx, *on);
        }
        Message::PlaybackPhaseChanged(idx, on) => {
            let _ = rec.set_playback_phase(*idx, *on);
        }
        Message::An12Changed(on) => {
            let _ = rec.set_an12(*on);
        }
        Message::InputLinkChanged(on) => {
            let _ = rec.set_input_link(*on);
        }
        Message::EqForRecordChanged(on) => {
            let _ = rec.set_eq_for_record(*on);
        }
        Message::OpticalOutFormatChanged(spdif) => {
            let _ = rec.set_optical_out_format(*spdif);
        }
        Message::SpdifProfessionalChanged(on) => {
            let _ = rec.set_spdif_professional(*on);
        }
        Message::WordClockSingleSpeedChanged(on) => {
            let _ = rec.set_word_clock_single_speed(*on);
        }
        Message::WordClockTerminationChanged(on) => {
            let _ = rec.set_word_clock_termination(*on);
        }
        Message::CueChanged(cid, on) => {
            let index = cid_index(*cid);
            let _ = rec.set_cue(index, *on);
        }
        Message::PhaseChanged(cid, on) => {
            let (block, idx) = kind_block(*cid);
            rec.records.push(channel_record(block, idx as u8, 0x0007, if *on { 1.0 } else { 0.0 }));
        }
        Message::InputPhaseRight(idx, on) => {
            let _ = rec.set_input_phase_right(*idx, *on);
        }
        Message::OutputPhaseChanged(idx, on) => {
            let _ = rec.set_output_phase(*idx, *on);
        }
        Message::NoTrimChanged(idx, on) => {
            let _ = rec.set_no_trim(*idx, *on);
        }
        Message::TalkbackReceiveChanged(out, on) => {
            let v = if *on {
                scene.settings.talk_channel.map(|c| c as f32).unwrap_or(0.0)
            } else {
                -1.0
            };
            rec.records.push(channel_record(2, *out as u8, 0x0011, v));
        }
        Message::Dim(on) => {
            let _ = rec.set_dim_with(*on, scene.settings.dim_amount_db);
        }
        Message::SpeakerB(on) => {
            let _ = rec.set_speaker_b(*on);
        }
        Message::ControlRoomMono(on) => {
            let _ = rec.set_mono(*on);
        }
        Message::ExternalInput(on) => {
            let _ = rec.set_external_input(
                *on,
                scene.settings.external_input_channel,
                scene.settings.external_input_gain_db,
            );
        }
        Message::TalkbackChanged(on) => {
            st.talkback_on = *on;
            // Carry the configured source/dims, as the GUI path does;
            // a bare enable routes no talker audio.
            let config = crate::core_backend::talkback_config_from_settings(&scene.settings);
            let _ = rec.set_talkback_with(*on, &config);
        }
        Message::ControlRoomRecall => {
            // Recall sets the configured recall level and turns Dim off
            // inside the device op; it is not a Dim-off restore.
            let _ = rec.set_main_recall(scene.settings.recall_db);
        }
        Message::RmeMasterVolume(v) => {
            let pair = scene.settings.main_out.unwrap_or(0);
            let _ = rec.set_output_volume(pair, 0, *v);
            let _ = rec.set_output_volume(pair, 1, *v);
        }
        Message::RmeGainRight(idx, v) => {
            let _ = rec.set_input_gain_right(*idx, *v);
        }
        Message::RmeSelect(_, _) | Message::SelectOutput(_) => {}
        Message::RmeRename(cid, name) => {
            let (block, idx) = kind_block(*cid);
            let mut buf = [0u8; 16];
            for (i, b) in name.bytes().take(16).enumerate() {
                buf[i] = b;
            }
            for chunk in 0..4 {
                let mut value = [0u8; 4];
                value.copy_from_slice(&buf[chunk * 4..chunk * 4 + 4]);
                rec.records.push(channel_record(
                    block,
                    idx as u8,
                    0x0001 + ((chunk as u16) << 8),
                    f32::from_le_bytes(value),
                ));
            }
        }
        Message::RmeDynamicsField { channel, field, value } => {
            let mut d = scene_dynamics(scene, *channel);
            match *field {
                "gain" => d.gain_db = value * 60.0 - 30.0,
                "attack" => d.attack_ms = (value * 200.0).round() as u16,
                "release" => d.release_ms = (100.0 + value * 899.0).round() as u16,
                "comp_threshold" => d.comp_threshold_db = -60.0 + value * 60.0,
                "comp_ratio" => d.comp_ratio = 1.0 + value * 9.0,
                "exp_threshold" => d.exp_threshold_db = -99.0 + value * 69.0,
                "exp_ratio" => d.exp_ratio = 1.0 + value * 9.0,
                "auto_max_gain" => d.auto_max_gain_db = value * 18.0,
                "auto_headroom" => d.auto_headroom_db = 3.0 + value * 9.0,
                "auto_rise" => d.auto_rise_s = 0.1 + value * 9.8,
                _ => {}
            }
            let _ = rec.set_dynamics(*channel, &d);
        }
        Message::RmeToggle(t) => translate_toggle(*t, scene, rec, st, submix, &mut actions),
        Message::MackieAction(a) => translate_mackie(*a, scene, rec, &mut actions),
        Message::MackieHandshake(_, _) => {}
        Message::MackiePanNudge(cid, out, delta) => {
            let cur = match cid {
                ChannelId::Input(i) => scene.inputs.get(*i).and_then(|c| c.pans.get(*out)).copied().unwrap_or(0),
                ChannelId::Playback(i) => scene.playbacks.get(*i).and_then(|c| c.pans.get(*out)).copied().unwrap_or(0),
                ChannelId::Output(i) => scene.outputs.get(*i).map(|c| c.balance).unwrap_or(0),
            };
            let next = (cur as i32 + *delta as i32).clamp(-100, 100) as i8;
            let _ = rec.set_pan(*cid, *out, next);
        }
        Message::EncoderNudge { target, steps, mode } => {
            if let Some(idx) = target.strip_prefix("gain:").and_then(|s| s.parse::<usize>().ok()) {
                if let Some(input) = scene.inputs.get(idx) {
                    // Raw step: nudge by whole steps at the law's base step.
                    let step_db = match mode {
                        EncoderStep::Snap(s) => *s,
                        EncoderStep::Table => 0.5,
                    };
                    let cur = input.gain.unwrap_or(0) as i32;
                    let next = (cur + (*steps as f32 * step_db).round() as i32)
                        .clamp(0, u32::MAX as i32) as u32;
                    let _ = rec.set_gain(idx, next);
                }
            } else {
                // ARC encoder targets: main / phonesN / selected.  Step
                // the pair volume by the encoder law, both sides together.
                let pair = match target.as_str() {
                    "main" => scene.settings.main_out,
                    "selected" => Some(submix),
                    t => t
                        .strip_prefix("phones")
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|slot| match slot {
                            1 => scene.settings.phones_out,
                            2 => scene.settings.phones_2_out,
                            3 => scene.settings.phones_3_out,
                            4 => scene.settings.phones_4_out,
                            _ => None,
                        }),
                };
                if let Some(pair) = pair {
                    let gain = scene
                        .outputs
                        .get(pair * 2)
                        .map(|c| c.volume)
                        .unwrap_or(0.0);
                    let db_now = if gain <= 0.0 { -65.0 } else { 20.0 * gain.log10() };
                    let next_db = totalcontrol_core::controllers::engine::arc_encoder_db(
                        db_now, *steps, *mode,
                    );
                    let next = if next_db <= -65.0 {
                        0.0
                    } else {
                        10f32.powf(next_db / 20.0)
                    };
                    let _ = rec.set_output_volume(pair, 0, next);
                    let _ = rec.set_output_volume(pair, 1, next);
                }
            }
        }
        Message::Undo => act!("undo", serde_json::json!({})),
        Message::Redo => act!("redo", serde_json::json!({})),
        Message::SnapshotClicked(n) => {
            act!("snapshot_recall", serde_json::json!({ "slot": *n as usize - 1 }))
        }
        Message::LayoutClicked(n) => {
            act!("layout_recall", serde_json::json!({ "slot": *n as usize - 1 }))
        }
        Message::GroupLinkToggle(idx, link) => {
            let kind = match link {
                GroupLink::Mute => "mute",
                GroupLink::Solo => "solo",
                GroupLink::Fader => "fader",
            };
            // The storage index is already 0-based; the link action
            // takes it unchanged.
            act!(
                "group_link",
                serde_json::json!({ "kind": kind, "slot": *idx, "on": true })
            );
        }
    }
    actions
}

fn cid_index(cid: ChannelId) -> usize {
    match cid {
        ChannelId::Input(i) | ChannelId::Playback(i) | ChannelId::Output(i) => i,
    }
}

fn translate_toggle(
    t: RmeToggle,
    scene: &Scene,
    rec: &mut Recorder,
    st: &mut SurfaceState,
    submix: usize,
    actions: &mut Vec<(String, serde_json::Value)>,
) {
    use totalcontrol_core::RmeDevice as _;
    match t {
        RmeToggle::Mute(cid) => {
            let on = !muted(scene, cid);
            let _ = rec.set_mute(cid, on);
        }
        RmeToggle::Solo(cid) => {
            if solo_is_pfl(scene, cid) {
                let on = !pfl_value(scene, cid);
                let _ = rec.set_pfl(cid, on);
            } else {
                let on = !soloed(scene, cid);
                if matches!(cid, ChannelId::Output(_)) {
                    let _ = rec.set_solo(cid, on);
                } else {
                    let _ = rec.set_solo_at_display(cid, submix, on);
                }
            }
        }
        RmeToggle::Phase(cid) => {
            let cur = match cid {
                ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.phase),
                ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.phase),
                ChannelId::Output(i) => scene.outputs.get(i).is_some_and(|c| c.phase_l),
            };
            match cid {
                ChannelId::Input(i) => {
                    let _ = rec.set_phase(i, !cur);
                }
                ChannelId::Playback(i) => {
                    let _ = rec.set_playback_phase(i, !cur);
                }
                ChannelId::Output(i) => {
                    let _ = rec.set_output_phase(i, !cur);
                }
            }
        }
        RmeToggle::PhaseRight(cid) => {
            if let ChannelId::Input(i) = cid {
                let cur = scene.inputs.get(i ^ 1).is_some_and(|c| c.phase);
                let _ = rec.set_input_phase_right(i, !cur);
            }
            if let ChannelId::Playback(i) = cid {
                let cur = scene.playbacks.get(i ^ 1).is_some_and(|c| c.phase);
                let _ = rec.set_playback_phase(i ^ 1, !cur);
            }
        }
        RmeToggle::Phantom(idx) => {
            let cur = scene.inputs.get(idx).is_some_and(|c| c.phantom);
            let _ = rec.set_phantom(idx, !cur);
        }
        RmeToggle::Instrument(idx) => {
            let cur = scene.inputs.get(idx).is_some_and(|c| c.instrument);
            let _ = rec.set_instrument(idx, !cur);
        }
        RmeToggle::Pad(idx) => {
            let cur = scene.inputs.get(idx).is_some_and(|c| c.pad);
            let _ = rec.set_pad(idx, !cur);
        }
        RmeToggle::Autoset(idx) => {
            let cur = scene.inputs.get(idx).is_some_and(|c| c.autoset);
            let _ = rec.set_autoset(idx, !cur);
        }
        RmeToggle::MsProc(cid) => {
            let cur = match cid {
                ChannelId::Input(i) => scene.inputs.get(i).is_some_and(|c| c.ms_proc),
                ChannelId::Playback(i) => scene.playbacks.get(i).is_some_and(|c| c.ms_proc),
                ChannelId::Output(_) => false,
            };
            match cid {
                ChannelId::Input(i) => {
                    let _ = rec.set_input_ms_proc(i, !cur);
                }
                ChannelId::Playback(i) => {
                    let _ = rec.set_playback_ms_proc(i, !cur);
                }
                ChannelId::Output(_) => {}
            }
        }
        RmeToggle::Stereo(cid) => {
            let pair = cid_index(cid) / 2;
            match cid {
                ChannelId::Input(i) => {
                    let cur = scene.settings.input_pair_link.get(pair).copied().unwrap_or(true);
                    let _ = rec.set_input_pair_linked(pair, !cur);
                    let _ = i;
                }
                ChannelId::Playback(i) => {
                    let cur = scene.playbacks.get(i).is_some_and(|c| !c.split);
                    let _ = rec.set_playback_linked(pair, !cur);
                }
                ChannelId::Output(i) => {
                    let cur = scene.settings.output_link.get(pair).copied().unwrap_or(true);
                    let _ = rec.set_output_linked(pair, !cur);
                    let _ = i;
                }
            }
        }
        RmeToggle::Cue(idx) => {
            let cur = scene.outputs.get(idx).is_some_and(|c| c.cue);
            let _ = rec.set_cue(idx, !cur);
        }
        RmeToggle::TalkbackSel(idx) => {
            let cur = scene.outputs.get(idx).is_some_and(|c| c.talkback);
            let v = if cur {
                -1.0
            } else {
                scene.settings.talk_channel.map(|c| c as f32).unwrap_or(0.0)
            };
            rec.records.push(channel_record(2, idx as u8, 0x0011, v));
        }
        RmeToggle::NoTrim(idx) => {
            let cur = scene.outputs.get(idx).is_some_and(|c| c.no_trim);
            let _ = rec.set_no_trim(idx, !cur);
        }
        RmeToggle::Loopback(idx) => {
            let cur = scene.outputs.get(idx).is_some_and(|c| c.loopback);
            let _ = rec.set_loopback(idx, !cur);
        }
        RmeToggle::LowCutEnable(cid) => match cid {
            ChannelId::Input(i) => {
                let cur = scene_eq(scene, cid).low_cut_enabled;
                let _ = rec.set_eq_low_cut_enabled(i, !cur);
            }
            cid => {
                let mut eq = scene_eq(scene, cid);
                eq.low_cut_enabled = !eq.low_cut_enabled;
                let _ = rec.set_output_eq(cid_index(cid), &eq);
            }
        },
        RmeToggle::EqEnable(cid) => match cid {
            ChannelId::Input(i) => {
                let cur = scene_eq(scene, cid).enabled;
                let _ = rec.set_eq_enabled(i, !cur);
            }
            cid => {
                let mut eq = scene_eq(scene, cid);
                eq.enabled = !eq.enabled;
                let _ = rec.set_output_eq(cid_index(cid), &eq);
            }
        },
        RmeToggle::CompexpEnable(cid) => {
            let mut d = scene_dynamics(scene, cid);
            d.on = !d.on;
            let _ = rec.set_dynamics(cid, &d);
        }
        RmeToggle::AlevEnable(cid) => {
            let mut d = scene_dynamics(scene, cid);
            d.auto_level = !d.auto_level;
            let _ = rec.set_dynamics(cid, &d);
        }
        RmeToggle::GlobalMute => {
            let any = scene.inputs.iter().any(|c| c.mute)
                || scene.playbacks.iter().any(|c| c.mute)
                || scene.outputs.iter().any(|c| c.mute);
            fanout_mute(rec, scene, !any);
        }
        RmeToggle::GlobalSolo => {
            let any = scene.inputs.iter().any(|c| c.solo)
                || scene.playbacks.iter().any(|c| c.solo)
                || scene.outputs.iter().any(|c| c.solo);
            fanout_solo(rec, scene, !any);
            let _ = submix;
        }
        RmeToggle::MainDim => {
            let _ = rec.set_dim(!scene.settings.dim);
        }
        RmeToggle::MainSpeakerB => {
            let _ = rec.set_speaker_b(!scene.settings.speaker_b);
        }
        RmeToggle::MainMuteFx => {
            let _ = rec.set_mute_fx(!scene.settings.mute_fx);
        }
        RmeToggle::MainMono => {
            let _ = rec.set_mono(!scene.settings.mono);
        }
        RmeToggle::MainTalkback => {
            st.talkback_on = !st.talkback_on;
            let _ = rec.set_talkback(st.talkback_on);
        }
        RmeToggle::SpeakerBLinked => {
            let _ = rec.set_speaker_b_linked(!scene.settings.speaker_b_linked);
        }
        RmeToggle::ReverbEnable => {
            let mut r = scene.settings.reverb.clone().unwrap_or_default();
            r.on = !r.on;
            let _ = rec.set_reverb(&r);
        }
        RmeToggle::EchoEnable => {
            let mut e = scene.settings.echo.clone().unwrap_or_default();
            e.on = !e.on;
            let _ = rec.set_echo(&e);
        }
        RmeToggle::RoomEqEnable(idx) => {
            let cur = scene
                .outputs
                .get(idx)
                .and_then(|c| c.roomeq)
                .is_some_and(|r| r.enabled);
            apply_room_eq_field(rec, scene, idx, 0, "enable", if cur { 0.0 } else { 1.0 });
        }
    }
    let _ = actions;
}

fn fanout_mute(rec: &mut Recorder, scene: &Scene, on: bool) {
    let v = if on { 1.0 } else { 0.0 };
    for c in &scene.inputs {
        rec.records.push(channel_record(0, c.id as u8, 0x0002, v));
    }
    for c in &scene.playbacks {
        rec.records.push(channel_record(1, c.id as u8, 0x0002, v));
    }
    for c in &scene.outputs {
        rec.records.push(channel_record(2, c.id as u8, 0x0002, v));
    }
}

fn fanout_solo(rec: &mut Recorder, scene: &Scene, on: bool) {
    let _ = scene;
    rec.records.push(block3_record(0x0002, if on { 1.0 } else { 0.0 }));
}

fn translate_mackie(
    a: MackieAction,
    scene: &Scene,
    rec: &mut Recorder,
    actions: &mut Vec<(String, serde_json::Value)>,
) {
    use totalcontrol_core::RmeDevice as _;
    let main_pair = scene.settings.main_out.unwrap_or(0);
    match a {
        MackieAction::MasterMute => {
            let left = main_pair * 2;
            let on = !scene.outputs.get(left).is_some_and(|c| c.mute);
            let _ = rec.set_mute(ChannelId::Output(left), on);
            if scene.outputs.get(left + 1).is_some() {
                let _ = rec.set_mute(ChannelId::Output(left + 1), on);
            }
        }
        MackieAction::MasterSolo => {
            let left = main_pair * 2;
            let on = !scene.outputs.get(left).is_some_and(|c| c.solo);
            let _ = rec.set_solo(ChannelId::Output(left), on);
            if scene.outputs.get(left + 1).is_some() {
                let _ = rec.set_solo(ChannelId::Output(left + 1), on);
            }
        }
        MackieAction::SelectMainOut => {}
        MackieAction::CueMainOut => cue_pair(scene, rec, main_pair),
        MackieAction::CuePhones(slot) => {
            let pair = match slot {
                0 => scene.settings.phones_out,
                1 => scene.settings.phones_2_out,
                2 => scene.settings.phones_3_out,
                _ => scene.settings.phones_4_out,
            };
            if let Some(pair) = pair {
                cue_pair(scene, rec, pair);
            }
        }
    }
    let _ = actions;
}

fn cue_pair(scene: &Scene, rec: &mut Recorder, pair: usize) {
    use totalcontrol_core::RmeDevice as _;
    for (i, out) in scene.outputs.iter().enumerate() {
        let want = i / 2 == pair && i % 2 == 0;
        if out.cue != want {
            let _ = rec.set_cue(i, want);
        }
    }
}
