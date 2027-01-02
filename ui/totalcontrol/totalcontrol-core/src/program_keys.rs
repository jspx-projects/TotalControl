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

use std::collections::HashMap;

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
/// Key mode: momentary on while any key carrying this code is held.
pub const MODE_PUSH_OR: u8 = 4;
/// Key mode: momentary inverted — off while pressed, on on release.
pub const MODE_PUSH_OFF: u8 = 5;
/// Key mode: inverted momentary on while any key carrying this code is released.
pub const MODE_PUSH_OFF_OR: u8 = 6;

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
/// (Prog, A..F, F4..F8). The device-bank wire word delivers the
/// first seven (Prog, A..F); F4..F8 name host keyboard function
/// keys and arrive through no wire word.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramKeysConfig {
    pub device: Vec<KeyAssignment>,
    pub pc: Vec<KeyAssignment>,
    /// Encoder function slot id (`main_default`, `phones1`..,
    /// `none`, `main_0_1`, `main_0_5`, `main_totalcontrol`).
    pub encoder_function: String,
    /// PC-bank usage slot id (`shared`, `ignore`, `offline`).
    pub usage: String,
    /// SysEx-only host option: the session always opens packed
    /// (selector `0x13`) and never falls back to note mode.
    pub sys_ex_only: bool,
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
            sys_ex_only: false,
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
    /// All twelve device-bank rows: the seven wire-delivered
    /// rows plus F4..F8, which arrive as host keyboard edges
    /// through [`ProgramKeys::apply_host_key`].
    pub device_assignments: [KeyAssignment; 12],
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
    /// Push-Or hold counts per command code. Session state only;
    /// several keys carrying one code share one count.
    hold_counts: HashMap<i16, u16>,
}

impl Default for ProgramKeys {
    fn default() -> Self {
        let mut device_assignments = [DEVICE_DEFAULTS[0]; 12];
        device_assignments[..7].copy_from_slice(&DEVICE_DEFAULTS);
        device_assignments[7..].copy_from_slice(&DEVICE_EXTRA_DEFAULTS);
        Self {
            device_assignments,
            pc_assignments: PC_DEFAULTS,
            device_mask: 0,
            pc_mask: 0,
            device_encoder_fn: 0,
            pc_encoder_fn: 0,
            device_encoder_default: 0,
            pc_encoder_default: 0,
            device_encoder_firmware_default: false,
            hold_counts: HashMap::new(),
        }
    }
}

