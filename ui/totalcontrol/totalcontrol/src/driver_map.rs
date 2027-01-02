//! Device-protocol mapping tables for the UCX, UC and Babyface-classic.
//!
//! These tables map semantic fields to the device write path. The projection
//! reads them for field authority. The action path dispatches model-owned
//! writes through them. Rows that cannot be filled from the decoded protocol
//! are explicit `Open` or `Unsupported` rows, never a guessed address.

#![allow(dead_code)]

use std::sync::OnceLock;

use totalcontrol_core::fireface::protocol::req;
use totalcontrol_core::{ChannelId, RmeDevice};

use totalcontrol_protocol::{uc_input_binding, ucx_input_binding, Scalar, WireWrite};

use crate::mixer_model::{Family, FieldId, Value, WriteOutcome};
use crate::mixer_profile::DeviceProfile;
use crate::reset_defaults;

/// One device write path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceWrite {
    /// A UCX channel-register offset inside the channel block.
    UcxChannel { offset: u8 },
    /// A UCX vendor request outside the channel block.
    UcxVendor { request: u8 },
    /// A UCX matrix-cell write.
    UcxCell,
    /// A UC vendor request.
    UcVendor { request: u8 },
    /// A UC matrix-cell write.
    UcMatrix,
    /// The UC `0x1a` output-channel level; the `0x12` master is kept in step.
    UcOutputLevel,
    /// The served output fader is the fader column, not a register.
    FaderColumn,
    /// The value is host-only.
    HostOnly,
    /// The model has no such field.
    Unsupported,
    /// The protocol path is not settled.
    Open,
}

/// Whether the device can read the value back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readback {
    Device,
    None,
    Unknown,
}

/// One channel field's write rule. The rule expands to one row per family.
struct ChannelWrite {
    field: FieldId,
    families: &'static [Family],
    ucx: DeviceWrite,
    uc: DeviceWrite,
    readback: Readback,
    note: &'static str,
}

const ALL_FAMILIES: &[Family] = &[Family::Input, Family::Playback, Family::Output];
const INPUT_FAMILY: &[Family] = &[Family::Input];
const OUTPUT_FAMILY: &[Family] = &[Family::Output];
const INPUT_OUTPUT: &[Family] = &[Family::Input, Family::Output];
const INPUT_PLAYBACK: &[Family] = &[Family::Input, Family::Playback];
const PLAYBACK_OUTPUT: &[Family] = &[Family::Playback, Family::Output];
const PLAYBACK_FAMILY: &[Family] = &[Family::Playback];

const HOST: DeviceWrite = DeviceWrite::HostOnly;
const OPEN: DeviceWrite = DeviceWrite::Open;
const NO: DeviceWrite = DeviceWrite::Unsupported;

const fn ucx(offset: u8) -> DeviceWrite {
    DeviceWrite::UcxChannel { offset }
}

const UC_LEVELS: DeviceWrite = DeviceWrite::UcVendor { request: req::LEVELS };
const UC_PGA: DeviceWrite = DeviceWrite::UcVendor { request: req::PGA };
const UC_PHASE: DeviceWrite = DeviceWrite::UcVendor { request: req::PHASE };
const UC_LOOPBACK: DeviceWrite = DeviceWrite::UcVendor { request: req::LOOPBACK };
const UC_SETTINGS: DeviceWrite = DeviceWrite::UcVendor { request: req::SETTINGS };
const UC_DDS: DeviceWrite = DeviceWrite::UcVendor { request: req::DDS };
const UCX_LOOPBACK: DeviceWrite = DeviceWrite::UcxVendor { request: req::LOOPBACK };

