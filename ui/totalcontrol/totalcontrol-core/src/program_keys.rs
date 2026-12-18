//! Shared ProgramKeys executor: remote-control key and encoder actions.
//!
//! One execution law for every remote path — the original ARC forwarded
//! by the device in register word `0x3f03`, the forwarded ARC USB keys
//! in `0x3f06` (802 generation >= 0x14), and the device-bank words a
//! backend decodes from its own transport.  Backends decode their wire
//! words into key edges and encoder steps and call into this module;
//! the mixer action itself is executed once, here, through the
//! [`RmeDevice`] trait.
//!
//! Assignments are the TotalMix FX device-bank / PC-bank defaults
//! (`FUN_1400d2070`).  Editing them is host configuration that does not
//! exist yet; the tables below are the single place it will plug in.
//! Snapshot codes (-20..-27) name server-side scene slots and have no
//! device-level executor; they are logged and skipped here.

use crate::channel::ChannelId;
use crate::device::RmeDevice;

/// Key mode: flip the value on the rising edge.
pub const MODE_TOGGLE: u8 = 0;
/// Key mode (class 3): select the encoder target while pressed.
pub const MODE_PUSH_ENC: u8 = 1;
/// Key mode: force on on the rising edge.
pub const MODE_ENABLE: u8 = 1;
/// Key mode: force off on the rising edge.
pub const MODE_DISABLE: u8 = 2;
/// Key mode: momentary — on while pressed, off on release.
pub const MODE_PUSH: u8 = 3;

/// One key assignment: an action code and a mode byte, as the
/// descriptor vocabulary numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyAssignment {
    pub code: i16,
    pub mode: u8,
}

const fn key(code: i16, mode: u8) -> KeyAssignment {
    KeyAssignment { code, mode }
}

/// Encoder bank functions (class-3 codes).
const ENC_VOLUME_MAIN: i16 = -89;
const ENC_VOLUME_PHONES_1: i16 = -80;

/// Device-bank defaults, indices 0..6 (Prog, A..F on the original ARC):
/// Speaker B, Talkback (Push), Mono, Mute Main, Cue Phones 1,
/// Cue Phones 2, External Input.
pub const DEVICE_DEFAULTS: [KeyAssignment; 7] = [
    key(23, MODE_TOGGLE),
    key(39, MODE_PUSH),
    key(34, MODE_TOGGLE),
    key(-30, MODE_TOGGLE),
    key(-10, MODE_TOGGLE),
    key(-11, MODE_TOGGLE),
    key(36, MODE_TOGGLE),
];

/// PC-bank defaults, indices 12..27 (ARC USB keys 1..15 + footswitch)
/// as a 16-entry table: Snapshots 1-8, Mono, Volume Phones 1,
/// Volume Phones 2, External Input, Talkback (Push), Speaker B, DIM,
/// no function (footswitch).
pub const PC_DEFAULTS: [KeyAssignment; 16] = [
    key(-20, MODE_TOGGLE),
    key(-21, MODE_TOGGLE),
    key(-22, MODE_TOGGLE),
    key(-23, MODE_TOGGLE),
    key(-24, MODE_TOGGLE),
    key(-25, MODE_TOGGLE),
    key(-26, MODE_TOGGLE),
    key(-27, MODE_TOGGLE),
    key(34, MODE_TOGGLE),
    key(-80, MODE_TOGGLE),
    key(-81, MODE_TOGGLE),
    key(36, MODE_TOGGLE),
    key(39, MODE_PUSH),
    key(23, MODE_TOGGLE),
    key(26, MODE_TOGGLE),
    key(-1, MODE_TOGGLE),
];

/// Encoder step for volume targets, in dB per detent (the TotalMix FX
/// default step).
const ENCODER_STEP_DB: f32 = 0.5;

/// Volume Main at 0.1 dB per detent (class-3 code).
const ENC_VOLUME_MAIN_FINE: i16 = -85;
/// Volume Main at 0.5 dB per detent (class-3 code).
const ENC_VOLUME_MAIN_HALF: i16 = -86;
/// No encoder function (encoder-default short-table code).
const ENC_NONE: i16 = -84;

/// Stored assignment configuration for both banks, as the ARC
/// settings page persists it. The device bank carries twelve rows
/// (Prog, A..F, F4..F8); the executor consumes the first seven,
/// which is what the device-bank wire word can deliver.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramKeysConfig {
    pub device: Vec<KeyAssignment>,
    pub pc: Vec<KeyAssignment>,
    /// Encoder function slot id (`main_default`, `phones1`..,
    /// `none`, `main_0_1`, `main_0_5`, `main_totalcontrol`).
    pub encoder_function: String,
    /// PC-bank usage slot id (`shared`, `ignore`, `offline`).
    pub usage: String,
}