impl ProgramKeys {
    /// Install a stored assignment configuration. Rows beyond
    /// either bank's length are kept by the caller, not here.
    pub fn apply_config(&mut self, config: &ProgramKeysConfig) {
        // A row whose old code was an encoder function carries the
        // bank's current encoder function: when the row changes, the
        // current function follows it (the new code when it is also
        // an encoder function, else the bank default 0). Rows whose
        // old code was not an encoder function never move it.
        for (index, assignment) in config.device.iter().enumerate() {
            if let Some(slot) = self.device_assignments.get_mut(index) {
                if slot.code != assignment.code && slot.code <= -80 {
                    self.device_encoder_fn = if assignment.code <= -80 {
                        assignment.code
                    } else {
                        0
                    };
                }
                *slot = *assignment;
            }
        }
        for (index, assignment) in config.pc.iter().enumerate() {
            if let Some(slot) = self.pc_assignments.get_mut(index) {
                if slot.code != assignment.code && slot.code <= -80 {
                    self.pc_encoder_fn = if assignment.code <= -80 {
                        assignment.code
                    } else {
                        0
                    };
                }
                *slot = *assignment;
            }
        }
        if let Some(code) = encoder_code_for_slot(&config.encoder_function) {
            self.device_encoder_default = code;
            self.pc_encoder_default = code;
        }
        self.device_encoder_firmware_default =
            config.encoder_function == "main_default";
        self.hold_counts.clear();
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

    /// Apply one host keyboard F4..F8 press: device-bank rows
    /// 7..=11, press only. No wire word delivers these rows;
    /// the GUI focused-window keyboard path is the edge
    /// source, and snapshot codes on these rows execute
    /// through the GUI/server snapshot plumbing rather than
    /// this executor (their codes log-and-skip here, as PC-bank
    /// snapshot codes do).
    pub fn apply_host_key(&mut self, device: &mut dyn RmeDevice, row: usize) {
        if (7..=11).contains(&row) {
            let assignment = self.device_assignments[row];
            self.execute_key(device, Bank::Device, assignment, true);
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
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_speaker_b(on), "Speaker B");
                }
            }
            26 => {
                let current = device.settings().dim;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_dim(on), "DIM");
                }
            }
            34 => {
                let current = device.settings().mono;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_mono(on), "Mono");
                }
            }
            1 => {
                let current = device.settings().output_mute_enable;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_output_mute_enable(on), "Global Mute Enable");
                }
            }
            16 => {
                let current = device.settings().speaker_b_linked;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_speaker_b_linked(on), "Link Main AB");
                }
            }
            32 => {
                let current = device.settings().mute_fx;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_mute_fx(on), "Mute FX");
                }
            }
            44 => {
                let settings = device.settings();
                if let Some(mut reverb) = settings.reverb {
                    let current = reverb.on;
                    if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                        reverb.on = on;
                        log_result(device.set_reverb(&reverb), "Reverb Enable");
                    }
                }
            }
            58 => {
                let settings = device.settings();
                if let Some(mut echo) = settings.echo {
                    let current = echo.on;
                    if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                        echo.on = on;
                        log_result(device.set_echo(&echo), "Echo Enable");
                    }
                }
            }
            36 => {
                let settings = device.settings();
                let current = settings.external_input;
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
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
                if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                    log_result(device.set_talkback(on), "Talkback");
                }
            }
            -30 => {
                let current = device
                    .settings()
                    .main_out
                    .and_then(|pair| device.outputs().get(pair * 2))
                    .map(|output| output.mute);
                if let Some(current) = current {
                    if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                        if let Some(pair) = device.settings().main_out {
                            self.set_pair_mute(device, pair, on);
                        }
                    }
                }
            }
            -14 => {
                // Cue Main Out: the resolved on state selects the
                // Main pair as the cue target. The resolved off
                // state names no other pair, so it writes nothing.
                let settings = device.settings();
                let current = settings.cue_target_pair.is_none()
                    || settings.cue_target_pair == settings.main_out;
                if let Some(true) = self.resolve_bool(code, mode, rising, current) {
                    let main = device.settings().main_out;
                    log_result(device.set_cue_target(main), "Cue Main Out");
                }
            }
            -18..=-15 => {
                let slot = (-code - 14) as usize;
                if let Some(pair) = phones_pair(device, slot) {
                    let current = device.outputs().get(pair * 2).map(|output| output.mute);
                    if let Some(current) = current {
                        if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                            self.set_pair_mute(device, pair, on);
                        }
                    }
                }
            }
            -13..=-10 => {
                let slot = (-code - 10) as usize + 1;
                if let Some(pair) = phones_pair(device, slot) {
                    let current = device.settings().cue_target_pair == Some(pair);
                    if let Some(on) = self.resolve_bool(code, mode, rising, current) {
                        let target = if on {
                            Some(pair)
                        } else {
                            device.settings().main_out
                        };
                        log_result(device.set_cue_target(target), "Cue Phones");
                    }
                }
            }
            -79..=-70 | -44..=-40 => {
                self.execute_bottom_switch(device, code, mode, rising);
            }
            -45 => {
                // Room EQ on the main output: resolve the mode
                // against the main pair's Room EQ enable and write
                // the resolved state back through the device setter,
                // like every sibling arm. Outputs without a Room EQ
                // block carry no such state and stay untouched.
                let left = main_pair(device).map(|pair| pair * 2);
                let room = left.and_then(|left| {
                    device
                        .outputs()
                        .get(left)
                        .and_then(|output| output.roomeq.map(|room| (left, room)))
                });
                if let Some((left, mut room)) = room {
                    if let Some(on) = self.resolve_bool(code, mode, rising, room.enabled) {
                        room.enabled = on;
                        log_result(device.set_room_eq(left, &room), "Room EQ");
                    }
                }
            }
            2..=14 => {
                log::debug!(
                    "ProgramKeys group code {code} has no device-level executor; group enables are server-owned state"
                );
            }
            -27..=-20 => {
                log::debug!(
                    "ProgramKeys snapshot {} has no device-level executor",
                    -code - 19
                );
            }
            -99..=-80 => {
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

    /// Set the mute of both channels of one output pair.
    fn set_pair_mute(&self, device: &mut dyn RmeDevice, pair: usize, muted: bool) {
        let left = pair * 2;
        if left + 1 >= device.outputs().len() {
            return;
        }
        for idx in [left, left + 1] {
            log_result(
                device.set_mute(ChannelId::Output(idx), muted),
                "Mute pair",
            );
        }
    }

    /// Bottom-switch assignment: a phantom or instrument switch on
    /// one input, resolved under the key mode against its current
    /// switch state. An input index the device does not carry, or a
    /// channel without the switch, keeps the logged no-op path.
    fn execute_bottom_switch(
        &mut self,
        device: &mut dyn RmeDevice,
        code: i16,
        mode: u8,
        rising: bool,
    ) {
        let Some((phantom, idx)) = bottom_switch(code) else {
            return;
        };
        let Some(input) = device.inputs().get(idx) else {
            log::debug!("ProgramKeys bottom-switch input {idx} not present");
            return;
        };
        let current = if phantom {
            input.phantom
        } else {
            input.instrument
        };
        if let Some(on) = self.resolve_bool(code, mode, rising, current) {
            if phantom {
                log_result(device.set_input_phantom(idx, on), "Phantom");
            } else {
                log_result(device.set_input_instrument(idx, on), "Instrument");
            }
        }
    }

    /// The packed ProgramKeys word of one bank walk, as the packed
    /// flush sends it in word `0x3e020000 | packed`. `bank_mode`
    /// below 2 walks the device bank (`count` rows), otherwise the
    /// PC bank. Rows walk descending from the last row of the
    /// walk to the first: bit `2*pos` is set for every walked row,
    /// bit `2*pos+1` when the row's assigned state reads on, and
    /// bit `0x10000` when the last walked row carries an assigned
    /// code. The tail select ORs `0x80` on the device bank while
    /// no encoder function is selected, and `0x80008000` on the PC
    /// bank while a negative encoder function is selected. Laws:
    /// FIREFFACE-UCX-II-PROTOCOL-SPEC section 9.
    pub fn packed_word(&self, device: &dyn RmeDevice, bank_mode: u8, count: u8) -> u32 {
        let pc = bank_mode >= 2;
        let encoder_fn = if pc {
            self.pc_encoder_fn
        } else {
            self.device_encoder_fn
        };
        let assignments: &[KeyAssignment] = if pc {
            &self.pc_assignments
        } else {
            &self.device_assignments
        };
        let count = (count as usize).min(assignments.len());
        let walked = &assignments[..count];
        let mut packed: u32 = 0;
        for (pos, assignment) in walked.iter().rev().enumerate() {
            packed |= 1 << (2 * pos);
            if key_state_value(device, assignment.code, encoder_fn) {
                packed |= 1 << (2 * pos + 1);
            }
        }
        if walked.first().is_some_and(|assignment| assignment.code != -1) {
            packed |= 0x1_0000;
        }
        if pc {
            if encoder_fn < 0 {
                packed |= 0x8000_8000;
            }
        } else if encoder_fn == 0 {
            packed |= 0x80;
        }
        packed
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
        // Dynamics-gain targets (-96..-99): each detent steps the
        // named input's Dynamics gain by 0.5 dB, clamped to
        // -30..=+30 dB. The input index is the code offset;
        // profiles whose capability mask carries bit 26 or bit 18
        // (the UFX generation) address inputs 9..12 instead of
        // inputs 1..4, exactly as the reference host selects.
        if (-99..=-96).contains(&target) {
            let high = device.profile_id().is_some_and(|profile| {
                crate::menu::arc_command_mask(profile, device.arc_generation()) & 0x0404_0000 != 0
            });
            let index = (-target - 96) as usize + if high { 8 } else { 0 };
            let Some(input) = device.inputs().get(index) else {
                log::debug!("ProgramKeys encoder target {target} not executed");
                return;
            };
            let Some(dynamics) = input.dynamics else {
                log::debug!("ProgramKeys encoder target {target} not executed");
                return;
            };
            let mut next = dynamics;
            next.gain_db += steps as f32 * 0.5;
            let next = next.clamped();
            log_result(
                device.set_dynamics(ChannelId::Input(index), &next),
                "encoder dynamics gain",
            );
            return;
        }
        // Mic/Inst gain targets (-90..-93): each detent steps the
        // named input's preamp gain by one raw step (1 dB on
        // inputs 1/2, 0.5 dB on inputs 3/4), clamped to the
        // input's reported gain maximum. Code offsets name
        // inputs 1..4; the high arm (capability bit 18 or 26)
        // names inputs 9..12, as for Dynamics Gain.
        if (-93..=-90).contains(&target) {
            let high = encoder_high_arm(device);
            let index = (-target - 90) as usize + if high { 8 } else { 0 };
            step_input_gain(device, index, steps, target);
            return;
        }
        // Paired targets (-94 Mic Gain 1+2, -95 Inst. Gain 3+4):
        // each detent steps both inputs of the pair.
        if target == -94 || target == -95 {
            let high = encoder_high_arm(device);
            let base = if target == -94 { 0 } else { 2 } + if high { 8 } else { 0 };
            step_input_gain(device, base, steps, target);
            step_input_gain(device, base + 1, steps, target);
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

/// Resolve a boolean command under its key mode.
///
/// The hold modes count overlapping presses per command code: an
/// increment edge raises the count and writes on, a decrement edge
/// lowers the count and writes off only when the count reaches
/// zero. An increment edge raises the count when the value reads
/// on and resets it to one when the value reads off. Mode values
/// above 6 resolve as Toggle.
fn resolve_bool(
    &mut self,
    code: i16,
    mode: u8,
    rising: bool,
    current: bool,
) -> Option<bool> {
    match mode {
        MODE_PUSH_OR if rising => {
            let count = self.hold_counts.entry(code).or_insert(0);
            if current {
                *count = count.saturating_add(1);
            } else {
                *count = 1;
            }
            Some(true)
        }
        MODE_PUSH_OR => self.hold_release(code),
        MODE_PUSH_OFF_OR if !rising => {
            let count = self.hold_counts.entry(code).or_insert(0);
            if current {
                *count = count.saturating_add(1);
            } else {
                *count = 1;
            }
            Some(true)
        }
        MODE_PUSH_OFF_OR => self.hold_release(code),
        MODE_PUSH_OFF => Some(!rising),
        MODE_TOGGLE => rising.then_some(!current),
        MODE_ENABLE => rising.then_some(true),
        MODE_DISABLE => rising.then_some(false),
        MODE_PUSH => Some(rising),
        _ => rising.then_some(!current),
    }
}

/// Decrement-edge resolution of a hold mode: write off when the
/// count reaches zero, write nothing while a hold remains.
fn hold_release(&mut self, code: i16) -> Option<bool> {
        let count = self.hold_counts.entry(code).or_insert(0);
        if *count > 0 {
            *count -= 1;
        }
        (*count == 0).then_some(false)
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

/// Whether encoder targets name the high input arm (inputs
/// 9..12): the profile capability mask carries bit 18 or bit 26.
fn encoder_high_arm(device: &dyn RmeDevice) -> bool {
    device.profile_id().is_some_and(|profile| {
        crate::menu::arc_command_mask(profile, device.arc_generation()) & 0x0404_0000 != 0
    })
}

/// Step one input's preamp gain by `steps` raw units, clamped to
/// zero through the input's reported gain maximum. A channel
/// without a gain control keeps the logged no-op path.
fn step_input_gain(device: &mut dyn RmeDevice, index: usize, steps: i32, target: i16) {
    let Some(input) = device.inputs().get(index) else {
        log::debug!("ProgramKeys encoder target {target} not executed");
        return;
    };
    let Some(gain) = input.gain else {
        log::debug!("ProgramKeys encoder target {target} not executed");
        return;
    };
    let max = input.gain_max.unwrap_or(u32::MAX);
    let next = (gain as i64 + steps as i64).clamp(0, max as i64) as u32;
    log_result(device.set_input_gain(index, next), "encoder mic gain");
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

/// The input index and switch kind a bottom-switch code drives:
/// `(phantom, input index)`. Display numbers carry the input
/// index plus one (Phantom 1 is input 0, Instrument 2 is input
/// 1); Phantom L/R are inputs 16/17.
fn bottom_switch(code: i16) -> Option<(bool, usize)> {
    Some(match code {
        -70 => (true, 0),
        -71 => (true, 1),
        -75..=-72 => (true, (-code - 64) as usize),
        -43 => (true, 16),
        -44 => (true, 17),
        -40 => (false, 1),
        -41 => (false, 2),
        -42 => (false, 3),
        -79..=-76 => (false, (-code - 68) as usize),
        _ => return None,
    })
}

/// Whether the state an assignment code names currently reads on.
/// Codes with no device-side state read off.
fn key_state_value(device: &dyn RmeDevice, code: i16, encoder_fn: i16) -> bool {
    let settings = device.settings();
    match code {
        1 => settings.output_mute_enable,
        16 => settings.speaker_b_linked,
        23 => settings.speaker_b,
        26 => settings.dim,
        32 => settings.mute_fx,
        34 => settings.mono,
        36 => settings.external_input,
        39 => settings.talkback_active,
        44 => settings.reverb.is_some_and(|reverb| reverb.on),
        58 => settings.echo.is_some_and(|echo| echo.on),
        -30 => main_left(device).is_some_and(|left| {
            device.outputs().get(left).is_some_and(|output| output.mute)
        }),
        -45 => main_pair(device).is_some_and(|pair| {
            device
                .outputs()
                .get(pair * 2)
                .and_then(|output| output.roomeq.as_ref())
                .is_some_and(|room| room.enabled)
        }),
        -14 => {
            settings.cue_target_pair.is_none()
                || settings.cue_target_pair == settings.main_out
        }
        -18..=-15 => {
            let slot = (-code - 14) as usize;
            phones_pair(device, slot).is_some_and(|pair| {
                device
                    .outputs()
                    .get(pair * 2)
                    .is_some_and(|output| output.mute)
            })
        }
        -13..=-10 => {
            let slot = (-code - 10) as usize;
            phones_pair(device, slot).is_some_and(|pair| {
                settings.cue_target_pair == Some(pair)
            })
        }
        -99..=-80 => encoder_fn == code,
        _ => match bottom_switch(code) {
            Some((true, idx)) => device
                .inputs()
                .get(idx)
                .is_some_and(|input| input.phantom),
            Some((false, idx)) => device
                .inputs()
                .get(idx)
                .is_some_and(|input| input.instrument),
            None => false,
        },
    }
}

/// Left output index of the Main pair.
fn main_left(device: &dyn RmeDevice) -> Option<usize> {
    device.settings().main_out.map(|pair| pair * 2)
}

/// The active main output pair: the Speaker B pair while Speaker B
/// is on (falling back to Main Out), otherwise Main Out.
fn main_pair(device: &dyn RmeDevice) -> Option<usize> {
    let settings = device.settings();
    if settings.speaker_b {
        settings.main_b_out.or(settings.main_out)
    } else {
        settings.main_out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockDevice;
    use crate::profile::ProfileId;

    fn ucx2() -> MockDevice {
        MockDevice::open_for_profile(ProfileId::UcxIi).unwrap()
    }

    #[test]
    fn push_off_and_hold_modes_resolve_per_code() {
        let mut keys = ProgramKeys::default();
        // Push-Off: pressed writes off, released writes on.
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OFF, true, true),
            Some(false)
        );
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OFF, false, false),
            Some(true)
        );
        // Push-Or: a second key with the same code holds the value
        // on through the first key's release.
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OR, true, false),
            Some(true)
        );
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OR, true, true),
            Some(true)
        );
        assert_eq!(keys.resolve_bool(23, MODE_PUSH_OR, false, true), None);
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OR, false, true),
            Some(false)
        );
        // Push-Off-Or: the release edge increments.
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OFF_OR, false, false),
            Some(true)
        );
        assert_eq!(
            keys.resolve_bool(23, MODE_PUSH_OFF_OR, true, true),
            Some(false)
        );
        // A mode above 6 resolves as Toggle.
        assert_eq!(keys.resolve_bool(23, 7, true, false), Some(true));
        assert_eq!(keys.resolve_bool(23, 7, false, false), None);
    }

    #[test]
    fn global_mute_enable_toggles_on_rising_edges() {
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(1, MODE_TOGGLE);
        let mut device = ucx2();
        let on = device.settings().output_mute_enable;
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(device.settings().output_mute_enable, !on);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert_eq!(device.settings().output_mute_enable, !on);
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(device.settings().output_mute_enable, on);
    }

    #[test]
    fn external_input_resolves_under_its_key_mode() {
        // Push mode: press writes on, release writes off. The
        // rising-only toggle this replaced ignored the mode.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(36, MODE_PUSH);
        let mut device = ucx2();
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(device.settings().external_input);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert!(!device.settings().external_input);
        // Toggle mode still flips on the rising edge only.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(36, MODE_TOGGLE);
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(device.settings().external_input);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert!(device.settings().external_input);
    }

    #[test]
    fn mute_main_resolves_under_its_key_mode() {
        // Push mode mutes while pressed and unmutes on release;
        // the rising-edge toggle this replaced ignored the mode.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-30, MODE_PUSH);
        let mut device = ucx2();
        device.set_main_out(Some(0)).unwrap();
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(device.outputs()[0].mute);
        assert!(device.outputs()[1].mute);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert!(!device.outputs()[0].mute);
        assert!(!device.outputs()[1].mute);
    }

    #[test]
    fn mute_phones_resolves_under_its_key_mode() {
        // Mute Phones 1 (code -15) in Push mode mutes the pair
        // while pressed and unmutes on release.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-15, MODE_PUSH);
        let mut device = ucx2();
        device.settings_mut().phones_out = Some(2);
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(device.outputs()[2].mute);
        assert!(device.outputs()[3].mute);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert!(!device.outputs()[2].mute);
        assert!(!device.outputs()[3].mute);
    }

    #[test]
    fn cue_phones_and_cue_main_resolve_under_their_key_modes() {
        // Cue Phones 1 (code -10) in Push mode cues its pair while
        // pressed and returns the cue to Main on release. Cue
        // Main Out (code -14) in Enable mode selects Main on the
        // rising edge.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-10, MODE_PUSH);
        let mut device = ucx2();
        device.set_main_out(Some(0)).unwrap();
        device.settings_mut().phones_out = Some(2);
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(device.settings().cue_target_pair, Some(1));
        keys.apply_pc_mask(&mut device, 0x0000);
        assert_eq!(device.settings().cue_target_pair, Some(0));

        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-14, MODE_ENABLE);
        device.set_cue_target(Some(1)).unwrap();
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(device.settings().cue_target_pair, Some(0));
    }

    #[test]
    fn mic_gain_detent_steps_the_named_input_by_one_raw_step() {
        // UCX II (product 0x25) takes the low arm: code -91 is
        // Mic Gain 2, input index 1. Two detents step the raw
        // gain by two, clamped at the reported maximum.
        let mut keys = ProgramKeys::default();
        keys.pc_encoder_fn = -91;
        let mut device = ucx2();
        device.inputs_mut()[1].gain = Some(10);
        device.inputs_mut()[1].gain_max = Some(65);
        keys.apply_forwarded_encoder(&mut device, 2);
        assert_eq!(device.inputs()[1].gain, Some(12));
        keys.apply_forwarded_encoder(&mut device, 100);
        assert_eq!(device.inputs()[1].gain, Some(65));
        keys.apply_forwarded_encoder(&mut device, -100);
        assert_eq!(device.inputs()[1].gain, Some(0));
    }

    #[test]
    fn mic_gain_pair_detent_steps_both_inputs() {
        // Code -94 is Mic Gain 1+2 on the low arm: one detent
        // steps inputs 0 and 1 together.
        let mut keys = ProgramKeys::default();
        keys.pc_encoder_fn = -94;
        let mut device = ucx2();
        device.inputs_mut()[0].gain = Some(10);
        device.inputs_mut()[0].gain_max = Some(65);
        device.inputs_mut()[1].gain = Some(20);
        device.inputs_mut()[1].gain_max = Some(65);
        keys.apply_forwarded_encoder(&mut device, 1);
        assert_eq!(device.inputs()[0].gain, Some(11));
        assert_eq!(device.inputs()[1].gain, Some(21));
    }

    #[test]
    fn room_eq_code_toggles_the_main_output_room_eq() {
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-45, MODE_TOGGLE);
        let mut device = ucx2();
        device.set_main_out(Some(0)).unwrap();
        let left = device.settings().main_out.unwrap() * 2;
        device.outputs_mut()[left].roomeq = Some(crate::channel::RoomEq::default());
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(device.outputs()[left].roomeq.unwrap().enabled);
        keys.apply_pc_mask(&mut device, 0x0000);
        assert!(device.outputs()[left].roomeq.unwrap().enabled);
        keys.apply_pc_mask(&mut device, 0x0001);
        assert!(!device.outputs()[left].roomeq.unwrap().enabled);
    }

    #[test]
    fn bottom_switch_phantom_toggles_the_named_input() {
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-70, MODE_TOGGLE);
        let mut device = ucx2();
        let before = device.inputs()[0].phantom;
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(device.inputs()[0].phantom, !before);
    }

    #[test]
    fn encoder_select_stores_volume_main_and_marks_the_packed_word() {
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-89, MODE_TOGGLE);
        let mut device = ucx2();
        keys.apply_pc_mask(&mut device, 0x0001);
        assert_eq!(keys.pc_encoder_fn, -89);
        // A negative PC-bank encoder selection sets the tail bits.
        let packed = keys.packed_word(&device, 2, 15);
        assert_eq!(packed & 0x8000_8000, 0x8000_8000);
    }

    #[test]
    fn config_change_moves_the_encoder_function_off_the_changed_row() {
        // The row that carried the selected encoder function gives
        // it up when its assignment changes: to the new code when
        // that is also an encoder function, else to the default.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-89, MODE_TOGGLE);
        keys.pc_encoder_fn = -89;
        let mut config = ProgramKeysConfig::default();
        config.pc[0] = key(1, MODE_TOGGLE);
        keys.apply_config(&config);
        assert_eq!(keys.pc_encoder_fn, 0);

        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(-89, MODE_TOGGLE);
        keys.pc_encoder_fn = -89;
        let mut config = ProgramKeysConfig::default();
        config.pc[0] = key(-97, MODE_TOGGLE);
        keys.apply_config(&config);
        assert_eq!(keys.pc_encoder_fn, -97);

        // A row whose old code was not an encoder function never
        // moves the current function, even when it gains one.
        let mut keys = ProgramKeys::default();
        keys.pc_assignments[0] = key(1, MODE_TOGGLE);
        let mut config = ProgramKeysConfig::default();
        config.pc[0] = key(-89, MODE_TOGGLE);
        keys.apply_config(&config);
        assert_eq!(keys.pc_encoder_fn, 0);
    }

    #[test]
    fn dynamics_gain_detent_steps_the_named_input_by_half_db() {
        // UCX II (product 0x25) takes the low arm: code -97 is
        // Dynamics Gain 2, input index 1. Two detents step 1.0 dB.
        let mut keys = ProgramKeys::default();
        keys.pc_encoder_fn = -97;
        let mut device = ucx2();
        let before = device.inputs()[1].dynamics.unwrap().gain_db;
        keys.apply_forwarded_encoder(&mut device, 2);
        assert_eq!(
            device.inputs()[1].dynamics.unwrap().gain_db,
            before + 1.0
        );
        assert_eq!(device.inputs()[0].dynamics.unwrap().gain_db, 0.0);
        // The gain clamps at +30 dB.
        keys.apply_forwarded_encoder(&mut device, 100);
        assert_eq!(device.inputs()[1].dynamics.unwrap().gain_db, 30.0);
    }

    #[test]
    fn dynamics_gain_detent_takes_the_high_arm_on_a_ufx_generation_profile() {
        // UFX II (product 0x1f) carries capability bit 26: code -97
        // is Dynamics Gain 10, input index 9.
        let mut keys = ProgramKeys::default();
        keys.pc_encoder_fn = -97;
        let mut device = MockDevice::open_for_profile(ProfileId::UfxIi).unwrap();
        let before = device.inputs()[9].dynamics.unwrap().gain_db;
        keys.apply_forwarded_encoder(&mut device, -2);
        assert_eq!(
            device.inputs()[9].dynamics.unwrap().gain_db,
            before - 1.0
        );
        assert_eq!(device.inputs()[1].dynamics.unwrap().gain_db, 0.0);
    }

    #[test]
    fn host_key_rows_default_to_snapshots_one_through_five() {
        // Rows 7..=11 (F4..F8) hold DEVICE_EXTRA_DEFAULTS in the
        // executor, not just in the stored configuration.
        let keys = ProgramKeys::default();
        for (offset, assignment) in DEVICE_EXTRA_DEFAULTS.iter().enumerate() {
            assert_eq!(keys.device_assignments[7 + offset], *assignment);
        }
    }

    #[test]
    fn config_change_applies_encoder_follow_on_a_host_key_row() {
        // Row 7 carried the selected encoder function; changing
        // its assignment moves the device-bank encoder function
        // exactly as on rows 0..=6.
        let mut keys = ProgramKeys::default();
        keys.device_assignments[7] = key(-89, MODE_TOGGLE);
        keys.device_encoder_fn = -89;
        let mut config = ProgramKeysConfig::default();
        config.device[7] = key(23, MODE_TOGGLE);
        keys.apply_config(&config);
        assert_eq!(keys.device_encoder_fn, 0);
        assert_eq!(keys.device_assignments[7], key(23, MODE_TOGGLE));
    }

    #[test]
    fn host_key_press_executes_a_non_snapshot_code() {
        // F4 assigned to Mono (34): one press toggles it.
        let mut keys = ProgramKeys::default();
        let mut config = ProgramKeysConfig::default();
        config.device[7] = key(34, MODE_TOGGLE);
        keys.apply_config(&config);
        let mut device = ucx2();
        let before = device.settings().mono;
        keys.apply_host_key(&mut device, 7);
        assert_eq!(device.settings().mono, !before);
        // Rows outside 7..=11 are not host keys: row 0 keeps
        // its wire-word path and does not execute here.
        keys.apply_host_key(&mut device, 0);
        assert_eq!(device.settings().mono, !before);
    }

    #[test]
    fn packed_word_walks_the_device_bank_descending() {
        let keys = ProgramKeys::default();
        let device = ucx2();
        // Six walked rows assign bits 0,2,4,6,8,10; no walked state
        // reads on at the mock defaults; the last walked row (Prog,
        // Speaker B) is assigned, and no encoder function is
        // selected on the device bank.
        assert_eq!(keys.packed_word(&device, 1, 6), 0x1_0555 | 0x80);
    }
}

fn log_result(result: Result<(), crate::Error>, what: &str) {
    if let Err(e) = result {
        log::warn!("ProgramKeys {what} failed: {e}");
    }
}