/// The channel-field rules. Different families have different register maps.
static CHANNEL_WRITES: &[ChannelWrite] = &[
    ChannelWrite { field: FieldId::Label, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "block-5 name buffer" },
    ChannelWrite { field: FieldId::Link, families: &[Family::Input], ucx: ucx(0x02), uc: HOST, readback: Readback::Device, note: "UC pair link is host state" },
    ChannelWrite { field: FieldId::Link, families: &[Family::Output], ucx: ucx(0x04), uc: HOST, readback: Readback::Device, note: "UC pair link is host state" },
    ChannelWrite { field: FieldId::Link, families: PLAYBACK_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "playback pair is host state" },
    ChannelWrite { field: FieldId::Mute, families: &[Family::Input], ucx: ucx(0x00), uc: HOST, readback: Readback::Device, note: "UC mutes by zeroing sends" },
    ChannelWrite { field: FieldId::Mute, families: &[Family::Output], ucx: ucx(0x02), uc: DeviceWrite::UcOutputLevel, readback: Readback::Device, note: "UC mute writes zero level" },
    ChannelWrite { field: FieldId::Mute, families: PLAYBACK_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "mute zeroes the sends" },
    ChannelWrite { field: FieldId::FxReturn, families: OUTPUT_FAMILY, ucx: ucx(0x03), uc: NO, readback: Readback::Device, note: "UC has no FX return" },
    ChannelWrite { field: FieldId::FxReturn, families: &[Family::Input, Family::Playback], ucx: HOST, uc: NO, readback: Readback::None, note: "UC has no FX return" },
    ChannelWrite { field: FieldId::ReferenceLevel, families: INPUT_OUTPUT, ucx: ucx(0x08), uc: UC_LEVELS, readback: Readback::Device, note: "UC reference bits 6-11" },
    ChannelWrite { field: FieldId::Status04, families: PLAYBACK_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::PreampGain, families: INPUT_FAMILY, ucx: ucx(0x07), uc: UC_PGA, readback: Readback::Device, note: "" },
    ChannelWrite { field: FieldId::ChannelGain, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Status06, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Phase, families: &[Family::Input], ucx: ucx(0x06), uc: UC_PHASE, readback: Readback::Device, note: "UC phase has a channel code" },
    ChannelWrite { field: FieldId::Phase, families: &[Family::Output], ucx: ucx(0x07), uc: DeviceWrite::UcMatrix, readback: Readback::Device, note: "UC rewrites the output block" },
    ChannelWrite { field: FieldId::Phase, families: PLAYBACK_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "playback phase is host state" },
    ChannelWrite { field: FieldId::MsCoding, families: &[Family::Input], ucx: ucx(0x05), uc: DeviceWrite::UcMatrix, readback: Readback::Device, note: "UC writes the send matrix" },
    ChannelWrite { field: FieldId::MsCoding, families: PLAYBACK_FAMILY, ucx: DeviceWrite::UcxCell, uc: DeviceWrite::UcMatrix, readback: Readback::Device, note: "send matrix" },
    ChannelWrite { field: FieldId::MsCoding, families: OUTPUT_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "no output M/S" },
    ChannelWrite { field: FieldId::Width, families: &[Family::Input, Family::Playback], ucx: DeviceWrite::UcxCell, uc: DeviceWrite::UcMatrix, readback: Readback::Device, note: "send matrix" },
    ChannelWrite { field: FieldId::Width, families: OUTPUT_FAMILY, ucx: NO, uc: NO, readback: Readback::None, note: "width applies to inputs and playbacks" },
    ChannelWrite { field: FieldId::Pfl, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "monitoring state rewrites sends" },
    ChannelWrite { field: FieldId::FxSend, families: INPUT_FAMILY, ucx: ucx(0x01), uc: NO, readback: Readback::Device, note: "UC has no FX send" },
    ChannelWrite { field: FieldId::FxSend, families: PLAYBACK_FAMILY, ucx: DeviceWrite::UcxCell, uc: DeviceWrite::UcMatrix, readback: Readback::Device, note: "FX send is a matrix cell" },
    ChannelWrite { field: FieldId::Status0b, families: OUTPUT_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Loopback, families: OUTPUT_FAMILY, ucx: UCX_LOOPBACK, uc: UC_LOOPBACK, readback: Readback::None, note: "UC writes the 30-entry bank" },
    ChannelWrite { field: FieldId::Loopback, families: &[Family::Input, Family::Playback], ucx: HOST, uc: HOST, readback: Readback::None, note: "loopback is an output flag" },
    ChannelWrite { field: FieldId::Phantom, families: INPUT_FAMILY, ucx: ucx(0x08), uc: UC_LEVELS, readback: Readback::Device, note: "UC switch bit" },
    ChannelWrite { field: FieldId::Status0d, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Instrument, families: INPUT_FAMILY, ucx: ucx(0x09), uc: UC_LEVELS, readback: Readback::Device, note: "UC switch bit" },
    ChannelWrite { field: FieldId::Status0e, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Record, families: INPUT_FAMILY, ucx: ucx(0x03), uc: HOST, readback: Readback::Device, note: "record enable; the setter gate is the profile record-arm capability, not this column" },
    ChannelWrite { field: FieldId::Record, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "host record flag; gated by the profile record-arm capability" },
    ChannelWrite { field: FieldId::AutoSet, families: INPUT_FAMILY, ucx: ucx(0x0a), uc: NO, readback: Readback::Device, note: "UC has no AutoSet" },
    ChannelWrite { field: FieldId::Status10, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::TalkbackSelect, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "talkback route state" },
    ChannelWrite { field: FieldId::NoTrim, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "rewrites the sends" },
    ChannelWrite { field: FieldId::MirrorTo, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "host state" },
    ChannelWrite { field: FieldId::Pad, families: INPUT_FAMILY, ucx: NO, uc: UC_LEVELS, readback: Readback::Device, note: "UCX has no PAD; AN3/4 use Hi-Z" },
    ChannelWrite { field: FieldId::Status14, families: PLAYBACK_OUTPUT, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::LowCutEnabled, families: INPUT_OUTPUT, ucx: ucx(0x20), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqEnabled, families: INPUT_OUTPUT, ucx: ucx(0x40), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::LowCutSlope, families: INPUT_OUTPUT, ucx: ucx(0x22), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::LowCutFreq, families: INPUT_OUTPUT, ucx: ucx(0x21), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand1Freq, families: INPUT_OUTPUT, ucx: ucx(0x42), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand1Q, families: INPUT_OUTPUT, ucx: ucx(0x43), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand1Gain, families: INPUT_OUTPUT, ucx: ucx(0x44), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand2Freq, families: INPUT_OUTPUT, ucx: ucx(0x45), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand2Q, families: INPUT_OUTPUT, ucx: ucx(0x46), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand2Gain, families: INPUT_OUTPUT, ucx: ucx(0x47), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand3Freq, families: INPUT_OUTPUT, ucx: ucx(0x49), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand3Q, families: INPUT_OUTPUT, ucx: ucx(0x4a), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand3Gain, families: INPUT_OUTPUT, ucx: ucx(0x4b), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand1Type, families: INPUT_OUTPUT, ucx: ucx(0x41), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::EqBand3Type, families: INPUT_OUTPUT, ucx: ucx(0x48), uc: NO, readback: Readback::Device, note: "UC has no EQ" },
    ChannelWrite { field: FieldId::AutoLevelEnabled, families: INPUT_OUTPUT, ucx: ucx(0x80), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::DynamicsEnabled, families: INPUT_OUTPUT, ucx: ucx(0x60), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::AutoMaxGain, families: INPUT_OUTPUT, ucx: ucx(0x81), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::AutoHeadroom, families: INPUT_OUTPUT, ucx: ucx(0x82), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::AutoRise, families: INPUT_OUTPUT, ucx: ucx(0x83), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::CompGain, families: INPUT_OUTPUT, ucx: ucx(0x61), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::CompAttack, families: INPUT_OUTPUT, ucx: ucx(0x62), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::CompRelease, families: INPUT_OUTPUT, ucx: ucx(0x63), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::CompThreshold, families: INPUT_OUTPUT, ucx: ucx(0x64), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::CompRatio, families: INPUT_OUTPUT, ucx: ucx(0x65), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::ExpThreshold, families: INPUT_OUTPUT, ucx: ucx(0x66), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::ExpRatio, families: INPUT_OUTPUT, ucx: ucx(0x67), uc: NO, readback: Readback::Device, note: "UC has no dynamics" },
    ChannelWrite { field: FieldId::HideState, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "layout hide state" },
    ChannelWrite { field: FieldId::LayoutOpenClose, families: INPUT_FAMILY, ucx: HOST, uc: HOST, readback: Readback::None, note: "status leaf" },
    ChannelWrite { field: FieldId::Reserved1, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "layout mask" },
    ChannelWrite { field: FieldId::OutputStripLevel, families: OUTPUT_FAMILY, ucx: ucx(0x00), uc: DeviceWrite::UcOutputLevel, readback: Readback::Device, note: "UC 0x1a level with the 0x12 master" },
    ChannelWrite { field: FieldId::OutputStripBalance, families: OUTPUT_FAMILY, ucx: ucx(0x01), uc: DeviceWrite::UcOutputLevel, readback: Readback::Device, note: "UC balance is two channel levels" },
    ChannelWrite { field: FieldId::ChannelTrim, families: ALL_FAMILIES, ucx: HOST, uc: HOST, readback: Readback::None, note: "host trim" },
];