impl Default for ProgramKeysConfig {
    fn default() -> Self {
        Self {
            device: DEVICE_DEFAULTS
                .iter()
                .copied()
                .chain(DEVICE_EXTRA_DEFAULTS)
                .collect(),
            pc: PC_DEFAULTS.to_vec(),
            encoder_function: "main_default".to_string(),
            usage: "shared".to_string(),
        }
    }
}

/// Device-bank defaults beyond the wire-delivered seven keys:
/// F4..F8 load Snapshots 1..5.
pub const DEVICE_EXTRA_DEFAULTS: [KeyAssignment; 5] = [
    key(-20, MODE_TOGGLE),
    key(-21, MODE_TOGGLE),
    key(-22, MODE_TOGGLE),
    key(-23, MODE_TOGGLE),
    key(-24, MODE_TOGGLE),
];

/// Map an encoder-function slot id to its executor code.
/// `main_default` and `main_totalcontrol` both execute as Volume
/// Main on the host; they differ in who executes on the device
/// bank, which [`ProgramKeys::apply_config`] records separately.
pub fn encoder_code_for_slot(slot: &str) -> Option<i16> {
    Some(match slot {
        "main_default" | "main_totalcontrol" => ENC_VOLUME_MAIN,
        "phones1" => -80,
        "phones2" => -81,
        "phones3" => -82,
        "phones4" => -83,
        "none" => ENC_NONE,
        "main_0_1" => ENC_VOLUME_MAIN_FINE,
        "main_0_5" => ENC_VOLUME_MAIN_HALF,
        _ => return None,
    })
}

/// Which assignment bank an edge belongs to; also selects the bank's
/// current encoder function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bank {
    Device,
    Pc,
}

/// ProgramKeys state and execution.  One instance per device session;
/// a backend owns it and feeds it decoded edges.
#[derive(Debug, Clone)]
pub struct ProgramKeys {
    pub device_assignments: [KeyAssignment; 7],
    pub pc_assignments: [KeyAssignment; 16],
    /// Previous device-bank key mask (bits 0..6 = Prog/A..F).
    device_mask: u8,
    /// Previous PC-bank key mask (bits 0..15 = keys 1..15 + footswitch).
    pc_mask: u16,
    /// Current device-bank encoder function code; 0 = bank default.
    device_encoder_fn: i16,
    /// Current PC-bank encoder function code; 0 = bank default.
    pc_encoder_fn: i16,
    /// Device-bank encoder default (0 = Volume Main).
    pub device_encoder_default: i16,
    /// PC-bank encoder default (0 = Volume Main).
    pub pc_encoder_default: i16,
    /// True when the device-bank default is the `main_default` slot:
    /// the unit firmware executes the encoder on that path, so the
    /// host must not write volume for it.
    pub device_encoder_firmware_default: bool,
}

impl Default for ProgramKeys {
    fn default() -> Self {
        Self {
            device_assignments: DEVICE_DEFAULTS,
            pc_assignments: PC_DEFAULTS,
            device_mask: 0,
            pc_mask: 0,
            device_encoder_fn: 0,
            pc_encoder_fn: 0,
            device_encoder_default: 0,
            pc_encoder_default: 0,
            device_encoder_firmware_default: false,
        }
    }
}

impl ProgramKeys {
    /// Install a stored assignment configuration. Rows beyond the
    /// wire-delivered lengths are kept by the caller, not here.
    pub fn apply_config(&mut self, config: &ProgramKeysConfig) {
        for (slot, assignment) in self.device_assignments.iter_mut().zip(&config.device) {
            *slot = *assignment;
        }
        for (slot, assignment) in self.pc_assignments.iter_mut().zip(&config.pc) {
            *slot = *assignment;
        }
        if let Some(code) = encoder_code_for_slot(&config.encoder_function) {
            self.device_encoder_default = code;
            self.pc_encoder_default = code;
        }
        self.device_encoder_firmware_default =
            config.encoder_function == "main_default";
    }

