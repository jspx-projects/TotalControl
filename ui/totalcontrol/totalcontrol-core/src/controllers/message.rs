//! The surface message both controller executors emit.
//!
//! The generic engine, the Mackie codec and the RME OSC translator produce
//! these messages; the TCS surfaces and the GUI each convert them into
//! their own message enum with one exhaustive `From` match. Argument
//! shapes mirror the host enums they convert into.

use crate::channel::{EqBandType, InputLevel};
use crate::ChannelId;

use super::mackie::MackieAction;
use super::osc_rme::RmeToggle;

/// One group-link kind: mute, solo or fader membership of one group slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupLink {
    Mute,
    Solo,
    Fader,
}

/// The step law an ARC encoder turn applies, from the reference encoder
/// dispatch: the Default function walks a position-dependent fader
/// table, the 0.5 dB and 0.1 dB functions snap the target to their grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EncoderStep {
    /// Position-dependent fader table (Default function).
    Table,
    /// Snap the stepped value to the nearest multiple of the step.
    Snap(f32),
}

/// One controller-surface action in model terms.
#[derive(Debug, Clone)]
pub enum SurfaceMessage {
    VolumeChanged(ChannelId, usize, f32),
    PanChanged(ChannelId, usize, i8),
    Mute(ChannelId, bool),
    Solo(ChannelId, bool),
    Gain(usize, u32),
    RmeGainRight(usize, u32),
    Phantom(usize, bool),
    LevelChanged(usize, InputLevel),
    TrimChanged(ChannelId, f32),
    EqBandType(ChannelId, usize, EqBandType),
    EqBandFreq(ChannelId, usize, u16),
    EqBandQ(ChannelId, usize, f32),
    EqBandGain(ChannelId, usize, f32),
    EqLowCutFreq(ChannelId, u16),
    EqLowCutSlope(ChannelId, u8),
    RmeDynamicsField { channel: ChannelId, field: &'static str, value: f32 },
    OscRmeFx { echo: bool, field: &'static str, value: f32 },
    RoomEqField { output: usize, band: usize, field: &'static str, value: f32 },
    FxReturnChanged(usize, f32),
    FxSendChanged(ChannelId, f32),
    ChannelWidthChanged(ChannelId, f32),
    RmeRename(ChannelId, String),
    RmeMasterVolume(f32),
    RmeToggle(RmeToggle),
    RmeSelect(ChannelId, bool),
    SelectOutput(usize),
    CueChanged(ChannelId, bool),
    MackieAction(MackieAction),
    MackiePanNudge(ChannelId, usize, i16),
    MackieHandshake(usize, [u8; 4]),
    EncoderNudge { target: String, steps: i32, mode: EncoderStep },
    ExternalInput(bool),
    Dim(bool),
    SpeakerB(bool),
    ControlRoomMono(bool),
    TalkbackChanged(bool),
    ControlRoomRecall,
    SnapshotClicked(u8),
    LayoutClicked(u8),
    GroupLinkToggle(usize, GroupLink),
    Undo,
    Redo,
}