/// One expanded driver row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DriverRow {
    pub family: Family,
    pub field: FieldId,
    pub write: DeviceWrite,
    pub readback: Readback,
    pub note: &'static str,
}

impl DriverRow {
    /// Execute one channel-field write through the device API.
    ///
    /// The input boolean rows are the implemented channel scalars.  The row's
    /// write path selects the model-specific device operation; the device API
    /// performs it.  A row that is open or unsupported is rejected before any
    /// device call.
    /// Execute this row through the writing machine when the row's
    /// wire form has a matching atomic binding (UCX channel word, or
    /// UC vendor/masked-register request). Returns `None` outside
    /// that case; the caller keeps its setter path.
    fn execute_binding<D: RmeDevice>(
        &self,
        device: &mut D,
        channel: ChannelId,
        scalar: Scalar,
    ) -> Option<WriteOutcome> {
        let binding = match self.write {
            DeviceWrite::UcxChannel { offset } => {
                let binding = ucx_input_binding(self.field)?;
                match binding.wire {
                    WireWrite::UcxChannelWord { offset: bound } if bound == offset => binding,
                    _ => return None,
                }
            }
            DeviceWrite::UcVendor { request } => {
                let binding = uc_input_binding(self.field)?;
                let bound_request = match binding.wire {
                    WireWrite::UcVendor { request: bound }
                    | WireWrite::UcMaskedRegister {
                        request: bound, ..
                    } => bound,
                    _ => return None,
                };
                if bound_request != request {
                    return None;
                }
                binding
            }
            _ => return None,
        };
        if binding.family != self.family {
            return None;
        }
        Some(match device.apply_binding(binding, channel, None, scalar) {
            Ok(()) => WriteOutcome::Acked,
            Err(error) => {
                log::warn!("binding write failed for {:?}: {error}", self.field);
                WriteOutcome::TimedOut
            }
        })
    }