    /// Apply one original-ARC word (`0x3f03`, UCX law).
    ///
    /// Bits 8..15: signed encoder delta, host applies `-byte`.  Bits
    /// 1..7: key mask, Prog/A..F.  Bit 0 = 0 clears the device-bank
    /// encoder function.  Key edges are diffed against the previous
    /// mask, then the encoder delta is applied.
    pub fn apply_device_word(&mut self, device: &mut dyn RmeDevice, value: u16) {
        if value & 1 == 0 {
            self.device_encoder_fn = 0;
        }
        let mask = ((value >> 1) & 0x7f) as u8;
        let changed = mask ^ self.device_mask;
        self.device_mask = mask;
        for index in 0..7u8 {
            let bit = 1u8 << index;
            if changed & bit != 0 {
                let assignment = self.device_assignments[index as usize];
                self.execute_key(device, Bank::Device, assignment, mask & bit != 0);
            }
        }
        let delta = -((value >> 8) as u8 as i8 as i32);
        if delta != 0 {
            self.execute_encoder(device, Bank::Device, delta);
        }
    }

    /// Apply a forwarded encoder-only word (`0x3f03` on the 802
    /// generation >= 0x14 variant): the byte is the delta as-is (not
    /// negated) and keys arrive separately in `0x3f06`.  The encoder
    /// belongs to the PC bank.
    pub fn apply_forwarded_encoder(&mut self, device: &mut dyn RmeDevice, byte: i8) {
        let delta = i32::from(byte);
        if delta != 0 {
            self.execute_encoder(device, Bank::Pc, delta);
        }
    }

    /// Apply one forwarded PC-bank key mask (`0x3f06`, 802 generation
    /// >= 0x14): bit n diffs into PC-bank index 12+n.
    pub fn apply_pc_mask(&mut self, device: &mut dyn RmeDevice, mask: u16) {
        let changed = mask ^ self.pc_mask;
        self.pc_mask = mask;
        for index in 0..16u8 {
            let bit = 1u16 << index;
            if changed & bit != 0 {
                let assignment = self.pc_assignments[index as usize];
                self.execute_key(device, Bank::Pc, assignment, mask & bit != 0);
            }
        }
    }

    /// Execute one key edge under one assignment.
    fn execute_key(
        &mut self,
        device: &mut dyn RmeDevice,
        bank: Bank,
        assignment: KeyAssignment,
        rising: bool,
    ) {
        let code = assignment.code;
        let mode = assignment.mode;
        match code {
            -1 => {}
            23 => {
                let current = device.settings().speaker_b;
                if let Some(on) = resolve_bool(mode, rising, current) {
                    log_result(device.set_speaker_b(on), "Speaker B");
                }
            }
            26 => {
                let current = device.settings().dim;
                if let Some(on) = resolve_bool(mode, rising, current) {
                    log_result(device.set_dim(on), "DIM");
                }
            }
            34 => {
                let current = device.settings().mono;
                if let Some(on) = resolve_bool(mode, rising, current) {
                    log_result(device.set_mono(on), "Mono");
                }
            }
            36 => {
                let settings = device.settings();
                let on = !settings.external_input;
                if rising {
                    log_result(
                        device.set_external_input(
                            on,
                            settings.external_input_channel,
                            settings.external_input_gain_db,
                        ),
                        "External Input",
                    );
                }
            }
            39 => {
                let current = device.settings().talkback_active;
                let on = resolve_bool(mode, rising, current).unwrap_or(rising);
                log_result(device.set_talkback(on), "Talkback");
            }
            -30 => {
                if rising {
                    self.toggle_main_mute(device);
                }
            }
            -13..=-10 => {
                if rising {
                    self.toggle_cue_phones(device, (-code - 10) as usize + 1);
                }
            }
            -27..=-20 => {
                log::debug!(
                    "ProgramKeys snapshot {} has no device-level executor",
                    -code - 19
                );
            }
            -83..=-80 => {
                self.select_encoder_target(bank, code, mode, rising);
            }
            _ => {
                log::debug!("ProgramKeys code {code} not executed by the shared executor");
            }
        }
    }

    /// Class-3 encoder-target selection.  Mode Push Enc: press sets,
    /// release clears.  Any other mode: press sets, or clears if
    /// already selected.
    fn select_encoder_target(&mut self, bank: Bank, code: i16, mode: u8, rising: bool) {
        let slot = match bank {
            Bank::Device => &mut self.device_encoder_fn,
            Bank::Pc => &mut self.pc_encoder_fn,
        };
        if mode == MODE_PUSH_ENC {
            *slot = if rising { code } else { 0 };
        } else if rising {
            *slot = if *slot == code { 0 } else { code };
        }
    }

    /// Mute Main Out: flip the mute of both channels of the Main pair.
    fn toggle_main_mute(&self, device: &mut dyn RmeDevice) {
        let Some(pair) = device.settings().main_out else {
            return;
        };
        let left = pair * 2;
        let outputs = device.outputs();
        if left + 1 >= outputs.len() {
            return;
        }
        let muted = !outputs[left].mute;
        for idx in [left, left + 1] {
            log_result(
                device.set_mute(ChannelId::Output(idx), muted),
                "Mute Main",
            );
        }
    }

    /// Cue Phones slot (1..4): select its pair as the cue target, or
    /// return to the Main pair when already selected.
    fn toggle_cue_phones(&self, device: &mut dyn RmeDevice, slot: usize) {
        let Some(pair) = phones_pair(device, slot) else {
            return;
        };
        let target = if device.settings().cue_target_pair == Some(pair) {
            device.settings().main_out
        } else {
            Some(pair)
        };
        log_result(device.set_cue_target(target), "Cue Phones");
    }

    /// Apply signed encoder steps to the bank's current target (the
    /// bank default when no function is selected).
    fn execute_encoder(&mut self, device: &mut dyn RmeDevice, bank: Bank, steps: i32) {
        let (current, default) = match bank {
            Bank::Device => (self.device_encoder_fn, self.device_encoder_default),
            Bank::Pc => (self.pc_encoder_fn, self.pc_encoder_default),
        };
        let target = if current == 0 {
            if default == 0 {
                ENC_VOLUME_MAIN
            } else {
                default
            }
        } else {
            current
        };
        // Device bank, `main_default` slot: the unit firmware already
        // executed this detent. Writing again would double-step.
        if bank == Bank::Device
            && current == 0
            && self.device_encoder_firmware_default
            && target == ENC_VOLUME_MAIN
        {
            log::debug!("ProgramKeys device-bank default encoder run by firmware");
            return;
        }
        let Some(pair) = encoder_pair(device, target) else {
            log::debug!("ProgramKeys encoder target {target} not executed");
            return;
        };
        let left = pair * 2;
        let outputs = device.outputs();
        if left >= outputs.len() {
            return;
        }
        let volume = outputs[left].volume;
        let db_now = if volume <= 0.0 {
            -65.0
        } else {
            20.0 * volume.log10()
        };
        let step_db = if target == ENC_VOLUME_MAIN_FINE {
            0.1
        } else {
            ENCODER_STEP_DB
        };
        let next_db = (db_now + steps as f32 * step_db).clamp(-65.0, 6.0);
        let next = if next_db <= -65.0 {
            0.0
        } else {
            10f32.powf(next_db / 20.0)
        };
        log_result(device.set_output_volume(pair, 0, next), "encoder volume");
    }
}

/// Resolve a boolean command under its key mode.  Push-Or /
/// Push-Off-Or overlap counting across keys is not tracked; those
/// modes behave as Push here (no shipped default uses them).
fn resolve_bool(mode: u8, rising: bool, current: bool) -> Option<bool> {
    match mode {
        MODE_TOGGLE => rising.then_some(!current),
        MODE_ENABLE => rising.then_some(true),
        MODE_DISABLE => rising.then_some(false),
        _ => Some(rising),
    }
}

/// Internal pair of one Phones assignment slot (1..4).  Stored
/// assignments are Remote channel values; the device display order
/// maps them to internal pairs.
fn phones_pair(device: &dyn RmeDevice, slot: usize) -> Option<usize> {
    let settings = device.settings();
    let channel = match slot {
        1 => settings.phones_out,
        2 => settings.phones_2_out,
        3 => settings.phones_3_out,
        4 => settings.phones_4_out,
        _ => None,
    }?;
    let order = device.output_display_order();
    Some(order.get(channel / 2).copied().unwrap_or(channel / 2))
}

/// Output pair an encoder-target code moves.
fn encoder_pair(device: &dyn RmeDevice, target: i16) -> Option<usize> {
    match target {
        ENC_VOLUME_MAIN | ENC_VOLUME_MAIN_FINE | ENC_VOLUME_MAIN_HALF => {
            let settings = device.settings();
            if settings.speaker_b {
                settings.main_b_out.or(settings.main_out)
            } else {
                settings.main_out
            }
        }
        ENC_VOLUME_PHONES_1..=-80 => phones_pair(device, 1),
        -81 => phones_pair(device, 2),
        -82 => phones_pair(device, 3),
        -83 => phones_pair(device, 4),
        _ => None,
    }
}

fn log_result(result: Result<(), crate::Error>, what: &str) {
    if let Err(e) = result {
        log::warn!("ProgramKeys {what} failed: {e}");
    }
}