    pub fn execute<D: RmeDevice>(
        &self,
        device: &mut D,
        channel: ChannelId,
        value: Value,
    ) -> WriteOutcome {
        if matches!(self.write, DeviceWrite::Unsupported | DeviceWrite::Open) {
            return WriteOutcome::Rejected;
        }
        match (self.family, self.field) {
            (Family::Input, FieldId::Mute) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                match device.set_mute(channel, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input mute write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Phase) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_phase(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input phase write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Phantom) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_input_phantom(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input phantom write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Instrument) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_input_instrument(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input instrument write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Record) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_input_record(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input record write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::AutoSet) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_autoset(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input AutoSet write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Pad) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Bool(on)) {
                    return outcome;
                }
                match device.set_input_pad(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input pad write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::Width) => {
                let Value::Number(width) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_channel_width(channel, width) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input {index} width write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::PreampGain) => {
                let Value::Number(gain) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                let gain = gain.round().max(0.0) as u32;
                if let Some(outcome) =
                    self.execute_binding(device, channel, Scalar::Index(gain))
                {
                    return outcome;
                }
                match device.set_input_gain(index, gain) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input {index} gain write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::ReferenceLevel) => {
                let Value::Number(code) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                let raw = code.round().clamp(0.0, 255.0) as u16;
                if let Some(outcome) =
                    self.execute_binding(device, channel, Scalar::Index(raw as u32))
                {
                    return outcome;
                }
                match device.set_ref_level(index, raw) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input {index} reference level write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::FxSend) => {
                let Value::Number(db) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                if let Some(outcome) = self.execute_binding(device, channel, Scalar::Number(db))
                {
                    return outcome;
                }
                match device.set_channel_fx_send(channel, db) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input {index} FX send write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, FieldId::MsCoding) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Input(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_input_ms_proc(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("input {index} M/S write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Input, field) if is_input_eq_field(field) => {
                execute_input_eq(self, device, channel, field, value)
            }
            (Family::Input, field) if is_input_dynamics_field(field) => {
                execute_input_dynamics(self, device, channel, field, value)
            }
            (Family::Playback, FieldId::Mute) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Playback(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_mute(ChannelId::Playback(index), on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("playback {index} mute write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Playback, FieldId::MsCoding) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Playback(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_playback_ms_proc(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("playback {index} M/S write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Playback, FieldId::Width) => {
                let Value::Number(width) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Playback(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_channel_width(channel, width) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("playback {index} width write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Playback, FieldId::Phase) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Playback(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_playback_phase(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("playback {index} phase write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Playback, FieldId::FxSend) => {
                let Value::Number(db) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Playback(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_channel_fx_send(channel, db) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("playback {index} FX send write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Output, FieldId::Phase) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Output(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_output_phase(index, on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("output {index} phase write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Output, FieldId::Mute) => {
                let Value::Bool(on) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Output(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_mute(ChannelId::Output(index), on) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("output {index} mute write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Output, FieldId::OutputFaderLevel) => {
                let Value::Number(db) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Output(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                let gain = if db <= -65.0 { 0.0 } else { 10f32.powf(db / 20.0) };
                match device.set_output_volume(index / 2, index % 2, gain) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("output {index} fader write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Output, FieldId::OutputFaderBalance) => {
                let Value::Number(balance) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Output(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                let balance = (balance * 100.0).clamp(-100.0, 100.0) as i8;
                match device.set_pan(ChannelId::Output(index), 0, balance) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("output {index} balance write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            (Family::Output, FieldId::FxReturn) => {
                let Value::Number(db) = value else {
                    return WriteOutcome::Rejected;
                };
                let ChannelId::Output(index) = channel else {
                    return WriteOutcome::Rejected;
                };
                match device.set_fx_return(index, db) {
                    Ok(()) => WriteOutcome::Acked,
                    Err(error) => {
                        log::warn!("output {index} FX return write failed: {error}");
                        WriteOutcome::TimedOut
                    }
                }
            }
            _ => WriteOutcome::Rejected,
        }
    }
}

/// Whether one field lives in the input EQ state object.
fn is_input_eq_field(field: FieldId) -> bool {
    matches!(
        field,
        FieldId::LowCutEnabled
            | FieldId::EqEnabled
            | FieldId::LowCutSlope
            | FieldId::LowCutFreq
            | FieldId::EqBand1Freq
            | FieldId::EqBand1Q
            | FieldId::EqBand1Gain
            | FieldId::EqBand2Freq
            | FieldId::EqBand2Q
            | FieldId::EqBand2Gain
            | FieldId::EqBand3Freq
            | FieldId::EqBand3Q
            | FieldId::EqBand3Gain
            | FieldId::EqBand1Type
            | FieldId::EqBand3Type
    )
}

/// Execute one input EQ write through the decoded granular setters.
fn execute_input_eq<D: RmeDevice>(
    row: &DriverRow,
    device: &mut D,
    channel: ChannelId,
    field: FieldId,
    value: Value,
) -> WriteOutcome {
    let ChannelId::Input(index) = channel else {
        return WriteOutcome::Rejected;
    };
    // Binding first: scalar conversion mirrors the setter arms below.
    let scalar = match field {
        FieldId::EqEnabled | FieldId::LowCutEnabled => match value {
            Value::Bool(on) => Some(Scalar::Bool(on)),
            _ => None,
        },
        FieldId::LowCutSlope => match value {
            Value::Number(code) => {
                Some(Scalar::Index(reset_defaults::low_cut_slope_db(code) as u32))
            }
            _ => None,
        },
        FieldId::EqBand1Type | FieldId::EqBand3Type => match value {
            Value::Number(code) => {
                Some(Scalar::Index(code.round().clamp(0.0, 3.0) as u32))
            }
            _ => None,
        },
        _ => match value {
            Value::Number(number) => Some(Scalar::Number(number)),
            _ => None,
        },
    };
    if let Some(scalar) = scalar {
        if let Some(outcome) = row.execute_binding(device, channel, scalar) {
            return outcome;
        }
    }
    let result = match field {
        FieldId::LowCutEnabled => {
            let Value::Bool(on) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_low_cut_enabled(index, on)
        }
        FieldId::EqEnabled => {
            let Value::Bool(on) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_enabled(index, on)
        }
        FieldId::LowCutSlope => {
            let Value::Number(code) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_low_cut_slope(index, reset_defaults::low_cut_slope_db(code))
        }
        FieldId::LowCutFreq => {
            let Value::Number(hz) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_low_cut_freq(index, hz.round().clamp(20.0, 500.0) as u16)
        }
        FieldId::EqBand1Freq => {
            let Value::Number(hz) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_freq(index, 0, hz.round().clamp(20.0, 20_000.0) as u16)
        }
        FieldId::EqBand1Q => {
            let Value::Number(q) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_q(index, 0, q)
        }
        FieldId::EqBand1Gain => {
            let Value::Number(db) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_gain(index, 0, db)
        }
        FieldId::EqBand2Freq => {
            let Value::Number(hz) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_freq(index, 1, hz.round().clamp(20.0, 20_000.0) as u16)
        }
        FieldId::EqBand2Q => {
            let Value::Number(q) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_q(index, 1, q)
        }
        FieldId::EqBand2Gain => {
            let Value::Number(db) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_gain(index, 1, db)
        }
        FieldId::EqBand3Freq => {
            let Value::Number(hz) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_freq(index, 2, hz.round().clamp(20.0, 20_000.0) as u16)
        }
        FieldId::EqBand3Q => {
            let Value::Number(q) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_q(index, 2, q)
        }
        FieldId::EqBand3Gain => {
            let Value::Number(db) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_gain(index, 2, db)
        }
        FieldId::EqBand1Type => {
            let Value::Number(code) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_type(index, 0, reset_defaults::band_type_from_code(0, code))
        }
        FieldId::EqBand3Type => {
            let Value::Number(code) = value else {
                return WriteOutcome::Rejected;
            };
            device.set_eq_band_type(index, 2, reset_defaults::band_type_from_code(2, code))
        }
        _ => return WriteOutcome::Rejected,
    };
    match result {
        Ok(()) => WriteOutcome::Acked,
        Err(error) => {
            log::warn!("input EQ {field:?} write failed: {error}");
            WriteOutcome::TimedOut
        }
    }
}

/// Whether one field lives in the input dynamics state object.
fn is_input_dynamics_field(field: FieldId) -> bool {
    matches!(
        field,
        FieldId::AutoLevelEnabled
            | FieldId::DynamicsEnabled
            | FieldId::AutoMaxGain
            | FieldId::AutoHeadroom
            | FieldId::AutoRise
            | FieldId::CompGain
            | FieldId::CompAttack
            | FieldId::CompRelease
            | FieldId::CompThreshold
            | FieldId::CompRatio
            | FieldId::ExpThreshold
            | FieldId::ExpRatio
    )
}

/// Execute one input dynamics write through the whole-struct device setter.
fn execute_input_dynamics<D: RmeDevice>(
    row: &DriverRow,
    device: &mut D,
    channel: ChannelId,
    field: FieldId,
    value: Value,
) -> WriteOutcome {
    let ChannelId::Input(index) = channel else {
        return WriteOutcome::Rejected;
    };
    let number = match value {
        Value::Bool(on) => {
            if on {
                1.0
            } else {
                0.0
            }
        }
        Value::Number(number) => number,
        _ => return WriteOutcome::Rejected,
    };
    let Some(property) = crate::remote_map::channel_property(Family::Input, field) else {
        return WriteOutcome::Rejected;
    };
    // Binding first when a dynamics block exists to mutate. Without
    // one the setter path below rejects, as before.
    let has_dynamics = device
        .inputs()
        .get(index)
        .is_some_and(|input| input.dynamics.is_some());
    if has_dynamics {
        if let Some(outcome) = row.execute_binding(device, channel, Scalar::Number(number)) {
            return outcome;
        }
    }
    let dynamics = {
        let Some(input) = device.inputs_mut().get_mut(index) else {
            return WriteOutcome::Rejected;
        };
        if !reset_defaults::write_input(input, property, number) {
            return WriteOutcome::Rejected;
        }
        input.dynamics
    };
    let Some(dynamics) = dynamics else {
        return WriteOutcome::Rejected;
    };
    match device.set_dynamics(ChannelId::Input(index), &dynamics) {
        Ok(()) => WriteOutcome::Acked,
        Err(error) => {
            log::warn!("input dynamics {field:?} write failed: {error}");
            WriteOutcome::TimedOut
        }
    }
}

fn expand(ucx: bool) -> Vec<DriverRow> {
    let mut rows = Vec::new();
    for rule in CHANNEL_WRITES {
        for &family in rule.families {
            rows.push(DriverRow {
                family,
                field: rule.field,
                write: if ucx { rule.ucx } else { rule.uc },
                readback: rule.readback,
                note: rule.note,
            });
        }
    }
    rows
}

/// The Babyface-classic rows: the UC column's write laws where the
/// classic shares them (mic gain `0x1a`, the `0x17` settings register
/// for +48 V and Hi-Z, the `0x12` matrix and masters behind the output
/// level), with every field the classic does not implement marked
/// `Unsupported` instead of inheriting a UC write.  The backend owns
/// the actual writes through its `RmeDevice` setters; these rows carry
/// authority and rejection only.
fn expand_babyface_classic() -> Vec<DriverRow> {
    expand_ucbf("Babyface-classic has no such field", true)
}

/// The Babyface Pro rows: the classic expansion minus the Pad
/// override.  The Pro owns a pad switch on inputs 0/1 (the backend
/// rejects it on every other input); every other field the classic
/// does not implement stays unsupported.
fn expand_babyface_pro() -> Vec<DriverRow> {
    expand_ucbf("Babyface Pro has no such field", false)
}

fn expand_ucbf(note: &'static str, pad_unsupported: bool) -> Vec<DriverRow> {
    let mut rows = expand(false);
    for row in &mut rows {
        let unsupported = matches!(
            (row.family, row.field),
            (Family::Input | Family::Output, FieldId::ReferenceLevel)
                | (Family::Input | Family::Output, FieldId::Phase)
                | (Family::Output, FieldId::Loopback)
                | (Family::Input | Family::Playback, FieldId::Width)
                | (Family::Input | Family::Playback, FieldId::MsCoding)
                | (Family::Playback, FieldId::FxSend)
        ) || (pad_unsupported
            && matches!((row.family, row.field), (Family::Input, FieldId::Pad)));
        if unsupported {
            row.write = NO;
            row.readback = Readback::None;
            row.note = note;
        }
    }
    rows
}

/// The device maps.
pub struct DriverMap {
    pub model: &'static str,
    pub rows: fn() -> &'static [DriverRow],
}

pub static UCX: DriverMap = DriverMap {
    model: "Fireface UCX",
    rows: ucx_rows,
};

pub static UC: DriverMap = DriverMap {
    model: "Fireface UC",
    rows: uc_rows,
};

pub static BABYFACE_CLASSIC: DriverMap = DriverMap {
    model: "Babyface-classic",
    rows: babyface_classic_rows,
};

pub static BABYFACE_PRO: DriverMap = DriverMap {
    model: "Babyface Pro",
    rows: babyface_pro_rows,
};

/// The simulation map for every profile without decoded hardware
/// rows. Such a profile is served only as a mock simulation — no
/// hardware backend binds it — so its rows execute through the
/// generic device setters the mock implements. The rows are the
/// UCX column: the same rows the projection's other/cell authority
/// already uses for every non-UC profile, and the mock routes the
/// binding writes to the same setters. Authority on a simulation
/// says the mock owns the value, never that hardware does.
pub static SIMULATION: DriverMap = DriverMap {
    model: "Simulation",
    rows: ucx_rows,
};

pub fn ucx_rows() -> &'static [DriverRow] {
    static ROWS: OnceLock<Vec<DriverRow>> = OnceLock::new();
    ROWS.get_or_init(|| expand(true))
}

pub fn uc_rows() -> &'static [DriverRow] {
    static ROWS: OnceLock<Vec<DriverRow>> = OnceLock::new();
    ROWS.get_or_init(|| expand(false))
}

pub fn babyface_classic_rows() -> &'static [DriverRow] {
    static ROWS: OnceLock<Vec<DriverRow>> = OnceLock::new();
    ROWS.get_or_init(expand_babyface_classic)
}

pub fn babyface_pro_rows() -> &'static [DriverRow] {
    static ROWS: OnceLock<Vec<DriverRow>> = OnceLock::new();
    ROWS.get_or_init(expand_babyface_pro)
}

/// Whether a profile is the UC class. The one place the UC/UCX
/// class split is decided: resolved through [`for_profile`], so an
/// unknown profile panics here instead of silently taking the UCX
/// rows (generic-audit I15).
pub fn is_uc_profile(profile: &DeviceProfile) -> bool {
    matches!(
        profile.id,
        totalcontrol_core::profile::ProfileId::UcPc | totalcontrol_core::profile::ProfileId::UcAp
    )
}

/// Whether a profile is the UCX class.
pub fn is_ucx_profile(profile: &DeviceProfile) -> bool {
    matches!(
        profile.id,
        totalcontrol_core::profile::ProfileId::UcxIf0
            | totalcontrol_core::profile::ProfileId::UcxIf5
    )
}

/// Whether a profile is the Babyface-classic.
pub fn is_babyface_classic_profile(profile: &DeviceProfile) -> bool {
    profile.id == totalcontrol_core::profile::ProfileId::BabyfaceClassic
}

/// Whether a profile is a UcBf Babyface (classic or Pro).
pub fn is_ucbf_profile(profile: &DeviceProfile) -> bool {
    matches!(
        profile.id,
        totalcontrol_core::profile::ProfileId::BabyfaceClassic
            | totalcontrol_core::profile::ProfileId::BabyfacePro
    )
}

/// The driver map for one semantic device profile.
pub fn for_profile(profile: &DeviceProfile) -> &'static DriverMap {
    // Exact match on the profile id: a hardware-served profile must
    // never receive another class's rows. Only the UC, UCX and
    // Babyface-classic classes have decoded driver rows today. Every
    // other profile is served only as a mock simulation (no hardware
    // backend binds it), so it takes the simulation map, whose rows
    // execute through the mock's generic setters; a real unit would
    // fail to open long before this map is consulted.
    match profile.id {
        totalcontrol_core::profile::ProfileId::UcPc
        | totalcontrol_core::profile::ProfileId::UcAp => &UC,
        totalcontrol_core::profile::ProfileId::UcxIf0
        | totalcontrol_core::profile::ProfileId::UcxIf5 => &UCX,
        totalcontrol_core::profile::ProfileId::BabyfaceClassic => &BABYFACE_CLASSIC,
        totalcontrol_core::profile::ProfileId::BabyfacePro => &BABYFACE_PRO,
        _ => &SIMULATION,
    }
}

/// Cell writes: the target is one matrix crosspoint.
pub static CELL_ROWS: &[(FieldId, DeviceWrite, DeviceWrite, Readback, &str)] = &[
    (FieldId::CellLevel, DeviceWrite::UcxCell, DeviceWrite::UcMatrix, Readback::Device, "matrix level"),
    (FieldId::CellPan, DeviceWrite::UcxCell, DeviceWrite::UcMatrix, Readback::Device, "UC pans by split gains"),
    (FieldId::CellFlags, DeviceWrite::UcxCell, HOST, Readback::Device, "UC flags are host state"),
];

/// Other rows: faders, monitor and settings.
pub static OTHER_ROWS: &[(FieldId, DeviceWrite, DeviceWrite, Readback, &str)] = &[
    (FieldId::OutputFaderLevel, DeviceWrite::FaderColumn, DeviceWrite::FaderColumn, Readback::None, "served fader column"),
    (FieldId::OutputFaderBalance, DeviceWrite::FaderColumn, DeviceWrite::FaderColumn, Readback::None, "served fader column"),
    (FieldId::OutputFaderProperty, DeviceWrite::FaderColumn, DeviceWrite::FaderColumn, Readback::None, "served fader column"),
    (FieldId::MonitorLevel, OPEN, OPEN, Readback::Unknown, "monitor map open"),
    (FieldId::MonitorMute, OPEN, OPEN, Readback::Unknown, "monitor map open"),
    (FieldId::SampleRate, UC_SETTINGS, HOST, Readback::Unknown, "UC rate follows the host stream"),
    (FieldId::ClockSource, UC_SETTINGS, UC_SETTINGS, Readback::Device, "options word clock field"),
    (FieldId::Pitch, UC_DDS, UC_DDS, Readback::None, "DDS clock word"),
    (FieldId::LineInRef, DeviceWrite::Unsupported, HOST, Readback::None, "UC Gain-tab line input reference"),
    (FieldId::LineInRef_58, HOST, DeviceWrite::Unsupported, Readback::None, "UCX line input 5-8 reference group"),
    (FieldId::LineOutRef, HOST, HOST, Readback::Device, "line output reference group"),
    (FieldId::PhonesRef, HOST, HOST, Readback::Device, "Phones reference"),
];

impl DriverMap {
    pub fn row(&self, family: Family, field: FieldId) -> Option<&'static DriverRow> {
        (self.rows)().iter().find(|row| row.family == family && row.field == field)
    }
}

/// The non-channel row of one field, when the field is not in the channel map.
pub fn other_row(
    profile: &DeviceProfile,
    family: Family,
    field: FieldId,
) -> Option<DriverRow> {
    let (_, ucx, uc, readback, note) = OTHER_ROWS
        .iter()
        .find(|(id, _, _, _, _)| *id == field)?;
    // The Babyface-classic takes the UCX column except where its
    // backend owns no write: the rate follows the host stream and
    // there is no pitch/DDS control.
    let write = if is_ucbf_profile(profile) {
        match field {
            FieldId::Pitch => NO,
            FieldId::SampleRate => HOST,
            _ => *ucx,
        }
    } else if is_uc_profile(profile) {
        *uc
    } else {
        *ucx
    };
    Some(DriverRow {
        family,
        field,
        write,
        readback: *readback,
        note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer_model::{Scope, REGISTRY};
    use std::collections::BTreeSet;

    fn assert_coverage(map: &DriverMap) {
        for spec in REGISTRY {
            if !spec.scopes.contains(&Scope::Channel) {
                continue;
            }
            for &family in spec.families {
                if matches!(
                    spec.id,
                    FieldId::OutputFaderLevel
                        | FieldId::OutputFaderBalance
                        | FieldId::OutputFaderProperty
                ) {
                    assert!(OTHER_ROWS.iter().any(|(field, _, _, _, _)| *field == spec.id));
                    continue;
                }
                assert!(
                    map.row(family, spec.id).is_some(),
                    "{} does not cover {:?} / {:?}",
                    map.model,
                    spec.id,
                    family
                );
            }
        }
        let keys: BTreeSet<_> = (map.rows)().iter().map(|row| (row.family, row.field)).collect();
        assert_eq!(keys.len(), (map.rows)().len(), "{}", map.model);
    }

    #[test]
    fn the_ucx_map_covers_every_served_channel_field() {
        assert_coverage(&UCX);
    }

    #[test]
    fn the_uc_map_covers_every_served_channel_field() {
        assert_coverage(&UC);
    }

    #[test]
    fn the_babyface_classic_map_covers_every_served_channel_field() {
        assert_coverage(&BABYFACE_CLASSIC);
    }

    #[test]
    fn the_babyface_pro_map_covers_every_served_channel_field() {
        assert_coverage(&BABYFACE_PRO);
    }

    #[test]
    fn the_babyface_pro_keeps_the_pad_write_the_classic_lacks() {
        // The Pro pad is a real switch-word write; the classic has none.
        assert_ne!(
            BABYFACE_PRO
                .row(Family::Input, FieldId::Pad)
                .unwrap()
                .write,
            DeviceWrite::Unsupported
        );
        assert_eq!(
            BABYFACE_CLASSIC
                .row(Family::Input, FieldId::Pad)
                .unwrap()
                .write,
            DeviceWrite::Unsupported
        );
        // Everything else unsupported on the classic stays unsupported.
        for (family, field) in [
            (Family::Input, FieldId::ReferenceLevel),
            (Family::Output, FieldId::Phase),
            (Family::Playback, FieldId::FxSend),
        ] {
            assert_eq!(
                BABYFACE_PRO.row(family, field).unwrap().write,
                DeviceWrite::Unsupported,
                "{field:?}/{family:?}"
            );
        }
    }

    #[test]
    fn the_simulation_map_covers_every_served_channel_field() {
        assert_coverage(&SIMULATION);
    }

    #[test]
    fn the_babyface_classic_shares_the_uc_preamp_and_settings_writes() {
        // Mic gain `0x1a`, +48 V/Hi-Z on the `0x17` settings register,
        // and the output level behind the `0x12` master.
        assert_eq!(
            BABYFACE_CLASSIC
                .row(Family::Input, FieldId::PreampGain)
                .unwrap()
                .write,
            DeviceWrite::UcVendor { request: req::PGA }
        );
        assert_eq!(
            BABYFACE_CLASSIC
                .row(Family::Input, FieldId::Phantom)
                .unwrap()
                .write,
            DeviceWrite::UcVendor { request: req::LEVELS }
        );
        assert_eq!(
            BABYFACE_CLASSIC
                .row(Family::Output, FieldId::OutputStripLevel)
                .unwrap()
                .write,
            DeviceWrite::UcOutputLevel
        );
        // Fields the classic does not implement must not inherit a UC
        // write.
        for (family, field) in [
            (Family::Input, FieldId::ReferenceLevel),
            (Family::Output, FieldId::ReferenceLevel),
            (Family::Input, FieldId::Phase),
            (Family::Output, FieldId::Phase),
            (Family::Input, FieldId::Pad),
            (Family::Output, FieldId::Loopback),
            (Family::Input, FieldId::Width),
            (Family::Playback, FieldId::MsCoding),
            (Family::Playback, FieldId::FxSend),
        ] {
            assert_eq!(
                BABYFACE_CLASSIC.row(family, field).unwrap().write,
                DeviceWrite::Unsupported,
                "{field:?}/{family:?}"
            );
        }
    }

    #[test]
    fn the_known_ucx_and_uc_paths_are_distinct() {
        assert_eq!(
            UCX.row(Family::Input, FieldId::PreampGain).unwrap().write,
            DeviceWrite::UcxChannel { offset: 0x07 }
        );
        assert_eq!(
            UC.row(Family::Input, FieldId::PreampGain).unwrap().write,
            DeviceWrite::UcVendor { request: req::PGA }
        );
        assert_eq!(
            UCX.row(Family::Output, FieldId::OutputStripLevel).unwrap().write,
            DeviceWrite::UcxChannel { offset: 0x00 }
        );
        assert_eq!(
            UC.row(Family::Output, FieldId::OutputStripLevel).unwrap().write,
            DeviceWrite::UcOutputLevel
        );
        assert_eq!(
            UCX.row(Family::Output, FieldId::Loopback).unwrap().write,
            DeviceWrite::UcxVendor { request: req::LOOPBACK }
        );
        assert_eq!(
            UC.row(Family::Input, FieldId::Phantom).unwrap().write,
            DeviceWrite::UcVendor { request: req::LEVELS }
        );
    }

    #[test]
    fn the_uc_has_no_dsp_fields() {
        for field in [
            FieldId::EqEnabled,
            FieldId::LowCutEnabled,
            FieldId::DynamicsEnabled,
            FieldId::FxSend,
            FieldId::FxReturn,
        ] {
            for family in [Family::Input, Family::Output] {
                if let Some(row) = UC.row(family, field) {
                    assert_eq!(row.write, DeviceWrite::Unsupported, "{field:?}/{family:?}");
                }
            }
        }
    }

    #[test]
    fn cell_and_other_rows_cover_the_non_channel_fields() {
        assert!(CELL_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::CellLevel));
        assert!(CELL_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::CellPan));
        assert!(CELL_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::CellFlags));
        assert!(OTHER_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::OutputFaderLevel));
        assert!(OTHER_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::MonitorLevel));
        assert!(OTHER_ROWS.iter().any(|(field, _, _, _, _)| *field == FieldId::SampleRate));
    }
}
