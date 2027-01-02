//! Packed-class hardware backend: UsbH19, UfxP and Hm product 8.
//!
//! One generic backend serves every bound packed profile. It owns no
//! device-specific constant: product, firmware and capability gates
//! are resolved by the class-input functions in [`super::packed`],
//! register meanings come from the descriptor tables in
//! [`super::descriptors`], and the semantic state is the generic
//! profile-driven [`MockDevice`] model. The backend adds only the
//! transport seam and the flush/adoption laws:
//!
//! - a setter stores the value in the inner model, then flushes the
//!   cells that changed since the last successful flush through the
//!   packed send laws, as `(address, value)` word pairs on the
//!   hwdep transport (the kernel adds parity);
//! - a cell's flushed snapshot advances only when its words sent
//!   successfully, so a failed flush retries on the next flush;
//! - incoming words are decoded by the generalized dump decoder and
//!   applied to the inner model; the flushed snapshot is refreshed
//!   from the adopted state so device-originated values are not
//!   resent;
//! - the startup capture requests the class word dump and collects
//!   it by completion sentinel plus drained-batch stability, never
//!   by elapsed time.
//!
//! Binding scope follows the stated send laws
//! ([`super::packed::main_flush_present`]): every UsbH19 product,
//! every UfxP product, Hm product 8, and the UcxUfx products 4
//! (UFX) and `0x0a` (Fireface 802) bind through the main flush.
//! Product 6 (UCX) keeps its word-pair backend. Hm products
//! `0x09`, `0x20` and `0x2c` and the Df class state no main flush
//! scan and no startup word dump; they bind through the queued
//! cell law with the profile model as the seed. On UfxP
//! profiles matrix cells send in the per-crosspoint form
//! ([`super::packed::ufxp_matrix_words`]); on the UcxUfx
//! products 4 and `0x0a` they send in the tenths-record plus
//! coefficient form ([`super::packed::ucxufx_matrix_words`]).
//!
//! Profile selection at open is by the USB product-id table
//! ([`super::abi::packed_tmfx_product`]): a candidate card selects
//! the bound profile whose reference-host product id its USB
//! product id maps to; an unlisted USB product id is refused.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use crate::channel::{ChannelId, Echo, EqBandType, InputChannel, OutputChannel, PlaybackChannel, Reverb};
use crate::device::DeviceSettings;
use crate::device::RmeDevice;
use crate::error::Error;
use crate::fireface::descriptors::{descriptor_set, DescriptorSet};
use crate::fireface::dump::DecodedDump;
use crate::fireface::hwdep::Hwdep;
use crate::fireface::packed::*;
use crate::mock::MockDevice;
use crate::profile::{DumpDecoder, ProfileId, StartupCapture, WordDumpSpec};

/// The transport seam of the packed backend: word-pair writes and
/// packed-word reads. The hwdep implementation writes `(hi16, lo16)`
/// pairs for every `u32` word and reassembles incoming EV_STATE
/// payloads into words.
pub trait PackedTransport {
    /// Write `(address, value)` pairs. An error leaves every cell
    /// dirty; the caller retries the flush.
    fn write_words(&mut self, words: &[(u16, u16)]) -> Result<(), Error>;
    /// The next incoming packed word, or `None` on timeout.
    fn read_word(&mut self, timeout: Duration) -> Result<Option<u32>, Error>;
    /// Whether the transport handle still answers.
    fn is_connected(&self) -> bool;
    /// Send one single-bit (loopback field `0x0c`) value through
    /// the EP0 pan writer: register `0x16`, wValue the boolean,
    /// wIndex `0x100` plus the index low byte. Reports device
    /// success; a failed send keeps the output dirty.
    fn send_index_bool(&mut self, _index: u32, _on: bool) -> bool {
        false
    }
    /// Send the Df one-shot EP0 write: register `0x10`, wValue
    /// and wIndex `0x400`. Reports device success.
    fn send_one_shot(&mut self) -> bool {
        false
    }
    /// Send one queued output level through EP0: register
    /// `0x15`, wValue the packed level, wIndex `0x100` plus the
    /// renumbered output index low byte. Reports device success.
    fn send_output_level(&mut self, _index: u32, _packed_value: u16) -> bool {
        false
    }
    /// Send one MADIface Pro gain through EP0: register `0x1a`,
    /// wValue the packed gain value, wIndex the channel.
    /// Reports device success.
    fn send_gain(&mut self, _channel: u32, _value: u32) -> bool {
        false
    }
    /// Send one packed clock source through EP0: register `0x10`,
    /// wValue the clock-source field, wIndex the field mask.
    /// Reports device success.
    fn send_clock(&mut self, _value: u16, _mask: u16) -> bool {
        false
    }
    /// Send one field-scoped register value through EP0:
    /// register, wValue the field value, wIndex the update mask.
    /// Reports device success.
    fn send_register(&mut self, _reg: u8, _value: u16, _mask: u16) -> bool {
        false
    }
    /// Read the register `0x11` status word (4 bytes, little
    /// endian): the digital-input lock/sync/rate fields. `None`
    /// when the transport cannot read it.
    fn read_status_word(&mut self) -> Option<u32> {
        None
    }
    /// Read the register `0x1c` hardware-revision word. `None`
    /// when the transport cannot read it or the unit did not answer.
    fn read_revision_word(&mut self) -> Option<u32> {
        None
    }
}

/// The hwdep transport: kernel word writes, EV_STATE word reads.
pub struct HwdepPackedTransport {
    dev: Hwdep,
    pending: VecDeque<u32>,
}

impl HwdepPackedTransport {
    pub fn new(dev: Hwdep) -> Self {
        Self {
            dev,
            pending: VecDeque::new(),
        }
    }
}

impl PackedTransport for HwdepPackedTransport {
    fn write_words(&mut self, words: &[(u16, u16)]) -> Result<(), Error> {
        self.dev.write_words(words)?;
        Ok(())
    }

    fn read_word(&mut self, timeout: Duration) -> Result<Option<u32>, Error> {
        if let Some(word) = self.pending.pop_front() {
            return Ok(Some(word));
        }
        if !self.dev.wait(timeout)? {
            return Ok(None);
        }
        let event = self.dev.read_event()?;
        if event.kind != crate::fireface::abi::EV_STATE {
            return Ok(None);
        }
        for chunk in event.data.chunks_exact(4) {
            self.pending
                .push_back(u32::from_le_bytes(chunk.try_into().unwrap()));
        }
        Ok(self.pending.pop_front())
    }

    fn is_connected(&self) -> bool {
        self.dev.is_connected()
    }

    fn send_index_bool(&mut self, index: u32, on: bool) -> bool {
        let (value, windex) = queued_pan_ep0(index, on);
        self.dev
            .vendor(
                PAN_BOOL_REQUEST,
                crate::fireface::hwdep::Direction::Out,
                value,
                windex,
                &[],
            )
            .is_ok()
    }

    fn send_one_shot(&mut self) -> bool {
        let (value, windex) = df_one_shot_ep0();
        self.dev
            .vendor(
                DF_ONE_SHOT_REQUEST,
                crate::fireface::hwdep::Direction::Out,
                value,
                windex,
                &[],
            )
            .is_ok()
    }

    fn send_output_level(&mut self, index: u32, packed_value: u16) -> bool {
        let (value, windex) = queued_output_level_ep0(index, packed_value);
        self.dev
            .vendor(
                QUEUED_OUTPUT_LEVEL_REQUEST,
                crate::fireface::hwdep::Direction::Out,
                value,
                windex,
                &[],
            )
            .is_ok()
    }

    fn send_gain(&mut self, channel: u32, gain: u32) -> bool {
        let (value, windex) = madiface_pro_gain_ep0(channel, gain);
        self.dev
            .vendor(
                MADIFACE_PRO_GAIN_REQUEST,
                crate::fireface::hwdep::Direction::Out,
                value,
                windex,
                &[],
            )
            .is_ok()
    }

    fn send_clock(&mut self, value: u16, mask: u16) -> bool {
        self.dev
            .vendor(
                PACKED_CLOCK_REQUEST,
                crate::fireface::hwdep::Direction::Out,
                value,
                mask,
                &[],
            )
            .is_ok()
    }

    fn send_register(&mut self, reg: u8, value: u16, mask: u16) -> bool {
        self.dev
            .vendor(
                reg,
                crate::fireface::hwdep::Direction::Out,
                value,
                mask,
                &[],
            )
            .is_ok()
    }

    fn read_status_word(&mut self) -> Option<u32> {
        let data = self
            .dev
            .vendor(
                crate::fireface::protocol::req::STATUS,
                crate::fireface::hwdep::Direction::In,
                0,
                0,
                &[0u8; 4],
            )
            .ok()?;
        if data.len() < 4 {
            return None;
        }
        Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
    }

    fn read_revision_word(&mut self) -> Option<u32> {
        let data = self
            .dev
            .vendor(
                crate::fireface::protocol::req::REVISION,
                crate::fireface::hwdep::Direction::In,
                0,
                0,
                &[0u8; 4],
            )
            .ok()?;
        crate::device::decode_revision_word(&data)
    }
}

/// One matrix cell in device units, extracted from the pair model.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MatrixCell {
    source: usize,
    destination: usize,
    level_db: f32,
    pan: f32,
}

/// One Hm FX-send submission in device units: the two linear
/// values for one source at a destination pair.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FxSend {
    playback: bool,
    source: usize,
    destination: usize,
    values: [f32; 2],
}

/// One output triple in device units.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TripleCell {
    level_db: f32,
    pan: f32,
    muted: bool,
    linked: bool,
}

/// The extracted cell state of the inner model: every value the
/// flush laws can send, aligned with the descriptor tables. The
/// flushed snapshot is one of these; a flush sends the cells that
/// differ from it.
#[derive(Clone, Debug, PartialEq)]
struct CellState {
    inputs: Vec<Vec<Option<f32>>>,
    outputs: Vec<Vec<Option<f32>>>,
    settings: Vec<Option<f32>>,
    output_dsp: Vec<Vec<Option<f32>>>,
    matrix: Vec<MatrixCell>,
    triples: Vec<TripleCell>,
    /// The two host-pan linear values of each playback strip
    /// (vendor cells: FX send, mute, phase, stereo link, M/S).
    playback_fx: Vec<[f32; 2]>,
    /// Hm FX-send submissions extracted for the queued law:
    /// inputs, playbacks, then outputs.
    fx_sends: Vec<FxSend>,
    input_names: Vec<String>,
    output_names: Vec<String>,
    selector: Option<f32>,
    /// The loopback flag of each output, in output order.
    loopbacks: Vec<bool>,
}

fn bool_cell(on: bool) -> Option<f32> {
    Some(if on { 1.0 } else { 0.0 })
}

fn linear_db(volume: f32) -> f32 {
    if volume <= 0.0 {
        -65.0
    } else {
        (20.0 * volume.log10()).clamp(-65.0, 6.0)
    }
}

/// The loop-DSP cells of one strip (fields `0x15..=0x2f`), the
/// inverse of the packed DSP seed law.
fn dsp_cells(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    eq: Option<&crate::channel::InputEq>,
    dynamics: Option<&crate::channel::Dynamics>,
) -> Vec<Option<f32>> {
    descriptors
        .iter()
        .map(|descriptor| {
            let eq = eq?;
            let _ = dynamics;
            match descriptor.field {
                0x15 => bool_cell(eq.low_cut_enabled),
                0x16 => bool_cell(eq.enabled),
                0x17 => Some(match eq.low_cut_slope_db_oct {
                    12 => 1.0,
                    18 => 2.0,
                    24 => 3.0,
                    _ => 0.0,
                }),
                0x18 => Some(f32::from(eq.low_cut_freq_hz)),
                0x19 | 0x1c | 0x1f => {
                    let band = (descriptor.field - 0x19) / 3;
                    Some(f32::from(eq.bands[band as usize].freq_hz))
                }
                0x1a | 0x1d | 0x20 => {
                    let band = (descriptor.field - 0x1a) / 3;
                    Some(eq.bands[band as usize].q)
                }
                0x1b | 0x1e | 0x21 => {
                    let band = (descriptor.field - 0x1b) / 3;
                    Some(eq.bands[band as usize].gain_db)
                }
                0x22 => Some(if eq.bands[0].band_type == EqBandType::LowShelf {
                    1.0
                } else {
                    0.0
                }),
                0x23 => Some(match eq.bands[2].band_type {
                    EqBandType::HighShelf => 1.0,
                    EqBandType::LowPass => 2.0,
                    _ => 0.0,
                }),
                _ => None,
            }
        })
        .collect()
}

fn dynamics_cells(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    dynamics: Option<&crate::channel::Dynamics>,
) -> Vec<Option<f32>> {
    descriptors
        .iter()
        .map(|descriptor| {
            let dyn_ = dynamics?;
            match descriptor.field {
                0x24 => bool_cell(dyn_.auto_level),
                0x25 => bool_cell(dyn_.on),
                0x26 => Some(dyn_.auto_max_gain_db),
                0x27 => Some(dyn_.auto_headroom_db),
                0x28 => Some(dyn_.auto_rise_s),
                0x29 => Some(dyn_.gain_db),
                0x2a => Some(f32::from(dyn_.attack_ms)),
                0x2b => Some(f32::from(dyn_.release_ms)),
                0x2c => Some(dyn_.comp_threshold_db),
                0x2d => Some(dyn_.comp_ratio),
                0x2e => Some(dyn_.exp_threshold_db),
                0x2f => Some(dyn_.exp_ratio),
                _ => None,
            }
        })
        .collect()
}

/// Merge the DSP and dynamics cells of one strip row: a cell comes
/// from the EQ table or the dynamics table, by descriptor field.
fn strip_dsp_row(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    eq: Option<&crate::channel::InputEq>,
    dynamics: Option<&crate::channel::Dynamics>,
) -> Vec<Option<f32>> {
    let from_eq = dsp_cells(descriptors, eq, dynamics);
    let from_dyn = dynamics_cells(descriptors, dynamics);
    from_eq
        .into_iter()
        .zip(from_dyn)
        .map(|(a, b)| a.or(b))
        .collect()
}

fn input_row(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    input: &InputChannel,
    settings: &DeviceSettings,
) -> Vec<Option<f32>> {
    let mut row = Vec::with_capacity(descriptors.len());
    for descriptor in descriptors {
        let cell = match descriptor.field {
            0x00 if input.id % 2 == 0 => bool_cell(
                settings
                    .input_pair_link
                    .get(input.id / 2)
                    .copied()
                    .unwrap_or(true),
            ),
            0x02 => bool_cell(input.mute),
            0x04 => Some(f32::from(input.ref_level)),
            0x05 => input.gain.map(|gain| gain as f32),
            0x06 => bool_cell(input.autoset),
            0x07 => bool_cell(input.phase),
            0x08 => bool_cell(input.ms_proc),
            0x09 => Some(input.width.clamp(-1.0, 1.0)),
            0x0b => Some(input.fx_send_db),
            0x0d => bool_cell(input.phantom),
            0x0e => bool_cell(input.instrument),
            0x0f => bool_cell(input.record),
            0x10 => Some(input.play_channel as f32),
            0x14 => bool_cell(input.pad),
            0x15..=0x2f => strip_dsp_row(
                std::slice::from_ref(descriptor),
                input.eq.as_ref(),
                input.dynamics.as_ref(),
            )
            .into_iter()
            .next()
            .flatten(),
            _ => None,
        };
        row.push(cell);
    }
    row
}

fn output_row(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    output: &OutputChannel,
    settings: &DeviceSettings,
) -> Vec<Option<f32>> {
    let mut row = Vec::with_capacity(descriptors.len());
    for descriptor in descriptors {
        let cell = match descriptor.field {
            0x00 if output.id % 2 == 0 => bool_cell(
                settings.output_link.get(output.id / 2).copied().unwrap_or(true),
            ),
            0x02 => bool_cell(output.mute),
            0x03 => Some(output.fx_return_db),
            0x04 => Some(f32::from(output.ref_level)),
            0x05 => Some(output.gain_value),
            0x07 => bool_cell(if output.id % 2 == 0 {
                output.phase_l
            } else {
                output.phase_r
            }),
            0x0f => bool_cell(output.ms_proc),
            0x10 => Some(output.play_channel as f32),
            0x34 => Some(output.crossfeed as f32),
            0x15..=0x2f => strip_dsp_row(
                std::slice::from_ref(descriptor),
                output.eq.as_ref(),
                output.dynamics.as_ref(),
            )
            .into_iter()
            .next()
            .flatten(),
            _ => None,
        };
        row.push(cell);
    }
    row
}

fn settings_row(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    settings: &DeviceSettings,
) -> Vec<Option<f32>> {
    descriptors
        .iter()
        .map(|descriptor| match descriptor.field {
            0x01 => bool_cell(settings.output_mute_enable),
            0x11 => Some(match settings.main_out {
                // The cell is the zero-based output channel times
                // two (factor 0.5 on the wire): pair * 4.
                Some(pair) => pair as f32 * 4.0,
                None => -2.0,
            }),
            0x1a => bool_cell(settings.dim),
            0x1b => Some(settings.dim_amount_db),
            0x1f => Some(settings.recall_db),
            0x22 => bool_cell(settings.mono),
            // Field `0x2d` is the reverb algorithm leaf; the
            // flush applies the leaf-to-wire permutation in the
            // fifteen-name generation.
            0x2d => settings
                .reverb
                .as_ref()
                .map(|reverb| f32::from(reverb.kind)),
            0x2c..=0x40 => effects_cell(descriptor.field, settings),
            _ => None,
        })
        .collect()
}

fn effects_cell(field: u16, settings: &DeviceSettings) -> Option<f32> {
    if let Some(reverb) = &settings.reverb {
        let cell = match field {
            0x2c => bool_cell(reverb.on),
            0x2e => Some(f32::from(reverb.pre_delay_ms)),
            0x2f => Some(f32::from(reverb.low_cut_hz)),
            0x30 => Some(f32::from(reverb.high_cut_hz)),
            0x31 => Some(f32::from(reverb.attack_ms)),
            0x32 => Some(f32::from(reverb.hold_ms)),
            0x33 => Some(f32::from(reverb.release_ms)),
            0x34 => Some(reverb.room_scale),
            0x35 => Some(f32::from(reverb.reverb_time_ds) / 10.0),
            0x36 => Some(f32::from(reverb.high_damp_hz)),
            0x37 => Some(f32::from(reverb.smoothness)),
            0x38 => Some(reverb.volume_db),
            0x39 => Some(reverb.width / 100.0),
            _ => None,
        };
        if cell.is_some() {
            return cell;
        }
    }
    if let Some(echo) = &settings.echo {
        return match field {
            0x3a => bool_cell(echo.on),
            0x3b => Some(f32::from(echo.kind)),
            0x3c => Some(f32::from(echo.delay_ms) / 1000.0),
            0x3d => Some(f32::from(echo.feedback)),
            0x3e => Some(f32::from(echo.high_cut)),
            0x3f => Some(echo.volume_db),
            0x40 => Some(echo.width / 100.0),
            _ => None,
        };
    }
    None
}

fn output_dsp_row(
    descriptors: &[crate::fireface::descriptors::DescriptorEntry],
    output: &OutputChannel,
) -> Vec<Option<f32>> {
    let Some(room) = &output.roomeq else {
        return vec![None; descriptors.len()];
    };
    descriptors
        .iter()
        .map(|descriptor| match descriptor.field {
            0x35 => bool_cell(room.enabled),
            0x36 => Some(output.delay_ms.max(0.0)),
            0x37..=0x51 => {
                let offset = descriptor.field - 0x37;
                let band = &room.bands[(offset / 3) as usize];
                Some(match offset % 3 {
                    0 => f32::from(band.freq_hz),
                    1 => band.q,
                    _ => band.gain_db,
                })
            }
            0x52 => room.bands[0].type_code.map(|code| code as f32),
            0x53 => room.bands[7].type_code.map(|code| code as f32),
            0x54 => room.bands[8].type_code.map(|code| code as f32),
            _ => None,
        })
        .collect()
}

/// The host local time as (year, month, day, hour, minute,
/// second), or `None` when the host cannot supply it.
fn local_time_now() -> Option<(u16, u16, u16, u16, u16, u16)> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let time = secs.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::localtime_r(&time, &mut tm) };
    if result.is_null() {
        return None;
    }
    let part = |value: i32| u16::try_from(value).unwrap_or(0);
    Some((
        part(tm.tm_year + 1900),
        part(tm.tm_mon + 1),
        part(tm.tm_mday),
        part(tm.tm_hour),
        part(tm.tm_min),
        part(tm.tm_sec),
    ))
}

/// Extract every sendable cell from the inner model state.
fn extract_cells(
    inner: &MockDevice,
    descriptors: &DescriptorSet,
    input_count: usize,
    product: u32,
) -> CellState {
    let settings = inner.settings();
    let inputs: Vec<Vec<Option<f32>>> = inner
        .inputs()
        .iter()
        .map(|input| input_row(&descriptors.input, input, settings))
        .collect();
    let outputs: Vec<Vec<Option<f32>>> = inner
        .outputs()
        .iter()
        .map(|output| output_row(&descriptors.output, output, settings))
        .collect();
    let output_dsp: Vec<Vec<Option<f32>>> = inner
        .outputs()
        .iter()
        .map(|output| output_dsp_row(&descriptors.output_dsp, output))
        .collect();
    let settings_cells = settings_row(&descriptors.settings, settings);

    let pair_count = inner.output_pair_count();
    let output_linked = |pair: usize| settings.output_link.get(pair).copied().unwrap_or(true);
    let mut matrix = Vec::new();
    let mut push_source = |source: usize,
                           volumes: &[f32],
                           pans: &[i8],
                           odd_volumes: &[Option<f32>],
                           odd_pans: &[Option<i8>]| {
        for pair in 0..pair_count {
            let Some(&volume) = volumes.get(pair) else {
                continue;
            };
            let pan = pans.get(pair).copied().unwrap_or(0);
            matrix.push(MatrixCell {
                source,
                destination: pair * 2,
                level_db: linear_db(volume),
                pan: f32::from(pan) / 100.0,
            });
            if !output_linked(pair) {
                if let Some(odd_volume) = odd_volumes.get(pair).copied().flatten() {
                    let odd_pan = odd_pans
                        .get(pair)
                        .copied()
                        .flatten()
                        .unwrap_or(pan);
                    matrix.push(MatrixCell {
                        source,
                        destination: pair * 2 + 1,
                        level_db: linear_db(odd_volume),
                        pan: f32::from(odd_pan) / 100.0,
                    });
                }
            }
        }
    };
    for (index, input) in inner.inputs().iter().enumerate() {
        // A linked input pair collapses to its even member's cell
        // on the device, as the seed law reads it.
        if index % 2 == 1
            && settings.input_pair_link.get(index / 2).copied().unwrap_or(true)
        {
            continue;
        }
        push_source(
            index,
            &input.volumes,
            &input.pans,
            &input.odd_volumes,
            &input.odd_pans,
        );
    }
    for (index, playback) in inner.playbacks().iter().enumerate() {
        push_source(
            input_count + index,
            &playback.volumes,
            &playback.pans,
            &playback.odd_volumes,
            &playback.odd_pans,
        );
    }

    let triples: Vec<TripleCell> = inner
        .outputs()
        .iter()
        .enumerate()
        .map(|(index, output)| TripleCell {
            level_db: linear_db(output.volume),
            pan: f32::from(output.balance) / 100.0,
            muted: output.mute,
            linked: output_linked(index / 2),
        })
        .collect();

    let playback_fx: Vec<[f32; 2]> = inner
        .playbacks()
        .iter()
        .enumerate()
        .map(|(index, playback)| {
            playback_pan_values(
                playback.fx_send_db,
                playback.mute,
                playback.phase,
                !playback.split,
                playback.ms_proc,
                index % 2 == 1,
            )
        })
        .collect();

    // Hm FX-send submissions: inputs and playbacks expand
    // through the host-pan law to the input/playback dest base;
    // a linked output pair sends both members' FX-return linears
    // swapped between the two destinations, an unlinked output
    // sends half its linear to both. Laws: DIGIFACE-USB section 6.
    let (fx_in_base, fx_out_base) = hm_fx_dest_bases(product);
    let mut fx_sends: Vec<FxSend> = Vec::new();
    for (index, input) in inner.inputs().iter().enumerate() {
        let linked = settings
            .input_pair_link
            .get(index / 2)
            .copied()
            .unwrap_or(true);
        fx_sends.push(FxSend {
            playback: false,
            source: index,
            destination: fx_in_base,
            values: playback_pan_values(
                input.fx_send_db,
                input.mute,
                input.phase,
                linked,
                input.ms_proc,
                index % 2 == 1,
            ),
        });
    }
    for (index, values) in playback_fx.iter().enumerate() {
        fx_sends.push(FxSend {
            playback: true,
            source: index,
            destination: fx_in_base,
            values: *values,
        });
    }
    for (pair, chunk) in inner.outputs().chunks(2).enumerate() {
        let linked = settings
            .output_link
            .get(pair)
            .copied()
            .unwrap_or(true);
        let first = output_fx_linear(chunk[0].fx_return_db);
        if linked && chunk.len() == 2 {
            let second = output_fx_linear(chunk[1].fx_return_db);
            fx_sends.push(FxSend {
                playback: false,
                source: pair * 2,
                destination: fx_out_base,
                values: [first, second],
            });
            fx_sends.push(FxSend {
                playback: false,
                source: pair * 2 + 1,
                destination: fx_out_base,
                values: [second, first],
            });
        } else {
            for (offset, output) in chunk.iter().enumerate() {
                let linear = output_fx_linear(output.fx_return_db);
                fx_sends.push(FxSend {
                    playback: false,
                    source: pair * 2 + offset,
                    destination: fx_out_base,
                    values: [linear * 0.5, linear * 0.5],
                });
            }
        }
    }

    let selector = {
        let main = match settings.main_out {
            Some(pair) => pair as f32 * 4.0,
            None => -2.0,
        };
        let main_b = match settings.main_b_out {
            Some(pair) => pair as f32 * 4.0,
            None => -2.0,
        };
        let gate = if settings.speaker_b { 1.0 } else { 0.0 };
        Some(selector_sent(main, main_b, gate))
    };

    CellState {
        inputs,
        outputs,
        settings: settings_cells,
        output_dsp,
        matrix,
        triples,
        playback_fx,
        fx_sends,
        input_names: inner
            .inputs()
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                let linked_odd = index % 2 == 1
                    && settings
                        .input_pair_link
                        .get(index / 2)
                        .copied()
                        .unwrap_or(true);
                if linked_odd {
                    String::new()
                } else {
                    channel.name.clone()
                }
            })
            .collect(),
        output_names: inner
            .outputs()
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                if index % 2 == 1 && output_linked(index / 2) {
                    String::new()
                } else {
                    channel.name.clone()
                }
            })
            .collect(),
        selector,
        loopbacks: inner.outputs().iter().map(|c| c.loopback).collect(),
    }
}

fn changed_rows(
    current: &[Vec<Option<f32>>],
    flushed: Option<&[Vec<Option<f32>>]>,
) -> Vec<Vec<Option<f32>>> {
    current
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let previous = flushed.and_then(|rows| rows.get(index));
            row.iter()
                .enumerate()
                .map(|(cell, value)| match previous.and_then(|row| row.get(cell)) {
                    Some(old) if old == value => None,
                    _ => *value,
                })
                .collect()
        })
        .collect()
}

fn changed_flat(
    current: &[Option<f32>],
    flushed: Option<&[Option<f32>]>,
) -> Vec<Option<f32>> {
    current
        .iter()
        .enumerate()
        .map(|(index, value)| match flushed.and_then(|cells| cells.get(index)) {
            Some(old) if old == value => None,
            _ => *value,
        })
        .collect()
}

/// The generic packed-class backend over a [`PackedTransport`].
pub struct PackedFireface<T: PackedTransport> {
    inner: MockDevice,
    model_name: String,
    transport: T,
    profile: &'static crate::profile::DeviceProfile,
    decoder: DumpDecoder,
    product: u32,
    firmware: u16,
    version_byte: u8,
    capability_0x1000: bool,
    descriptors: DescriptorSet,
    flushed: Option<CellState>,
    tail: PackedFlushTail,
    countdown: CountdownGate,
    card: i32,
    serial: String,
    capture: Option<CaptureState>,
    captured_dump: Option<DecodedDump>,
    /// Queued-cell state, present on queued profiles (Hm
    /// products `0x09`/`0x20`/`0x2c` and the Df class).
    queued: bool,
    cell_queue: HmCellQueue,
    /// Register-block info words the queued mode and rate band
    /// laws read (second and fourth dwords).
    info_second: u32,
    info_fourth: u32,
    /// The status bit 20 value cached at the last renumbering
    /// refresh. The gate refreshes only when bit 20 changes;
    /// the cache seeds clear, so a unit that starts with bit 20
    /// clear does not renumber until a 1-to-0 transition.
    renumber_bit20_cached: bool,
    /// The renumbering gate as of the last bit-20 refresh.
    renumber_gate_cached: bool,
    /// Whether the Df one-shot send has succeeded this session.
    one_shot_sent: bool,
    /// Per-address device queue-slot bindings of the queued
    /// cell law, present on queued profiles.
    queued_bindings: QueuedSlotBindings,
    /// Whether the queued slot init sweep has sent this session.
    queued_sweep_done: bool,
    /// The last sent queued output level per output index
    /// (linear volume, mute), for change detection.
    queued_output_levels: Vec<(f32, bool)>,
    /// The last sent MADIface Pro gain per preamp channel, for
    /// change detection on the EP0 gain send.
    sent_gains: Vec<Option<u32>>,
    /// Stored remote key assignments for the flush packed word
    /// and for forwarded remote words. Each decoder executes its
    /// class's forwarded words through the shared executor (see
    /// `apply_forwarded_remote_word`); every decoder carries the
    /// assignments the flush word reads.
    program_keys: crate::program_keys::ProgramKeys,
    /// The generation byte that selects the forwarded-remote
    /// branch, as last seeded: dump word `0x3f00` (bits 8..15) on
    /// the UcxUfx decoder, word `0x3cb6` on the Hm decoder.
    /// Product `0x0a` at generation `0x14` or above takes the
    /// forwarded branch; the Hm class takes its forwarded
    /// encoder at generation `0x35` or above.
    remote_generation: u16,
    /// The last read register `0x11` status word and when it was
    /// read, for the digital-input sync report. Refreshed by
    /// `poll_events`.
    sync_word: Option<(std::time::Instant, u32)>,
    /// Register `0x1c` hardware-revision word, read once at open.
    hw_revision: Option<u32>,
}

struct CaptureState {
    stream: Vec<u32>,
    words: HashMap<u16, u16>,
    pending: bool,
    /// Consecutive drained batches with no new distinct address,
    /// counted once the completion words are present.
    stable_batches: u32,
}

impl<T: PackedTransport> PackedFireface<T> {
    /// Open a packed backend for one bound profile over `transport`.
    /// `product` is the reference-host product id and `firmware` the
    /// unit firmware value the class gates read. A profile with a
    /// startup word dump binds through the main flush laws; a
    /// queued profile (no dump, queued cell law) binds through the
    /// queued send laws. Every other profile is refused.
    pub fn with_transport(
        transport: T,
        profile_id: ProfileId,
        product: u32,
        firmware: u16,
    ) -> Result<Self, Error> {
        let profile = crate::profiles::profile(profile_id);
        let (decoder, queued) = match profile_id.startup_capture() {
            StartupCapture::WordDump(spec) => {
                if !main_flush_present(spec.decoder, product) {
                    return Err(Error::InvalidChannel(format!(
                        "packed class {:?} product {product:#x} states no main flush",
                        spec.decoder
                    )));
                }
                (spec.decoder, false)
            }
            _ => match profile_id.queued_dump_decoder() {
                Some(decoder) => (decoder, true),
                None => {
                    return Err(Error::InvalidChannel(format!(
                        "profile {profile_id:?} has no packed word dump"
                    )))
                }
            },
        };
        let inner = MockDevice::open_for_profile(profile_id)?;
        let version_byte = firmware as u8;
        let descriptors = descriptor_set(decoder, product, version_byte);
        let mut device = Self {
            inner,
            model_name: profile.model_name.to_string(),
            transport,
            profile,
            decoder,
            product,
            firmware,
            version_byte,
            capability_0x1000: false,
            descriptors,
            flushed: None,
            tail: PackedFlushTail::new(0xffff_ffff),
            countdown: CountdownGate::default(),
            card: -1,
            serial: String::new(),
            capture: None,
            captured_dump: None,
            queued,
            cell_queue: HmCellQueue::with_capacity(hm_queue_params(product, 0).capacity),
            info_second: 0,
            info_fourth: 0,
            renumber_bit20_cached: false,
            renumber_gate_cached: false,
            one_shot_sent: false,
            queued_bindings: QueuedSlotBindings::new(queued_init_slot_count(product)),
            queued_sweep_done: false,
            queued_output_levels: Vec::new(),
            sent_gains: Vec::new(),
            program_keys: crate::program_keys::ProgramKeys::default(),
            remote_generation: 0,
            sync_word: None,
            hw_revision: None,
        };
        device.hw_revision = device.transport.read_revision_word();
        // An FS unit's optical and termination fields stand on
        // register `0x17` bits 0-2 (see `is_802_fs`).
        if queued {
            // No startup dump seeds the model, so the flushed
            // snapshot starts at the profile defaults: only
            // changes made after open send.
            let seeded = device.extract();
            device.flushed = Some(seeded);
            if decoder == DumpDecoder::Df {
                // The Df startup countdown suppresses matrix
                // sends while the loopback tail and the one-shot
                // send still fire.
                device.countdown.set(5);
            } else if decoder == DumpDecoder::Hm {
                // The Hm startup countdown seeds per product:
                // 10 for product 7, 0 for products 9, 32 and 44,
                // and 14 for every other product.
                device.countdown.set(hm_countdown_seed(product));
            }
        }
        Ok(device)
    }

    /// Whether this backend sends through the queued cell law.
    pub fn is_queued(&self) -> bool {
        self.queued
    }

    /// Whether the served unit is a Fireface 802 FS: product `0x0a`
    /// with a hardware revision (register `0x1c` high word) of at
    /// least 200.
    fn is_802_fs(&self) -> bool {
        self.product == 0x0a && self.hw_revision.is_some_and(|rev| rev >= 200)
    }

    /// Supply the register-block info words the queued mode,
    /// renumbering and rate-band laws read: the second and
    /// fourth dwords of the register `0x11` block, and the
    /// zero-flag word state. Rebuilds the cell queue at the
    /// rate-band capacity; call before the first send.
    pub fn set_info_words(&mut self, info_second: u32, info_fourth: u32, zero_flag_is_zero: bool) {
        self.info_second = info_second;
        self.info_fourth = info_fourth;
        // The renumbering gate refreshes only on a bit-20
        // change: it then reads set exactly when bit 20 is
        // clear and the zero-flag word reads zero.
        let bit20_set = (info_fourth >> 20) & 1 == 1;
        if bit20_set != self.renumber_bit20_cached {
            self.renumber_bit20_cached = bit20_set;
            self.renumber_gate_cached =
                queued_renumber_gate(self.product, bit20_set, zero_flag_is_zero);
        }
        let rate_code = (info_second >> 24) & 0xf;
        self.cell_queue = HmCellQueue::with_capacity(hm_queue_params(self.product, rate_code).capacity);
    }

    fn queued_mode(&self) -> u8 {
        queued_transport_mode(self.decoder, self.info_second, self.info_fourth)
    }

    fn queued_renumber(&self) -> bool {
        self.renumber_gate_cached
    }

    /// Submit one Hm FX-send value through the queued cell law:
    /// a nonzero value binds its address slot and sends the
    /// value word (plus the address word on a first bind); a
    /// zero value unbinds the slot and sends the zero word.
    /// Laws: DIGIFACE-USB-PROTOCOL-SPEC section 6.
    fn submit_queued_fx<T2: PackedTransport>(
        bindings: &mut QueuedSlotBindings,
        transport: &mut T2,
        playback: bool,
        source: usize,
        destination: usize,
        value: f32,
        mode: u8,
        renumber: bool,
    ) -> Result<(), Error> {
        let failed = || {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "queued fx submit failed",
            ))
        };
        let scaled = round_half_away(value * 32768.0);
        let address_slot = HmCellQueue::slot_index(playback, source, destination);
        let address = queued_address(playback, source, destination, mode, renumber);
        if scaled == 0 {
            if let Some(queue_slot) = bindings.unbind(address_slot) {
                let words = queued_device_words(queue_slot, address, 0, false);
                let pairs: Vec<(u16, u16)> = words
                    .iter()
                    .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                    .collect();
                transport.write_words(&pairs).map_err(|_| failed())?;
            }
            return Ok(());
        }
        let Some((queue_slot, bind)) = bindings.bind(address_slot) else {
            return Err(failed());
        };
        let words =
            queued_device_words(queue_slot, address, queued_packed_value(scaled), bind);
        let pairs: Vec<(u16, u16)> = words
            .iter()
            .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
            .collect();
        match transport.write_words(&pairs) {
            Ok(()) => Ok(()),
            Err(_) => {
                if bind {
                    bindings.unbind(address_slot);
                }
                Err(failed())
            }
        }
    }

    /// Attach the transport identity of an opened unit.
    pub fn set_card_serial(&mut self, card: i32, serial: String) {
        self.card = card;
        self.serial = serial;
    }

    /// Kernel card index of the opened unit, `-1` off-transport.
    pub fn card(&self) -> i32 {
        self.card
    }

    /// The inner generic model.
    pub fn inner(&self) -> &MockDevice {
        &self.inner
    }

    /// The reference-host product id of this unit.
    pub fn product(&self) -> u32 {
        self.product
    }

    /// Send one field-scoped settings value through EP0 and report
    /// the outcome. `pair` is the law's `(wValue, wIndex)`; `None`
    /// (no decoded law for this product or code) is an error, as is
    /// a failed send. The caller adopts the value only on `Ok`.
    fn send_settings_field(
        &mut self,
        reg: u8,
        pair: Option<(u16, u16)>,
        what: &str,
    ) -> Result<(), Error> {
        let Some((value, mask)) = pair else {
            return Err(Error::InvalidChannel(format!(
                "{what} writes are not decoded for this backend"
            )));
        };
        if !self.transport.send_register(reg, value, mask) {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "packed settings send failed",
            )));
        }
        Ok(())
    }

    /// Set the class capability bit `0x1000` input. The derivation
    /// of the bit from the capability word is not stated; callers
    /// that measured the word supply it.
    pub fn set_capability_0x1000(&mut self, on: bool) {
        self.capability_0x1000 = on;
    }

    /// Set the startup countdown value. While nonzero the flush
    /// produces no words.
    pub fn set_countdown(&mut self, countdown: u32) {
        self.countdown.set(countdown);
    }

    fn spec(&self) -> Option<WordDumpSpec> {
        match self.profile.id.startup_capture() {
            StartupCapture::WordDump(spec) => Some(spec),
            _ => None,
        }
    }

    fn extract(&self) -> CellState {
        extract_cells(
            &self.inner,
            &self.descriptors,
            self.inner.inputs().len(),
            self.product,
        )
    }

    /// Seed the inner model from a decoded dump and mark the seeded
    /// cells flushed, so device-originated values are not resent.
    pub fn seed_from_dump(&mut self, dump: &DecodedDump) {
        // The generation byte selects the forwarded-remote branch.
        // The Hm class carries it in the high byte of word `0x3cb6`;
        // every other class here carries it in word `0x3f00`.
        let generation_word = match self.decoder {
            DumpDecoder::Hm => dump.words.get(&0x3cb6),
            _ => dump.words.get(&0x3f00),
        };
        if let Some(word) = generation_word {
            self.remote_generation = (word >> 8) as u16;
        }
        if let Some(version) = dump.version {
            self.version_byte = version;
            self.descriptors = descriptor_set(self.decoder, self.product, version);
        }
        let mut scene = self.inner.capture_scene();
        dump.apply_to_scene(&mut scene);
        let _ = self.inner.apply_scene(&scene);
        // The standalone-MIDI gate stands outside the descriptor
        // table (it stops at word `0x3d04`): seed it from the raw
        // dump word on the Fireface 802. Live words reach this same
        // seed through `apply_live_words`.
        if self.product == 0x0a {
            if let Some(word) = dump.words.get(&0x3d43) {
                self.inner.settings_mut().standalone_midi = *word != 0;
            }
        }
        self.flushed = Some(self.extract());
    }

    /// Apply one batch of live incoming words to the inner model
    /// and mark the adopted cells flushed.
    pub fn apply_live_words(&mut self, words: &[u32]) {
        let Some(spec) = self.spec() else {
            return;
        };
        if words.is_empty() {
            return;
        }
        let dump = DecodedDump::decode_packed(
            self.decoder,
            words,
            &spec,
            self.product,
            self.inner.inputs().len(),
            self.inner.outputs().len(),
        );
        self.seed_from_dump(&dump);
        // Forwarded remote words execute after the seeded cells
        // adopt, so their writes flush as ordinary changes. Each
        // decoder carries its class's forwarded words: the UcxUfx
        // class carries the mini-DIN word `0x3f03` (on product
        // `0x0a` at generation `0x14` or above, only the encoder
        // byte as-is, with the ARC USB key mask in word `0x3f06`);
        // the UsbH19 and UfxP classes carry the ARC USB encoder
        // word (`0x3083`, `0x3203`) and key mask (`0x3084`,
        // `0x3204`); the Hm class carries the ARC USB key mask in
        // word `0x3cbc` and, at generation `0x35` or above, its
        // encoder word `0x3cb9` in the forwarded form.
        for word in words {
            if let Some((addr, value)) = crate::fireface::dump::unpack_packed_word(*word) {
                self.apply_forwarded_remote_word(addr, value);
            }
        }
    }

    /// Whether this unit takes the 802 generation `>= 0x14`
    /// forwarded-remote branch: product `0x0a` with the `0x3f00`
    /// generation byte at or above `0x14`.
    fn packed_802_remote_active(&self) -> bool {
        self.product == 0x0a && self.remote_generation >= 0x14
    }

    /// The forwarded encoder byte of an encoder word in the
    /// UsbH19, UfxP and Hm classes: bit 13 set ORs `0xc000` into
    /// the value, otherwise the value masks to `0x3fff`; the
    /// delta is the transformed high byte as a signed byte,
    /// applied as-is.
    fn forwarded_encoder(&self, value: u16) -> (u16, i8) {
        let transformed = if value & 0x2000 != 0 {
            value | 0xc000
        } else {
            value & 0x3fff
        };
        (transformed, (transformed >> 8) as u8 as i8)
    }

    /// Execute one forwarded remote word through the shared
    /// ProgramKeys executor against the inner model.
    ///
    /// The forwarded ARC USB words (the 802 branch, the UsbH19
    /// and UfxP encoder and key-mask words, and the Hm key mask
    /// and generation-`0x35` encoder word) execute only while
    /// the startup countdown has expired. The mini-DIN word
    /// carries no such gate.
    fn apply_forwarded_remote_word(&mut self, addr: u16, value: u16) {
        let pc_allowed = self.countdown.writes_allowed();
        let (encoder_word, encoder_byte) = self.forwarded_encoder(value);
        let hm_forwarded_encoder =
            self.decoder == DumpDecoder::Hm && self.remote_generation >= 0x35;
        let mut keys = std::mem::take(&mut self.program_keys);
        match (self.decoder, addr) {
            (DumpDecoder::UcxUfx, 0x3f03) if self.packed_802_remote_active() => {
                if pc_allowed {
                    keys.apply_forwarded_encoder(&mut self.inner, (value >> 8) as u8 as i8);
                }
            }
            (DumpDecoder::UcxUfx, 0x3f03) => {
                keys.apply_device_word(&mut self.inner, value);
            }
            (DumpDecoder::UcxUfx, 0x3f06) if self.packed_802_remote_active() && pc_allowed => {
                keys.apply_pc_mask(&mut self.inner, value);
            }
            (DumpDecoder::UsbH19, 0x3083) | (DumpDecoder::UfxP, 0x3203)
                if pc_allowed && encoder_word != 0 =>
            {
                keys.apply_forwarded_encoder(&mut self.inner, encoder_byte);
            }
            (DumpDecoder::UsbH19, 0x3084) | (DumpDecoder::UfxP, 0x3204) if pc_allowed => {
                keys.apply_pc_mask(&mut self.inner, value);
            }
            (DumpDecoder::Hm, 0x3cbc) if pc_allowed => {
                keys.apply_pc_mask(&mut self.inner, value);
            }
            (DumpDecoder::Hm, 0x3cb9)
                if pc_allowed && hm_forwarded_encoder && encoder_word != 0 =>
            {
                keys.apply_forwarded_encoder(&mut self.inner, encoder_byte);
            }
            _ => {}
        }
        self.program_keys = keys;
    }

    /// Send the single-bit (loopback field `0x0c`) tail: every
    /// output whose loopback flag changed since the flushed
    /// snapshot sends through the EP0 pan writer, unless the
    /// send is suppressed for this product and index. A failed
    /// send errors the flush; the snapshot does not advance.
    fn flush_loopback_tail(&mut self) -> Result<(), Error> {
        let previous_loopbacks: Option<Vec<bool>> =
            self.flushed.as_ref().map(|state| state.loopbacks.clone());
        let current_loopbacks: Vec<bool> =
            self.inner.outputs().iter().map(|c| c.loopback).collect();
        let mode = self.queued_mode();
        let renumber = self.queued_renumber();
        for (index, &on) in current_loopbacks.iter().enumerate() {
            let unchanged = previous_loopbacks
                .as_ref()
                .is_some_and(|state| state.get(index).copied() == Some(on));
            if unchanged || queued_pan_suppressed(self.product, index as u32) {
                continue;
            }
            let wire_index = queued_pan_index(index as u32, mode, renumber);
            if !self.transport.send_index_bool(wire_index, on) {
                return Err(Error::Io(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "loopback send failed",
                )));
            }
        }
        Ok(())
    }

    /// Send the Df one-shot write once per session, on products
    /// that take it. A failed send errors the flush and retries
    /// on the next flush.
    fn flush_one_shot_tail(&mut self) -> Result<(), Error> {
        if df_one_shot_present(self.product) && !self.one_shot_sent {
            if !self.transport.send_one_shot() {
                return Err(Error::Io(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "one-shot send failed",
                )));
            }
            self.one_shot_sent = true;
        }
        Ok(())
    }

    /// Send every cell that changed since the last successful
    /// flush, in the class flush order: input strip, matrix,
    /// output strip and triples, output DSP, settings and
    /// selector, name tails, heartbeat tail. Queued profiles
    /// drain the cell queue, send matrix levels through the
    /// queued cell law, then the loopback tail and the Df
    /// one-shot. The flushed snapshot advances only when the
    /// writes succeed. This inherent flush carries a different
    /// name from the trait flush: every setter flushes
    /// synchronously, so the trait flush (wait for queued
    /// writes) is a correct no-op here.
    pub fn flush_cells(&mut self) -> Result<(), Error> {
        if self.queued && !self.queued_sweep_done {
            // The queued slot init sweep binds every device
            // queue slot to the sentinel address once per
            // session, before the startup countdown expires.
            let mut pairs: Vec<(u16, u16)> = queued_init_words(self.product)
                .iter()
                .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                .collect();
            for chunk in pairs.chunks_mut(crate::fireface::abi::HWDEP_MAX_WORDS) {
                self.transport.write_words(chunk)?;
            }
            self.queued_sweep_done = true;
        }
        if !self.countdown.writes_allowed() {
            // Queued profiles still fire the loopback tail and
            // the one-shot send during the startup countdown;
            // matrix and strip sends stay suppressed.
            if self.queued {
                self.flush_loopback_tail()?;
                self.flush_one_shot_tail()?;
            }
            return Ok(());
        }
        let current = self.extract();
        let previous = self.flushed.as_ref();
        let mut words: Vec<u32> = Vec::new();

        if self.queued {
            // The flush drains the queued cell table at entry.
            // A submit failure stops the drain and errors.
            let mode = self.queued_mode();
            let renumber = self.queued_renumber();
            let mut drain_failed = false;
            {
                let entries: Vec<(usize, i32)> = (0..HmCellQueue::SLOT_COUNT)
                    .filter_map(|slot| {
                        self.cell_queue
                            .queued_value(slot)
                            .map(|scaled| (slot, scaled))
                    })
                    .collect();
                let queue = &mut self.cell_queue;
                let transport = &mut self.transport;
                let bindings = &mut self.queued_bindings;
                queue.drain(&mut |slot| {
                    let scaled = entries
                        .iter()
                        .find(|(entry_slot, _)| *entry_slot == slot)
                        .map(|(_, scaled)| *scaled)
                        .unwrap_or(0);
                    let dest = (slot >> 9) & 0xff;
                    let playback = (slot >> 8) & 1 == 1;
                    let src = slot & 0xff;
                    let address = queued_address(playback, src, dest, mode, renumber);
                    let packed = queued_packed_value(scaled);
                    let Some((queue_slot, bind)) = bindings.bind(slot) else {
                        drain_failed = true;
                        return false;
                    };
                    let words = queued_device_words(queue_slot, address, packed, bind);
                    let pairs: Vec<(u16, u16)> = words
                        .iter()
                        .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                        .collect();
                    match transport.write_words(&pairs) {
                        Ok(()) => true,
                        Err(_) => {
                            if bind {
                                bindings.unbind(slot);
                            }
                            drain_failed = true;
                            false
                        }
                    }
                });
            }
            if drain_failed {
                return Err(Error::Io(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "queue drain failed",
                )));
            }
        }

        let input_count = self.inner.inputs().len();
        if !self.queued {
            if let (Some(params), Some(layout)) = (
                input_strip_params(self.decoder, self.product, self.firmware),
                input_layout(self.decoder),
            ) {
            let dirty = changed_rows(
                &current.inputs,
                previous.map(|state| state.inputs.as_slice()),
            );
            words.extend(strip_words(
                params,
                layout,
                &self.descriptors.input,
                &dirty,
                false,
                &[],
            ));
            }
        }

        if let Some((plane, destinations)) =
            playback_submit_params(self.decoder, self.product)
        {
            for (index, values) in current.playback_fx.iter().enumerate() {
                let unchanged = previous.is_some_and(|state| {
                    state.playback_fx.get(index) == Some(values)
                });
                if !unchanged {
                    for (destination, value) in destinations.iter().zip(values.iter()) {
                        if let Some(word) =
                            playback_submit_word(index, plane, *destination, *value)
                        {
                            words.push(word);
                        }
                    }
                }
            }
        }

        if let Some(form) = matrix_ring_form(self.decoder, self.product) {
            let previous_matrix = previous.map(|state| state.matrix.as_slice());
            for cell in &current.matrix {
                let unchanged = previous_matrix.is_some_and(|cells| {
                    cells.iter().any(|old| {
                        old.source == cell.source
                            && old.destination == cell.destination
                            && old.level_db == cell.level_db
                            && old.pan == cell.pan
                    })
                });
                if !unchanged {
                    let entry =
                        matrix_ring_entry(cell.source, cell.destination, cell.level_db, cell.pan);
                    words.extend(matrix_ring_words(&form, &entry));
                }
            }
        } else if ufxp_matrix_present(self.decoder) {
            let previous_matrix = previous.map(|state| state.matrix.as_slice());
            for cell in &current.matrix {
                let old = previous_matrix.and_then(|cells| {
                    cells.iter().find(|old| {
                        old.source == cell.source && old.destination == cell.destination
                    })
                });
                let cached_level = old.map(|old| {
                    round_half_away(old.level_db.clamp(-65.0, 6.0) * 10.0).clamp(-4096, 4095)
                });
                let cached_pan = old.map_or(0x7f, |old| round_half_away(old.pan * 100.0));
                words.extend(ufxp_matrix_words(
                    cell.source,
                    cell.destination,
                    cell.level_db,
                    cell.pan,
                    cached_level,
                    cached_pan,
                ));
            }
        } else if self.decoder == DumpDecoder::UcxUfx {
            // UcxUfx products 4 and `0x0a` send matrix cells in
            // the tenths-record plus coefficient form. The host
            // caches the scaled coefficient and an unchanged
            // level sends nothing, so a pan-only change sends
            // nothing.
            let previous_matrix = previous.map(|state| state.matrix.as_slice());
            for cell in &current.matrix {
                let old = previous_matrix.and_then(|cells| {
                    cells.iter().find(|old| {
                        old.source == cell.source && old.destination == cell.destination
                    })
                });
                if old.map(|old| old.level_db) == Some(cell.level_db) {
                    continue;
                }
                let linked = self
                    .inner
                    .settings()
                    .output_link
                    .get(cell.destination / 2)
                    .copied()
                    .unwrap_or(true);
                words.extend(ucxufx_matrix_words(
                    input_count,
                    cell.source,
                    cell.destination,
                    cell.level_db,
                    cell.pan,
                    linked,
                ));
            }
        } else if self.queued {
            // Queued profiles send matrix levels through the
            // queued cell law. Queued sends carry the level
            // only: the pan of a queued cell produces no device
            // write (DIGIFACE-USB section 6). A level-0 write
            // removes the queued entry and sends the zero word
            // directly.
            let mode = self.queued_mode();
            let renumber = self.queued_renumber();
            let previous_matrix = previous.map(|state| state.matrix.as_slice());
            for cell in &current.matrix {
                let old = previous_matrix.and_then(|cells| {
                    cells.iter().find(|old| {
                        old.source == cell.source && old.destination == cell.destination
                    })
                });
                if old.map(|old| old.level_db) == Some(cell.level_db) {
                    continue;
                }
                let (playback, source) = if cell.source >= input_count {
                    (true, cell.source - input_count)
                } else {
                    (false, cell.source)
                };
                let linear = if cell.level_db <= -65.0 {
                    0.0
                } else {
                    10f32.powf(cell.level_db / 20.0)
                };
                let address = queued_address(playback, source, cell.destination, mode, renumber);
                let address_slot = HmCellQueue::slot_index(playback, source, cell.destination);
                let mut submit_failed = false;
                {
                    let queue = &mut self.cell_queue;
                    let transport = &mut self.transport;
                    let bindings = &mut self.queued_bindings;
                    let accepted = queue.enqueue(playback, source, cell.destination, linear, &mut |slot, scaled, _| {
                        let packed = queued_packed_value(scaled);
                        let Some((queue_slot, bind)) = bindings.bind(slot) else {
                            submit_failed = true;
                            return false;
                        };
                        let words = queued_device_words(queue_slot, address, packed, bind);
                        let pairs: Vec<(u16, u16)> = words
                            .iter()
                            .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                            .collect();
                        match transport.write_words(&pairs) {
                            Ok(()) => true,
                            Err(_) => {
                                if bind {
                                    bindings.unbind(slot);
                                }
                                submit_failed = true;
                                false
                            }
                        }
                    });
                    if !accepted && linear != 0.0 {
                        submit_failed = true;
                    }
                }
                if submit_failed {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "queued cell submit failed",
                    )));
                }
                if linear == 0.0 {
                    // A level-0 write unbinds the cell and sends
                    // the zero value word for its queue slot.
                    if let Some(queue_slot) = self.queued_bindings.unbind(address_slot) {
                        let words = queued_device_words(queue_slot, address, 0, false);
                        let pairs: Vec<(u16, u16)> = words
                            .iter()
                            .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                            .collect();
                        self.transport.write_words(&pairs)?;
                    }
                }
            }
            // Hm FX sends submit through the queued cell law to
            // the FX destination bases, on change only.
            if self.decoder == DumpDecoder::Hm {
                let previous_fx: Vec<FxSend> =
                    previous.map(|state| state.fx_sends.clone()).unwrap_or_default();
                let fx_to_send: Vec<FxSend> = current
                    .fx_sends
                    .iter()
                    .filter(|send| {
                        !previous_fx.iter().any(|old| {
                            old.playback == send.playback
                                && old.source == send.source
                                && old.destination == send.destination
                                && old.values == send.values
                        })
                    })
                    .copied()
                    .collect();
                for send in &fx_to_send {
                    for (offset, value) in send.values.iter().enumerate() {
                        Self::submit_queued_fx(
                            &mut self.queued_bindings,
                            &mut self.transport,
                            send.playback,
                            send.source,
                            send.destination + offset,
                            *value,
                            mode,
                            renumber,
                        )?;
                    }
                }
            }
            // Output levels send through the EP0 output-level
            // law: the packed linear volume, zero while muted,
            // renumbered output index. Indexes below 6 send
            // nothing while the transport gate word reads zero.
            self.queued_output_levels
                .resize(self.inner.outputs().len(), (f32::NAN, false));
            for index in 0..self.inner.outputs().len() {
                let (volume, mute) = {
                    let output = &self.inner.outputs()[index];
                    (output.volume, output.mute)
                };
                if self.queued_output_levels[index] == (volume, mute) {
                    continue;
                }
                if !queued_output_level_suppressed(index) {
                    let scaled = if mute {
                        0
                    } else {
                        round_half_away(volume * 32768.0)
                    };
                    let packed = queued_packed_value(scaled) as u16;
                    let dest = queued_pan_index(index as u32, mode, renumber);
                    if !self.transport.send_output_level(dest, packed) {
                        return Err(Error::Io(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "queued output level send failed",
                        )));
                    }
                }
                self.queued_output_levels[index] = (volume, mute);
            }
        }

        let mut program_keys_candidate: Option<u32> = None;
        let mut watchdog_fired = false;
        if !self.queued {
        if let (Some(params), Some(layout)) = (
            output_strip_params(
                self.decoder,
                self.product,
                self.firmware,
                self.capability_0x1000,
            ),
            output_layout(self.decoder, input_count),
        ) {
            let dirty = changed_rows(
                &current.outputs,
                previous.map(|state| state.outputs.as_slice()),
            );
            let force_off: Vec<bool> = (0..self.inner.outputs().len())
                .map(|index| {
                    self.inner
                        .settings()
                        .output_link
                        .get(index / 2)
                        .copied()
                        .unwrap_or(true)
                })
                .collect();
            words.extend(strip_words(
                params,
                layout,
                &self.descriptors.output,
                &dirty,
                true,
                &force_off,
            ));
            let form = params.form;
            for (index, triple) in current.triples.iter().enumerate() {
                let unchanged = previous.is_some_and(|state| {
                    state.triples.get(index) == Some(triple)
                });
                if !unchanged {
                    words.extend(output_triple_words(
                        layout,
                        form,
                        index,
                        triple.level_db,
                        triple.pan,
                        triple.muted,
                        triple.linked,
                    ));
                }
            }
        }

        let dsp_enabled = !self.descriptors.output_dsp.is_empty();
        if let Some(params) = output_dsp_params(
            self.decoder,
            self.product,
            self.firmware,
            dsp_enabled,
        ) {
            let dirty = changed_rows(
                &current.output_dsp,
                previous.map(|state| state.output_dsp.as_slice()),
            );
            words.extend(output_dsp_words(params, &self.descriptors.output_dsp, &dirty));
        }

        if let Some(params) = settings_params(self.decoder, self.product, self.firmware) {
            let dirty = changed_flat(
                &current.settings,
                previous.map(|state| state.settings.as_slice()),
            );
            words.extend(settings_words(params, &self.descriptors.settings, &dirty));
        }

        if let Some(base) = selector_base(self.decoder, self.product, self.firmware) {
            let sent = current.selector.unwrap_or(0.0);
            let previous_sent = previous.and_then(|state| state.selector);
            if previous_sent != Some(sent) {
                // `selector_word` applies the Speaker-B gate law to
                // the raw Main/Main B cells; the extracted selector
                // is already the sent value, so gate with itself as
                // both inputs at gate 1.0 when Main B was selected
                // is wrong in general. Recompute from settings.
                let settings = self.inner.settings();
                let main = match settings.main_out {
                    Some(pair) => pair as f32 * 4.0,
                    None => -2.0,
                };
                let main_b = match settings.main_b_out {
                    Some(pair) => pair as f32 * 4.0,
                    None => -2.0,
                };
                let gate = if settings.speaker_b { 1.0 } else { 0.0 };
                words.push(selector_word(base, main, main_b, gate));
                if self.decoder == DumpDecoder::UfxP {
                    let sel = selector_sent(main, main_b, gate);
                    let sel_int = sel as i32;
                    let outputs = self.inner.outputs().len() as i32;
                    if sel > -0.5 && sel_int >= 0 && sel_int < outputs {
                        words.push(field18_word(sel_int, sel_int));
                    } else {
                        words.push(0x3e00_ffff);
                    }
                }
            }
        }

        for (index, name) in current.input_names.iter().enumerate() {
            let unchanged = previous.is_some_and(|state| {
                state.input_names.get(index) == Some(name)
            });
            if !unchanged {
                if let Some(tail_words) = name_tail_words_for(
                    self.decoder,
                    self.product,
                    self.capability_0x1000,
                    index,
                    input_count,
                    false,
                    name,
                ) {
                    words.extend(tail_words);
                }
            }
        }
        for (index, name) in current.output_names.iter().enumerate() {
            let unchanged = previous.is_some_and(|state| {
                state.output_names.get(index) == Some(name)
            });
            if !unchanged {
                if let Some(tail_words) = name_tail_words_for(
                    self.decoder,
                    self.product,
                    self.capability_0x1000,
                    index,
                    input_count,
                    true,
                    name,
                ) {
                    words.extend(tail_words);
                }
            }
        }

        if let Some(heartbeat) = self.tail.take_heartbeat_word() {
            words.push(heartbeat);
        }
        watchdog_fired = self.tail.tick_watchdog();
        // The ProgramKeys packed word: firmware below `0x35`
        // walks the device bank and keeps the low byte; firmware
        // `0x35` and above walks the PC bank at full width. The
        // shadow advances only after the words send below.
        let packed = if self.firmware < 0x35 {
            self.program_keys.packed_word(&self.inner, 1, 6) & 0xff
        } else {
            self.program_keys.packed_word(&self.inner, 2, 15) & 0xffff
        };
        if let Some(word) = self.tail.program_keys_word(packed) {
            words.push(word);
            program_keys_candidate = Some(packed);
        }
        if self.decoder == DumpDecoder::UfxP {
            if let Some((year, month, day, hour, minute, second)) = local_time_now() {
                if let Some([time_word, date_word]) =
                    self.tail.take_clock_words(year, month, day, hour, minute, second)
                {
                    words.push(time_word);
                    words.push(date_word);
                }
            }
        }
        }

        if !words.is_empty() {
            let mut pairs: Vec<(u16, u16)> = words
                .iter()
                .map(|word| ((word >> 16) as u16, (word & 0xffff) as u16))
                .collect();
            for chunk in pairs.chunks_mut(crate::fireface::abi::HWDEP_MAX_WORDS) {
                self.transport.write_words(chunk)?;
            }
        }
        if let Some(packed) = program_keys_candidate {
            self.tail.store_program_keys_shadow(packed);
        }
        if watchdog_fired {
            self.tail.invalidate_program_keys_shadow();
        }
        self.flush_loopback_tail()?;
        self.flush_one_shot_tail()?;
        self.flushed = Some(current);
        Ok(())
    }

}

macro_rules! delegate_flush {
    ($self:ident, $call:expr) => {{
        $call?;
        $self.flush_cells()?;
        Ok(())
    }};
}

/// The digital inputs of one packed product, as
/// (input, lock bit) pairs in register `0x11` status-word order:
/// lock bit *i* pairs with sync bit *i*+4 and the rate index at
/// bits 12+4*i. Only the Fireface USB settings-path products have
/// a decoded layout: UFX and Fireface 802 (Word clock, AES,
/// ADAT 1, ADAT 2), UCX II (Word clock, S/PDIF coax, AES,
/// Optical), UC II (Word clock, S/PDIF coax, Optical; its AES
/// bit carries no dialog row) and Babyface Pro FX (Optical on
/// bit 3). Every other packed product reports nothing.
/// Laws: FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC section 7.
fn packed_sync_inputs(product: u32) -> Option<&'static [(crate::device::SyncInput, u32)]> {
    use crate::device::SyncInput::*;
    match product {
        0x04 | 0x0a => Some(&[(WordClock, 0), (Aes, 1), (Adat1, 2), (Adat2, 3)]),
        0x25 => Some(&[
            (WordClock, 0),
            (SpdifCoax, 1),
            (Aes, 2),
            (Optical, 3),
        ]),
        0x24 => Some(&[(WordClock, 0), (SpdifCoax, 1), (Optical, 3)]),
        0x2b => Some(&[(Optical, 3)]),
        _ => None,
    }
}

impl<T: PackedTransport> RmeDevice for PackedFireface<T> {
    fn model_name(&self) -> &str {
        &self.model_name
    }

    fn canonical_model(&self) -> &str {
        &self.model_name
    }

    fn serial_number(&self) -> Option<&str> {
        if self.serial.is_empty() {
            None
        } else {
            Some(&self.serial)
        }
    }

    fn firmware_version(&self) -> Option<u32> {
        Some(u32::from(self.firmware))
    }

    fn hardware_revision(&self) -> Option<u32> {
        self.hw_revision
    }

    fn profile_id(&self) -> Option<ProfileId> {
        Some(self.profile.id)
    }

    fn capabilities(&self) -> crate::capabilities::DeviceCapabilities {
        let mut caps = self.inner.capabilities();
        // The Fireface 802 FS law is per unit: an FS unit carries
        // the dual-optical selectors and the register `0x17` bit 2
        // termination position. A non-FS 802 keeps the profile
        // surface (microphone power on register `0x17` bits 0-1).
        if self.is_802_fs() {
            caps.optical_out_fs = true;
            caps.word_clock_termination = true;
        }
        // The standalone-MIDI gate word `0x3d43` stands on the
        // Fireface 802 (product `0x0a`) only.
        caps.standalone_midi = self.product == 0x0a;
        caps
    }

    fn is_connected(&self) -> bool {
        self.transport.is_connected()
    }

    fn output_pair_count(&self) -> usize {
        self.inner.output_pair_count()
    }

    fn open() -> Result<Self, Error>
    where
        Self: Sized,
    {
        Err(Error::DeviceNotFound {
            model: "packed (open by profile)".into(),
        })
    }

    fn inputs(&self) -> &[InputChannel] {
        self.inner.inputs()
    }

    fn inputs_mut(&mut self) -> &mut [InputChannel] {
        self.inner.inputs_mut()
    }

    fn playbacks(&self) -> &[PlaybackChannel] {
        self.inner.playbacks()
    }

    fn playbacks_mut(&mut self) -> &mut [PlaybackChannel] {
        self.inner.playbacks_mut()
    }

    fn outputs(&self) -> &[OutputChannel] {
        self.inner.outputs()
    }

    fn outputs_mut(&mut self) -> &mut [OutputChannel] {
        self.inner.outputs_mut()
    }

    fn settings(&self) -> &DeviceSettings {
        self.inner.settings()
    }

    fn settings_mut(&mut self) -> &mut DeviceSettings {
        self.inner.settings_mut()
    }

    fn set_program_keys(&mut self, config: &crate::program_keys::ProgramKeysConfig) {
        self.program_keys.apply_config(config);
    }

    fn apply_host_key(&mut self, row: usize) {
        let mut keys = std::mem::take(&mut self.program_keys);
        keys.apply_host_key(&mut self.inner, row);
        self.program_keys = keys;
    }

    fn set_volume(
        &mut self,
        channel: ChannelId,
        output: usize,
        volume: f32,
    ) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_volume(channel, output, volume))
    }

    fn volume(&self, channel: ChannelId, output: usize) -> Result<f32, Error> {
        self.inner.volume(channel, output)
    }

    fn set_loopback(&mut self, out: usize, on: bool) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_loopback(out, on))
    }

    fn set_pan(&mut self, channel: ChannelId, output: usize, pan: i8) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_pan(channel, output, pan))
    }

    fn pan(&self, channel: ChannelId, output: usize) -> Result<i8, Error> {
        self.inner.pan(channel, output)
    }

    fn set_dynamics(
        &mut self,
        channel: ChannelId,
        dynamics: &crate::channel::Dynamics,
    ) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_dynamics(channel, dynamics))
    }

    fn set_room_eq(
        &mut self,
        idx: usize,
        room: &crate::channel::RoomEq,
    ) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_room_eq(idx, room))
    }

    fn set_mute(&mut self, channel: ChannelId, mute: bool) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_mute(channel, mute))
    }

    fn mute(&self, channel: ChannelId) -> Result<bool, Error> {
        self.inner.mute(channel)
    }

    fn set_solo(&mut self, channel: ChannelId, solo: bool) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_solo(channel, solo))
    }

    fn solo(&self, channel: ChannelId) -> Result<bool, Error> {
        self.inner.solo(channel)
    }

    fn set_phantom(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.product == 0x1d {
            // The MADIface Pro phantom bits ride EP0 register
            // `0x12` field-scoped; the model adopts the value
            // only on a confirmed send.
            let Some(pair) = madiface_pro_phantom_ep0(idx, on) else {
                return Err(Error::InvalidChannel(format!(
                    "Input {idx} has no phantom power on the MADIface Pro"
                )));
            };
            self.send_settings_field(
                MADIFACE_PRO_SWITCH_REQUEST,
                Some(pair),
                "MADIface Pro phantom",
            )?;
            self.inner.set_phantom(idx, on)?;
            return self.flush_cells();
        }
        delegate_flush!(self, self.inner.set_phantom(idx, on))
    }

    fn set_pad(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.product == 0x1d {
            // The MADIface Pro pad bits ride EP0 register `0x12`
            // field-scoped; the model adopts the value only on a
            // confirmed send.
            let Some(pair) = madiface_pro_pad_ep0(idx, on) else {
                return Err(Error::InvalidChannel(format!(
                    "Input {idx} has no pad switch on the MADIface Pro"
                )));
            };
            self.send_settings_field(
                MADIFACE_PRO_SWITCH_REQUEST,
                Some(pair),
                "MADIface Pro pad",
            )?;
            self.inner.set_pad(idx, on)?;
            return self.flush_cells();
        }
        delegate_flush!(self, self.inner.set_pad(idx, on))
    }

    fn set_instrument(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        if self.product == 0x1d {
            // The MADIface Pro instrument bits ride EP0 register
            // `0x12` field-scoped (input 2 on bit 3, input 3 on
            // bit 2); the model adopts the value only on a
            // confirmed send.
            let Some(pair) = madiface_pro_instrument_ep0(idx, on) else {
                return Err(Error::InvalidChannel(format!(
                    "Input {idx} has no instrument switch on the MADIface Pro"
                )));
            };
            self.send_settings_field(
                MADIFACE_PRO_SWITCH_REQUEST,
                Some(pair),
                "MADIface Pro instrument",
            )?;
            self.inner.set_instrument(idx, on)?;
            return self.flush_cells();
        }
        Err(Error::InvalidChannel(
            "Instrument switch is not supported on this backend".into(),
        ))
    }

    fn set_gain(&mut self, idx: usize, gain: u32) -> Result<(), Error> {
        if self.product == 0x1d {
            // The queued flush carries no strip sends; the
            // MADIface Pro gain rides its EP0 send directly.
            self.inner.set_gain(idx, gain)?;
            if idx < 4 {
                if self.sent_gains.len() <= idx {
                    self.sent_gains.resize(idx + 1, None);
                }
                if self.sent_gains[idx] != Some(gain) {
                    if !self.transport.send_gain(idx as u32, gain) {
                        return Err(Error::Io(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "MADIface Pro gain send failed",
                        )));
                    }
                    self.sent_gains[idx] = Some(gain);
                }
            }
            return self.flush_cells();
        }
        delegate_flush!(self, self.inner.set_gain(idx, gain))
    }

    fn set_pitch(&mut self, pitch_percent: f32) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_pitch(pitch_percent))
    }

    fn set_sensitivity(&mut self, idx: usize, sensitivity: crate::channel::Sensitivity) -> Result<(), Error> {
        delegate_flush!(self, self.inner.set_sensitivity(idx, sensitivity))
    }

    // Talkback receive and No Trim are host-owned storage on the
    // inner model (no packed register): delegate without a flush.
    fn set_talkback_receive(&mut self, output: usize, on: bool) -> Result<(), Error> {
        self.inner.set_talkback_receive(output, on)
    }

    fn set_no_trim(&mut self, idx: usize, on: bool) -> Result<(), Error> {
        self.inner.set_no_trim(idx, on)
    }

    fn input_level_options(&self, idx: usize) -> Vec<(&'static str, u16)> {
        // A product-specific two-item list stands on its decoded
        // channels; the template list stands only where the inner
        // model carries a Level control for the input. Everywhere
        // else no picker stands.
        let options = packed_input_level_range(self.product, idx);
        let template = std::ptr::eq(options, &INPUT_LEVEL_TEMPLATE);
        let has_level = self
            .inner
            .inputs()
            .get(idx)
            .is_some_and(|input| input.level.is_some());
        if template && !has_level {
            return Vec::new();
        }
        options.to_vec()
    }

    fn set_ref_level(&mut self, idx: usize, raw: u16) -> Result<(), Error> {
        // The picker and the setter read the one packed law: a
        // code outside the channel's offered list is refused, so
        // no offered name can fail to write. Field 4 flushes from
        // the inner model's raw reference level.
        let options = packed_input_level_range(self.product, idx);
        let template = std::ptr::eq(options, &INPUT_LEVEL_TEMPLATE);
        let has_level = self
            .inner
            .inputs()
            .get(idx)
            .is_some_and(|input| input.level.is_some());
        if template && !has_level {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no Level Range on this device"
            )));
        }
        if !options.iter().any(|(_, code)| *code == raw) {
            return Err(Error::InvalidChannel(format!(
                "Input {idx} has no Level Range code {raw} on this device"
            )));
        }
        let input = self
            .inner
            .inputs_mut()
            .get_mut(idx)
            .ok_or_else(|| Error::InvalidChannel(format!("Input {idx}")))?;
        input.ref_level = raw;
        input.level = crate::channel::InputLevel::from_code(raw);
        self.flush_cells()
    }

    fn set_input_level(&mut self, idx: usize, level: crate::channel::InputLevel) -> Result<(), Error> {
        self.set_ref_level(idx, level.code())
    }

    fn sample_rates(&self) -> &'static [u32] {
        // Digiface AVB: the network clock domain offers six rates
        // (DIGIFACE-AVB-PROTOCOL-SPEC section 7); every other
        // packed product shares the nine device rates.
        if self.product == 0x1e {
            &[44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
        } else {
            &crate::pw_clock::DEVICE_SAMPLE_RATES
        }
    }

    fn set_clock_source(&mut self, source: &str) -> Result<(), Error> {
        // The profile owns the offered names; the packed law owns
        // their encoding. Products a decoded settings law covers
        // send the clock field on EP0 (see `packed_clock_ep0`); the
        // model adopts the source only on a confirmed send. Every
        // other packed product refuses a change: accepting it
        // would report a write that never lands. The GUI gates the
        // picker on `clock_writable` for the same reason.
        let settings = self.inner.settings();
        if source == settings.clock_source {
            return Ok(());
        }
        if !settings.clock_sources.iter().any(|s| s == source) {
            return Err(Error::InvalidChannel(format!(
                "Unknown clock source: {source}"
            )));
        }
        let Some((value, mask)) = packed_clock_ep0(self.product, source) else {
            return Err(Error::InvalidChannel(format!(
                "clock source writes are not decoded for this backend: {source}"
            )));
        };
        if !self.transport.send_clock(value, mask) {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "packed clock send failed",
            )));
        }
        self.inner.settings_mut().clock_source = source.to_string();
        Ok(())
    }

    fn set_optical_out_format(&mut self, spdif: bool) -> Result<(), Error> {
        // On an FS unit the binary form names the Optical 2
        // selection: SPDIF (field 2) or ADAT (field 0).
        if self.is_802_fs() {
            return self.set_optical2_format(if spdif { 2 } else { 0 });
        }
        if self.inner.settings().optical_out_spdif == spdif {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_CLOCK_REQUEST,
            packed_optical_out_ep0(self.product, spdif),
            "Optical Out format",
        )?;
        self.inner.settings_mut().optical_out_spdif = spdif;
        Ok(())
    }

    fn set_optical1_format(&mut self, spdif: bool) -> Result<(), Error> {
        if self.inner.settings().optical1_spdif == spdif {
            return Ok(());
        }
        let Some((reg, value, mask)) =
            packed_optical1_ep0(self.product, self.is_802_fs(), spdif)
        else {
            return Err(Error::InvalidChannel(
                "Optical 1 output format is not supported on this backend".into(),
            ));
        };
        self.send_settings_field(reg, Some((value, mask)), "Optical 1 output format")?;
        self.inner.settings_mut().optical1_spdif = spdif;
        Ok(())
    }

    fn set_optical2_format(&mut self, format: u16) -> Result<(), Error> {
        if self.inner.settings().optical2_format == format {
            return Ok(());
        }
        let Some(sends) = packed_optical2_ep0(self.product, self.is_802_fs(), format) else {
            return Err(Error::InvalidChannel(
                "Optical 2 output format is not supported on this backend".into(),
            ));
        };
        for (reg, value, mask) in sends {
            self.send_settings_field(reg, Some((value, mask)), "Optical 2 output format")?;
        }
        let settings = self.inner.settings_mut();
        settings.optical2_format = format;
        // Register `0x10` bit 10 stands for the AES value on an FS
        // unit; keep the shared mirror in step.
        settings.optical_out_spdif = format == 1;
        Ok(())
    }

    fn set_spdif_professional(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().spdif_professional == on {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_CLOCK_REQUEST,
            packed_spdif_professional_ep0(self.product, on),
            "S/PDIF format",
        )?;
        self.inner.settings_mut().spdif_professional = on;
        Ok(())
    }

    fn input_sync_status(&self) -> Vec<crate::device::InputSyncState> {
        match (packed_sync_inputs(self.product), self.sync_word) {
            (Some(inputs), Some((_, word))) => crate::device::decode_status_inputs(word, inputs),
            _ => Vec::new(),
        }
    }

    fn set_eq_for_record(&mut self, on: bool) -> Result<(), Error> {
        // Babyface Pro FX carries EQ for Record inverted on bit 6
        // of register `0x10`; the UFX, Fireface 802, UC II and UCX II
        // carry it inverted on bit 8. Every other packed product
        // keeps the trait default (no decoded packed EQ-for-Record
        // send).
        if packed_eq_for_record_ep0(self.product, on).is_none() {
            return Err(Error::InvalidChannel(
                "EQ + D for record is not supported on this backend".into(),
            ));
        }
        if self.inner.settings().eq_for_record == on {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_CLOCK_REQUEST,
            packed_eq_for_record_ep0(self.product, on),
            "EQ for record",
        )?;
        self.inner.settings_mut().eq_for_record = on;
        Ok(())
    }

    fn set_word_clock_single_speed(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().word_clock_single_speed == on {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_CLOCK_REQUEST,
            packed_word_clock_single_speed_ep0(self.product, on),
            "single-speed word clock",
        )?;
        self.inner.settings_mut().word_clock_single_speed = on;
        Ok(())
    }

    fn set_word_clock_termination(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().word_clock_termination == on {
            return Ok(());
        }
        // On an FS unit the termination stands on register `0x17`
        // bit 2; every other packed product keeps its own law.
        let pair = packed_fs_word_clock_termination_ep0(self.product, self.is_802_fs(), on)
            .or_else(|| packed_word_clock_termination_ep0(self.product, on));
        let Some((reg, value, mask)) = pair else {
            return Err(Error::InvalidChannel(
                "word clock termination writes are not decoded for this backend".into(),
            ));
        };
        self.send_settings_field(reg, Some((value, mask)), "word clock termination")?;
        self.inner.settings_mut().word_clock_termination = on;
        Ok(())
    }

    fn set_standalone_midi(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().standalone_midi == on {
            return Ok(());
        }
        if self.product != 0x0a {
            return Err(Error::InvalidChannel(
                "standalone MIDI writes are not decoded for this backend".into(),
            ));
        }
        self.transport.write_words(&[(0x3d43, u16::from(on))])?;
        self.inner.settings_mut().standalone_midi = on;
        Ok(())
    }

    fn set_input_source(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().input_source_adat2 == on {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_CLOCK_REQUEST,
            packed_input_source_ep0(self.product, on),
            "input source",
        )?;
        self.inner.settings_mut().input_source_adat2 = on;
        Ok(())
    }

    fn set_word_clock_output(&mut self, on: bool) -> Result<(), Error> {
        if self.inner.settings().word_clock_output == on {
            return Ok(());
        }
        let Some((reg, value, mask)) = packed_word_clock_output_ep0(self.product, on) else {
            return Err(Error::InvalidChannel(
                "word clock output writes are not decoded for this backend".into(),
            ));
        };
        self.send_settings_field(reg, Some((value, mask)), "word clock output")?;
        self.inner.settings_mut().word_clock_output = on;
        Ok(())
    }

    fn set_line_in_ref(&mut self, code: u16) -> Result<(), Error> {
        if self.inner.settings().line_in_ref == code {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_REF_REQUEST,
            packed_line_in_ref_ep0(self.product, code),
            "line-input reference",
        )?;
        self.inner.settings_mut().line_in_ref = code;
        Ok(())
    }

    fn set_line_out_ref(&mut self, code: u16) -> Result<(), Error> {
        if self.inner.settings().line_out_ref == code {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_REF_REQUEST,
            packed_line_out_ref_ep0(self.product, code),
            "line-output reference",
        )?;
        self.inner.settings_mut().line_out_ref = code;
        Ok(())
    }

    fn set_phones_ref(&mut self, code: u16) -> Result<(), Error> {
        if self.inner.settings().phones_ref == code {
            return Ok(());
        }
        self.send_settings_field(
            PACKED_REF_REQUEST,
            packed_phones_ref_ep0(self.product, code),
            "phones reference",
        )?;
        self.inner.settings_mut().phones_ref = code;
        Ok(())
    }

    fn set_matrix_cell(
        &mut self,
        channel: ChannelId,
        block: usize,
        gain: f32,
    ) -> Result<(), Error> {
        self.inner.set_matrix_cell(channel, block, gain)?;
        // Carry the per-block gain into the pair model the flush
        // laws send: the block's pair and side select the even or
        // odd destination slot of the source strip.
        let pair = self
            .profile
            .output_order()
            .get(block / 2)
            .copied()
            .unwrap_or(block / 2);
        let side = block % 2;
        let gain = gain.clamp(0.0, 2.0);
        match channel {
            ChannelId::Input(index) => {
                if let Some(input) = self.inner.inputs_mut().get_mut(index) {
                    if side == 0 {
                        if let Some(volume) = input.volumes.get_mut(pair) {
                            *volume = gain;
                        }
                    } else {
                        if input.odd_volumes.len() <= pair {
                            input.odd_volumes.resize(pair + 1, None);
                        }
                        input.odd_volumes[pair] = Some(gain);
                    }
                }
            }
            ChannelId::Playback(index) => {
                if let Some(playback) = self.inner.playbacks_mut().get_mut(index) {
                    if side == 0 {
                        if let Some(volume) = playback.volumes.get_mut(pair) {
                            *volume = gain;
                        }
                    } else {
                        if playback.odd_volumes.len() <= pair {
                            playback.odd_volumes.resize(pair + 1, None);
                        }
                        playback.odd_volumes[pair] = Some(gain);
                    }
                }
            }
            ChannelId::Output(_) => {}
        }
        self.flush_cells()
    }

    fn set_reverb(&mut self, reverb: &Reverb) -> Result<(), Error> {
        if self.inner.settings().reverb.is_none() {
            return Err(Error::InvalidChannel(
                "Reverb is not supported on this backend".into(),
            ));
        }
        self.inner.settings_mut().reverb = Some(reverb.clone());
        self.flush_cells()
    }

    fn set_echo(&mut self, echo: &Echo) -> Result<(), Error> {
        if self.inner.settings().echo.is_none() {
            return Err(Error::InvalidChannel(
                "Echo is not supported on this backend".into(),
            ));
        }
        self.inner.settings_mut().echo = Some(echo.clone());
        self.flush_cells()
    }

    fn capture_scene(&self) -> crate::scene::Scene {
        self.inner.capture_scene()
    }

    fn apply_scene(&mut self, scene: &crate::scene::Scene) -> Result<(), Error> {
        let device_clock = self.inner.settings().clock_source.clone();
        let device_settings = (
            self.inner.settings().optical_out_spdif,
            self.inner.settings().spdif_professional,
            self.inner.settings().word_clock_single_speed,
            self.inner.settings().word_clock_termination,
            self.inner.settings().line_in_ref,
            self.inner.settings().line_out_ref,
            self.inner.settings().phones_ref,
            self.inner.settings().input_source_adat2,
            self.inner.settings().word_clock_output,
            self.inner.settings().eq_for_record,
            self.inner.settings().optical1_spdif,
            self.inner.settings().optical2_format,
            self.inner.settings().standalone_midi,
        );
        // The MADIface Pro switch states before the scene: phantom
        // on inputs 0/1, pad on inputs 0/1, instrument on inputs
        // 2/3. The flush carries none of them.
        let device_switches = (
            self.inner.inputs().first().is_some_and(|i| i.phantom),
            self.inner.inputs().get(1).is_some_and(|i| i.phantom),
            self.inner.inputs().first().is_some_and(|i| i.pad),
            self.inner.inputs().get(1).is_some_and(|i| i.pad),
            self.inner.inputs().get(2).is_some_and(|i| i.instrument),
            self.inner.inputs().get(3).is_some_and(|i| i.instrument),
        );
        self.inner.apply_scene(scene)?;
        // A scene load writes the complete state: clear the
        // flushed snapshot so the flush sends every cell.
        self.flushed = None;
        self.flush_cells()?;
        // The flush carries no clock cell. On a product the Windows
        // settings law covers, a scene clock change sends the EP0
        // clock field; on every other packed product it cannot reach
        // the unit, so keep the device-reported source and report
        // the mismatch instead of claiming the scene applied.
        let wanted_now = self.inner.settings().clock_source.clone();
        if !wanted_now.is_empty()
            && wanted_now != device_clock
            && self
                .inner
                .settings()
                .clock_sources
                .iter()
                .any(|s| s == &wanted_now)
        {
            let wanted = wanted_now;
            match packed_clock_ep0(self.product, &wanted) {
                Some((value, mask)) if self.transport.send_clock(value, mask) => {}
                _ => {
                    self.inner.settings_mut().clock_source = device_clock;
                    return Err(Error::InvalidChannel(format!(
                        "clock source writes are not decoded for this backend: {wanted}"
                    )));
                }
            }
        }
        // The flush carries none of the settings-law fields either.
        // A scene change to one sends its EP0 field; a field with
        // no decoded law (or a failed send) keeps the
        // device-reported value and reports the mismatch, exactly
        // as the clock field above.
        let wanted_settings = (
            self.inner.settings().optical_out_spdif,
            self.inner.settings().spdif_professional,
            self.inner.settings().word_clock_single_speed,
            self.inner.settings().word_clock_termination,
            self.inner.settings().line_in_ref,
            self.inner.settings().line_out_ref,
            self.inner.settings().phones_ref,
            self.inner.settings().input_source_adat2,
            self.inner.settings().word_clock_output,
            self.inner.settings().eq_for_record,
            self.inner.settings().optical1_spdif,
            self.inner.settings().optical2_format,
            self.inner.settings().standalone_midi,
        );
        macro_rules! scene_field {
            ($reg:expr, $pair:expr, $what:expr, $wanted:expr, $device:expr, $revert:expr) => {
                if $wanted != $device {
                    if let Err(e) = self.send_settings_field($reg, $pair, $what) {
                        $revert(self.inner.settings_mut());
                        return Err(e);
                    }
                }
            };
        }
        // On an FS unit register `0x10` bit 10 stands for the AES
        // value of the Optical 2 selection; the FS blocks below
        // send both Optical 2 fields and keep the mirror in step.
        if !self.is_802_fs() {
            scene_field!(
                PACKED_CLOCK_REQUEST,
                packed_optical_out_ep0(self.product, wanted_settings.0),
                "Optical Out format",
                wanted_settings.0,
                device_settings.0,
                |s: &mut DeviceSettings| s.optical_out_spdif = device_settings.0
            );
        } else {
            if wanted_settings.11 != device_settings.11 {
                let sends = packed_optical2_ep0(self.product, true, wanted_settings.11);
                let result = match sends {
                    Some(sends) => {
                        let mut result = Ok(());
                        for (reg, value, mask) in sends {
                            result =
                                self.send_settings_field(reg, Some((value, mask)), "Optical 2 output format");
                            if result.is_err() {
                                break;
                            }
                        }
                        result
                    }
                    None => Err(Error::InvalidChannel(
                        "Optical 2 output format is not supported on this backend".into(),
                    )),
                };
                if let Err(e) = result {
                    let settings = self.inner.settings_mut();
                    settings.optical2_format = device_settings.11;
                    settings.optical_out_spdif = device_settings.0;
                    return Err(e);
                }
                self.inner.settings_mut().optical_out_spdif = wanted_settings.11 == 1;
            }
            if wanted_settings.10 != device_settings.10 {
                let pair = packed_optical1_ep0(self.product, true, wanted_settings.10);
                let result = match pair {
                    Some((reg, value, mask)) => self.send_settings_field(
                        reg,
                        Some((value, mask)),
                        "Optical 1 output format",
                    ),
                    None => Err(Error::InvalidChannel(
                        "Optical 1 output format is not supported on this backend".into(),
                    )),
                };
                if let Err(e) = result {
                    self.inner.settings_mut().optical1_spdif = device_settings.10;
                    return Err(e);
                }
            }
        }
        scene_field!(
            PACKED_CLOCK_REQUEST,
            packed_spdif_professional_ep0(self.product, wanted_settings.1),
            "S/PDIF format",
            wanted_settings.1,
            device_settings.1,
            |s: &mut DeviceSettings| s.spdif_professional = device_settings.1
        );
        // Bit 6 carries single-speed word clock on every packed
        // settings product except Babyface Pro FX (`0x2b`), where it
        // carries EQ for Record inverted. On the UFX, Fireface 802,
        // UC II and UCX II products EQ for Record stands on bit 8,
        // beside the single-speed field; the shared helper returns
        // no pair anywhere else, so the field sends only there.
        if self.product == 0x2b {
            scene_field!(
                PACKED_CLOCK_REQUEST,
                packed_eq_for_record_ep0(self.product, wanted_settings.9),
                "EQ for record",
                wanted_settings.9,
                device_settings.9,
                |s: &mut DeviceSettings| s.eq_for_record = device_settings.9
            );
        } else {
            scene_field!(
                PACKED_CLOCK_REQUEST,
                packed_word_clock_single_speed_ep0(self.product, wanted_settings.2),
                "single-speed word clock",
                wanted_settings.2,
                device_settings.2,
                |s: &mut DeviceSettings| s.word_clock_single_speed = device_settings.2
            );
            if packed_eq_for_record_ep0(self.product, wanted_settings.9).is_some() {
                scene_field!(
                    PACKED_CLOCK_REQUEST,
                    packed_eq_for_record_ep0(self.product, wanted_settings.9),
                    "EQ for record",
                    wanted_settings.9,
                    device_settings.9,
                    |s: &mut DeviceSettings| s.eq_for_record = device_settings.9
                );
            }
        }
        if wanted_settings.3 != device_settings.3 {
            let pair = packed_fs_word_clock_termination_ep0(
                self.product,
                self.is_802_fs(),
                wanted_settings.3,
            )
            .or_else(|| packed_word_clock_termination_ep0(self.product, wanted_settings.3));
            let result = match pair {
                Some((reg, value, mask)) => {
                    self.send_settings_field(reg, Some((value, mask)), "word clock termination")
                }
                None => Err(Error::InvalidChannel(
                    "word clock termination writes are not decoded for this backend".into(),
                )),
            };
            if let Err(e) = result {
                self.inner.settings_mut().word_clock_termination = device_settings.3;
                return Err(e);
            }
        }
        if wanted_settings.12 != device_settings.12 {
            let result = if self.product == 0x0a {
                self.transport
                    .write_words(&[(0x3d43, u16::from(wanted_settings.12))])
            } else {
                Err(Error::InvalidChannel(
                    "standalone MIDI writes are not decoded for this backend".into(),
                ))
            };
            if let Err(e) = result {
                self.inner.settings_mut().standalone_midi = device_settings.12;
                return Err(e);
            }
        }
        scene_field!(
            PACKED_REF_REQUEST,
            packed_line_in_ref_ep0(self.product, wanted_settings.4),
            "line-input reference",
            wanted_settings.4,
            device_settings.4,
            |s: &mut DeviceSettings| s.line_in_ref = device_settings.4
        );
        scene_field!(
            PACKED_REF_REQUEST,
            packed_line_out_ref_ep0(self.product, wanted_settings.5),
            "line-output reference",
            wanted_settings.5,
            device_settings.5,
            |s: &mut DeviceSettings| s.line_out_ref = device_settings.5
        );
        scene_field!(
            PACKED_REF_REQUEST,
            packed_phones_ref_ep0(self.product, wanted_settings.6),
            "phones reference",
            wanted_settings.6,
            device_settings.6,
            |s: &mut DeviceSettings| s.phones_ref = device_settings.6
        );
        scene_field!(
            PACKED_CLOCK_REQUEST,
            packed_input_source_ep0(self.product, wanted_settings.7),
            "input source",
            wanted_settings.7,
            device_settings.7,
            |s: &mut DeviceSettings| s.input_source_adat2 = device_settings.7
        );
        if wanted_settings.8 != device_settings.8 {
            let pair = packed_word_clock_output_ep0(self.product, wanted_settings.8);
            let result = match pair {
                Some((reg, value, mask)) => {
                    self.send_settings_field(reg, Some((value, mask)), "word clock output")
                }
                None => Err(Error::InvalidChannel(
                    "word clock output writes are not decoded for this backend".into(),
                )),
            };
            if let Err(e) = result {
                self.inner.settings_mut().word_clock_output = device_settings.8;
                return Err(e);
            }
        }
        // The MADIface Pro switches ride EP0 register `0x12`
        // field-scoped. A scene change to one sends its field; a
        // failed send keeps the device-reported value.
        if self.product == 0x1d {
            let wanted_switches = (
                self.inner.inputs().first().is_some_and(|i| i.phantom),
                self.inner.inputs().get(1).is_some_and(|i| i.phantom),
                self.inner.inputs().first().is_some_and(|i| i.pad),
                self.inner.inputs().get(1).is_some_and(|i| i.pad),
                self.inner.inputs().get(2).is_some_and(|i| i.instrument),
                self.inner.inputs().get(3).is_some_and(|i| i.instrument),
            );
            macro_rules! scene_switch {
                ($pair:expr, $what:expr, $wanted:expr, $device:expr, $revert:expr) => {
                    if $wanted != $device {
                        if let Err(e) = self.send_settings_field(
                            MADIFACE_PRO_SWITCH_REQUEST,
                            $pair,
                            $what,
                        ) {
                            $revert(self.inner.inputs_mut());
                            return Err(e);
                        }
                    }
                };
            }
            scene_switch!(
                madiface_pro_phantom_ep0(0, wanted_switches.0),
                "MADIface Pro phantom",
                wanted_switches.0,
                device_switches.0,
                |inputs: &mut [InputChannel]| inputs[0].phantom = device_switches.0
            );
            scene_switch!(
                madiface_pro_phantom_ep0(1, wanted_switches.1),
                "MADIface Pro phantom",
                wanted_switches.1,
                device_switches.1,
                |inputs: &mut [InputChannel]| inputs[1].phantom = device_switches.1
            );
            scene_switch!(
                madiface_pro_pad_ep0(0, wanted_switches.2),
                "MADIface Pro pad",
                wanted_switches.2,
                device_switches.2,
                |inputs: &mut [InputChannel]| inputs[0].pad = device_switches.2
            );
            scene_switch!(
                madiface_pro_pad_ep0(1, wanted_switches.3),
                "MADIface Pro pad",
                wanted_switches.3,
                device_switches.3,
                |inputs: &mut [InputChannel]| inputs[1].pad = device_switches.3
            );
            scene_switch!(
                madiface_pro_instrument_ep0(2, wanted_switches.4),
                "MADIface Pro instrument",
                wanted_switches.4,
                device_switches.4,
                |inputs: &mut [InputChannel]| inputs[2].instrument = device_switches.4
            );
            scene_switch!(
                madiface_pro_instrument_ep0(3, wanted_switches.5),
                "MADIface Pro instrument",
                wanted_switches.5,
                device_switches.5,
                |inputs: &mut [InputChannel]| inputs[3].instrument = device_switches.5
            );
        }
        Ok(())
    }

    fn poll_events(&mut self) -> Result<(), Error> {
        // One poll tick advances the startup countdown. The
        // reference host decrements the countdown word at the head
        // of every poll dispatch, before the received words apply.
        self.countdown.tick();
        self.inner.poll_events()?;
        // Refresh the register `0x11` status word behind the
        // digital-input sync report, at most once per second, on
        // the products whose status layout is decoded. The word
        // changes slowly; a failed read keeps the last word.
        if packed_sync_inputs(self.product).is_some() {
            let stale = self
                .sync_word
                .map_or(true, |(at, _)| at.elapsed() >= Duration::from_millis(1000));
            if stale {
                if let Some(word) = self.transport.read_status_word() {
                    self.sync_word = Some((std::time::Instant::now(), word));
                }
            }
        }
        if self.capture.as_ref().is_some_and(|capture| capture.pending) {
            self.drain_capture(Duration::ZERO)?;
            if self
                .capture
                .as_ref()
                .is_some_and(|capture| !capture.pending)
            {
                self.finish_capture();
            }
            return Ok(());
        }
        let mut batch = Vec::new();
        while let Some(word) = self.transport.read_word(Duration::ZERO)? {
            batch.push(word);
            if batch.len() >= 512 {
                break;
            }
        }
        if !batch.is_empty() {
            self.apply_live_words(&batch);
        }
        self.flush_cells()
    }

    fn begin_connect_capture(&mut self) -> Result<bool, Error> {
        if self.capture.is_some() {
            return Ok(false);
        }
        let Some(spec) = self.spec() else {
            return Ok(false);
        };
        self.transport
            .write_words(&[spec.request])?;
        self.capture = Some(CaptureState {
            stream: Vec::new(),
            words: HashMap::new(),
            pending: true,
            stable_batches: 0,
        });
        Ok(true)
    }

    fn connect_capture_pending(&self) -> bool {
        self.capture.as_ref().is_some_and(|capture| capture.pending)
    }

    fn connect_capture_words(&self) -> HashMap<u16, u16> {
        self.capture
            .as_ref()
            .map(|capture| capture.words.clone())
            .unwrap_or_default()
    }

    fn wait_for_connect_capture(&mut self) -> Result<(), Error> {
        self.drain_capture(Duration::from_millis(20))?;
        if self
            .capture
            .as_ref()
            .is_some_and(|capture| !capture.pending)
        {
            self.finish_capture();
        }
        Ok(())
    }

    fn capture_outer_bound(&self) -> Option<Duration> {
        self.spec().map(|spec| spec.capture_outer_bound())
    }

    fn decoded_connect_dump(&self) -> Option<DecodedDump> {
        self.captured_dump.clone()
    }
}

impl<T: PackedTransport> PackedFireface<T> {
    fn drain_capture(&mut self, timeout: Duration) -> Result<(), Error> {
        let Some(spec) = self.spec() else {
            return Ok(());
        };
        let mut new_addresses = 0usize;
        loop {
            let Some(word) = self.transport.read_word(timeout)? else {
                break;
            };
            let Some(capture) = self.capture.as_mut() else {
                break;
            };
            capture.stream.push(word);
            if let Some((address, value)) = crate::fireface::dump::unpack_packed_word(word) {
                if !capture.words.contains_key(&address) {
                    new_addresses += 1;
                }
                capture.words.insert(address, value);
            }
        }
        // Completion truth: the class completion words are present
        // and two consecutive drained batches brought no new
        // distinct address (TOTALCONTROL-DEVICE-PROFILE-SPEC §4.1).
        // One quiet batch can fall in a gap between device bursts.
        if let Some(capture) = self.capture.as_mut() {
            let complete_words = capture.words.len() >= spec.minimum_words
                && capture.words.contains_key(&spec.completion_sentinel);
            if complete_words {
                if new_addresses == 0 {
                    capture.stable_batches += 1;
                } else {
                    capture.stable_batches = 0;
                }
                if capture.stable_batches >= 2 {
                    capture.pending = false;
                }
            }
        }
        Ok(())
    }

    fn finish_capture(&mut self) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        let Some(spec) = self.spec() else {
            return;
        };
        let _ = spec;
        let dump = DecodedDump::decode_packed(
            self.decoder,
            &capture.stream,
            &spec,
            self.product,
            self.inner.inputs().len(),
            self.inner.outputs().len(),
        );
        self.version_byte = dump.version.unwrap_or(self.version_byte);
        self.descriptors = descriptor_set(self.decoder, self.product, self.version_byte);
        self.captured_dump = Some(dump);
    }
}

/// The bound profile a USB vendor/product id selects, or `None`
/// when the ids state no bound packed unit.  The vendor is the
/// RME vendor id or its USB 3.0 alternate; a zero vendor (a driver
/// that does not report one) still selects by product id alone.
pub fn profile_for_usb_product(vendor: u32, usb_product: u32) -> Option<ProfileId> {
    if vendor != 0 && vendor != 0x2a39 && vendor != 0x0424 {
        return None;
    }
    // The USB 2.0 personalities share the mixer product with
    // their USB 3.0 siblings but carry reduced wire counts and
    // their own profiles; select them by USB product id.
    let personality = match usb_product {
        crate::fireface::abi::PRODUCT_MADIFACE_XT_USB2 => Some(ProfileId::MadifaceXtUsb2),
        crate::fireface::abi::PRODUCT_UFX_III_USB2 => Some(ProfileId::UfxIiiUsb2),
        crate::fireface::abi::PRODUCT_UFX_PLUS_USB2 => Some(ProfileId::UfxPlusUsb2),
        _ => None,
    };
    if let Some(id) = personality {
        return Some(id);
    }
    let product = crate::fireface::abi::packed_tmfx_product(usb_product)?;
    ProfileId::ALL.iter().copied().find(|id| {
        id.tmfx_product() == product
            && (matches!(
                id.startup_capture(),
                StartupCapture::WordDump(spec)
                    if main_flush_present(spec.decoder, product)
            ) || id.queued_dump_decoder().is_some())
    })
}

/// Open the first bound packed unit the kernel driver exposes.
#[cfg(feature = "alsa")]
pub type Packed = PackedFireface<HwdepPackedTransport>;

#[cfg(feature = "alsa")]
impl PackedFireface<HwdepPackedTransport> {
    /// Open the first bound packed unit, optionally by serial.
    pub fn open_first() -> Result<Self, Error> {
        Self::open_identity(None)
    }

    /// Open the bound packed unit with `serial`, or the first one
    /// when `serial` is `None` or empty.
    pub fn open_identity(serial: Option<&str>) -> Result<Self, Error> {
        let wanted = serial.filter(|serial| !serial.is_empty());
        for (card, profile_id, found_serial) in Self::discover() {
            if wanted.is_some_and(|wanted| wanted != found_serial) {
                continue;
            }
            let hw = Hwdep::open(card)?;
            let info = hw.info()?;
            let mut device = Self::with_transport(
                HwdepPackedTransport::new(hw),
                profile_id,
                profile_id.tmfx_product(),
                info.firmware as u16,
            )?;
            device.set_card_serial(card, found_serial);
            // Queued mode inputs come from the register-0x11 info
            // block the kernel fills for packed units: second
            // dword (mode nibble) and fourth dword (Df mode and
            // renumber status bit). The zero-flag word reads
            // zero on product 0x27, the only product whose gate
            // can set, so the caller supplies it per product
            // instead of a constant false.
            let zero_flag_is_zero = profile_id.tmfx_product() == 0x27;
            device.set_info_words(
                info.info_reg11[1],
                info.info_reg11[4],
                zero_flag_is_zero,
            );
            return Ok(device);
        }
        Err(Error::DeviceNotFound {
            model: "packed".into(),
        })
    }

    /// Every bound packed unit the kernel driver exposes, as
    /// `(card, profile, serial)` triples, selected by USB product id.
    pub fn discover() -> Vec<(i32, ProfileId, String)> {
        let mut found = Vec::new();
        for card in 0..32 {
            let Ok(hw) = Hwdep::open(card) else {
                continue;
            };
            let Ok(info) = hw.info() else {
                continue;
            };
            let Some(profile_id) = profile_for_usb_product(info.vendor, info.product) else {
                continue;
            };
            found.push((card, profile_id, info.serial_str()));
        }
        found
    }
}

/// A recording fake transport for tests: written word pairs are
/// kept verbatim, incoming words are queued by the test.
pub struct FakePackedTransport {
    /// Every `(address, value)` pair written, in order.
    pub writes: Vec<(u16, u16)>,
    /// Every single-bit send, in order.
    pub index_bools: Vec<(u32, bool)>,
    /// Number of one-shot sends.
    pub one_shots: u32,
    /// Every queued output-level send `(index, packed value)`.
    pub output_levels: Vec<(u32, u16)>,
    incoming: VecDeque<u32>,
    /// When true, every write fails.
    pub fail_writes: bool,
    /// When true, every single-bit send fails.
    pub fail_index_bools: bool,
    /// When true, every output-level send fails.
    pub fail_output_levels: bool,
    /// Every MADIface Pro gain send `(channel, gain)`, in order.
    pub gains: Vec<(u32, u32)>,
    /// When true, every gain send fails.
    pub fail_gains: bool,
    /// Every packed clock send `(value, mask)`, in order.
    pub clocks: Vec<(u16, u16)>,
    /// When true, every clock send fails.
    pub fail_clocks: bool,
    /// Every field-scoped register send `(reg, value, mask)`, in order.
    pub registers: Vec<(u8, u16, u16)>,
    /// When true, every register send fails.
    pub fail_registers: bool,
    /// Value returned for the register `0x1c` revision read.
    pub revision_word: Option<u32>,
}

impl FakePackedTransport {
    pub fn new() -> Self {
        Self {
            writes: Vec::new(),
            index_bools: Vec::new(),
            one_shots: 0,
            output_levels: Vec::new(),
            incoming: VecDeque::new(),
            fail_writes: false,
            fail_index_bools: false,
            fail_output_levels: false,
            gains: Vec::new(),
            fail_gains: false,
            clocks: Vec::new(),
            fail_clocks: false,
            registers: Vec::new(),
            fail_registers: false,
            revision_word: None,
        }
    }

    /// Queue one incoming packed word.
    pub fn feed_word(&mut self, word: u32) {
        self.incoming.push_back(word);
    }

    /// Queue incoming packed words.
    pub fn feed_words(&mut self, words: &[u32]) {
        self.incoming.extend(words.iter().copied());
    }

    /// The written `u32` words, reassembled from their pairs.
    pub fn written_words(&self) -> Vec<u32> {
        self.writes
            .iter()
            .map(|&(address, value)| (u32::from(address) << 16) | u32::from(value))
            .collect()
    }

    /// Forget the recorded writes.
    pub fn clear_writes(&mut self) {
        self.writes.clear();
    }
}

impl Default for FakePackedTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl PackedTransport for FakePackedTransport {
    fn write_words(&mut self, words: &[(u16, u16)]) -> Result<(), Error> {
        if self.fail_writes {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "fake transport write failure",
            )));
        }
        self.writes.extend(words.iter().copied());
        Ok(())
    }

    fn read_word(&mut self, _timeout: Duration) -> Result<Option<u32>, Error> {
        Ok(self.incoming.pop_front())
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn send_index_bool(&mut self, index: u32, on: bool) -> bool {
        if self.fail_index_bools {
            return false;
        }
        self.index_bools.push((index, on));
        true
    }

    fn send_one_shot(&mut self) -> bool {
        self.one_shots += 1;
        true
    }

    fn send_output_level(&mut self, index: u32, packed_value: u16) -> bool {
        if self.fail_output_levels {
            return false;
        }
        self.output_levels.push((index, packed_value));
        true
    }

    fn send_gain(&mut self, channel: u32, gain: u32) -> bool {
        if self.fail_gains {
            return false;
        }
        self.gains.push((channel, gain));
        true
    }

    fn send_clock(&mut self, value: u16, mask: u16) -> bool {
        if self.fail_clocks {
            return false;
        }
        self.clocks.push((value, mask));
        true
    }

    fn send_register(&mut self, reg: u8, value: u16, mask: u16) -> bool {
        if self.fail_registers {
            return false;
        }
        self.registers.push((reg, value, mask));
        true
    }

    fn read_revision_word(&mut self) -> Option<u32> {
        self.revision_word
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::ChannelId;

    fn ucx_ii() -> PackedFireface<FakePackedTransport> {
        PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::UcxIi,
            0x25,
            0x20,
        )
        .unwrap()
    }

    #[test]
    fn set_dynamics_updates_the_inner_model_on_a_packed_profile() {
        let mut device = ucx_ii();
        let mut dynamics =
            crate::channel::Dynamics::default();
        dynamics.gain_db = 3.5;
        device
            .set_dynamics(ChannelId::Input(1), &dynamics)
            .unwrap();
        assert_eq!(
            device.inner.inputs()[1].dynamics.unwrap().gain_db,
            3.5
        );
    }

    #[test]
    fn packed_sync_inputs_decode_the_status_word_per_product() {
        use crate::device::SyncInput;
        // UCX II (0x25): Word lock+sync at 48 kHz, S/PDIF coax locked
        // without sync at 44.1 kHz, AES absent (index 15), Optical
        // lock+sync at index 3 (50 kHz in the shared status table).
        let word = (1 << 0)
            | (1 << 1)
            | (1 << 3)
            | (1 << 4)
            | (1 << 7)
            | (2 << 12)
            | (1 << 16)
            | (15 << 20)
            | (3 << 24);
        let mut device = ucx_ii();
        device.sync_word = Some((std::time::Instant::now(), word));
        let sync = device.input_sync_status();
        assert_eq!(sync.len(), 3);
        assert_eq!(sync[0].input, SyncInput::WordClock);
        assert!(sync[0].lock && sync[0].sync);
        assert_eq!(sync[0].rate, Some(48_000));
        assert_eq!(sync[1].input, SyncInput::SpdifCoax);
        assert!(sync[1].lock && !sync[1].sync);
        assert_eq!(sync[1].rate, Some(44_100));
        assert_eq!(sync[2].input, SyncInput::Optical);
        assert!(sync[2].lock && sync[2].sync);
        assert_eq!(sync[2].rate, Some(50_000));
        // UFX / Fireface 802 layout: Word, AES, ADAT 1, ADAT 2.
        let ufx = packed_sync_inputs(0x04).expect("UFX layout");
        assert_eq!(ufx[1], (SyncInput::Aes, 1));
        assert_eq!(ufx[2], (SyncInput::Adat1, 2));
        assert_eq!(ufx[3], (SyncInput::Adat2, 3));
        assert_eq!(packed_sync_inputs(0x0a), packed_sync_inputs(0x04));
        // UC II carries no AES row; Babyface Pro FX carries only
        // Optical on bit 3. Other packed products report nothing.
        assert_eq!(packed_sync_inputs(0x24).map(|v| v.len()), Some(3));
        assert_eq!(
            packed_sync_inputs(0x2b),
            Some(&[(SyncInput::Optical, 3u32)][..])
        );
        assert!(packed_sync_inputs(0x1c).is_none());
        let mut empty = ucx_ii();
        empty.sync_word = None;
        assert!(empty.input_sync_status().is_empty());
    }

    #[test]
    fn packed_hardware_revision_comes_from_the_revision_read_at_open() {
        let mut transport = FakePackedTransport::new();
        transport.revision_word = Some(2);
        let device = PackedFireface::with_transport(
            transport,
            ProfileId::UcxIi,
            0x25,
            0x20,
        )
        .unwrap();
        assert_eq!(device.hardware_revision(), Some(2));
        // No answer at open: no revision.
        assert_eq!(ucx_ii().hardware_revision(), None);
    }

    #[test]
    fn level_range_options_validate_and_write_field_four() {
        let mut device = ucx_ii();
        // UCX II inputs 3-8 offer +13/+19 dBu (codes 0/1).
        assert_eq!(
            device.input_level_options(3),
            vec![("+13dBu", 0), ("+19dBu", 1)]
        );
        // Inputs 1/2 carry no Level control in the inner model.
        assert!(device.input_level_options(0).is_empty());
        assert!(device.set_ref_level(0, 0).is_err());
        // An unoffered code is refused before any write.
        assert!(device.set_ref_level(3, 2).is_err());
        device.flushed = Some(device.extract());
        // Input 3 starts at code 1 (+19 dBu); code 0 changes field 4.
        device.set_ref_level(3, 0).unwrap();
        assert_eq!(device.inputs()[3].ref_level, 0);
        assert!(!device.transport.written_words().is_empty());
        device.transport.clear_writes();
        // The enum setter routes through the same raw law.
        device
            .set_input_level(3, crate::channel::InputLevel::Plus4dBu)
            .unwrap();
        assert_eq!(device.inputs()[3].ref_level, 1);
    }

    #[test]
    fn a_setter_emits_the_packed_word_for_its_cell() {
        let mut device = ucx_ii();
        // Seed the flushed snapshot from the mock defaults, then
        // change one input mute cell.
        device.flushed = Some(device.extract());
        device.set_mute(ChannelId::Input(1), true).unwrap();
        let words = device.transport.written_words();
        // Input 1, mute field: descriptor register for field 0x02
        // in the UsbH19 input head is register 0, element
        // 1*0x40+0, payload 1.
        assert!(
            words.contains(&0x0040_0001),
            "expected input mute word, got {words:04x?}"
        );
    }

    #[test]
    fn linked_odd_channel_names_blank_in_the_snapshot() {
        let mut device = ucx_ii();
        device
            .set_channel_name(ChannelId::Input(0), "EVEN")
            .unwrap();
        device
            .set_channel_name(ChannelId::Input(1), "ODD")
            .unwrap();
        device
            .set_channel_name(ChannelId::Output(1), "ODDO")
            .unwrap();
        let cells = device.extract();
        assert_eq!(cells.input_names[0], "EVEN");
        assert!(cells.input_names[1].is_empty());
        assert!(cells.output_names[1].is_empty());
    }

    #[test]
    fn a_failed_flush_keeps_the_cell_dirty() {
        let mut device = ucx_ii();
        device.flushed = Some(device.extract());
        device.transport.fail_writes = true;
        // The state change lands; the flush reports the failure.
        assert!(device.set_mute(ChannelId::Input(1), true).is_err());
        device.transport.fail_writes = false;
        device.transport.clear_writes();
        // Retry through poll: the same cell sends now.
        device.poll_events().unwrap();
        let words = device.transport.written_words();
        assert!(words.contains(&0x0040_0001), "got {words:04x?}");
    }

    #[test]
    fn device_originated_words_are_not_resent() {
        let mut device = ucx_ii();
        device.flushed = Some(device.extract());
        // Feed the same mute word back as a live word, with the
        // parity bit set (odd popcount): 0x8040_0001.
        device.transport.feed_word(0x8040_0001);
        device.poll_events().unwrap();
        assert_eq!(device.mute(ChannelId::Input(1)).unwrap(), true);
        device.transport.clear_writes();
        device.poll_events().unwrap();
        assert!(
            device.transport.written_words().is_empty(),
            "adopted value must not resend: {:04x?}",
            device.transport.written_words()
        );
    }

    #[test]
    fn a_volume_change_sends_a_matrix_ring_word() {
        let mut device = ucx_ii();
        device.flushed = Some(device.extract());
        device
            .set_volume(ChannelId::Input(0), 0, 0.5)
            .unwrap();
        let words = device.transport.written_words();
        // UsbH19 matrix word: address ((dest|0x80)<<6|src)<<16,
        // level -6.02 dB -> -60 tenths.
        let expected_level_room = words.iter().any(|word| {
            (word >> 16) == (((0usize | 0x80) << 6) | 0) as u32
                && (word & 0x7fff) == ((-60i32 as u32) & 0x7fff)
        });
        assert!(expected_level_room, "got {words:04x?}");
    }

    #[test]
    fn a_volume_change_on_ufxp_sends_a_matrix_word() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::UfxIi,
            0x1f,
            0x20,
        )
        .unwrap();
        device.flushed = Some(device.extract());
        device.set_volume(ChannelId::Input(0), 0, 0.5).unwrap();
        let words = device.transport.written_words();
        // UfxP level word: address (((0|0x100)<<7|0)<<15),
        // level -6.02 dB -> -60 tenths in 13 bits.
        let expected = ((((0u32 | 0x100) << 7) | 0) << 15) | ((-60i32 as u32) & 0x1fff);
        assert!(words.contains(&expected), "got {words:04x?}");
    }

    fn ufx_iii() -> PackedFireface<FakePackedTransport> {
        PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::UfxIii,
            0x28,
            0x12,
        )
        .unwrap()
    }

    /// Pack one UfxP stream word: address in bits 16..30, value in
    /// the low 16 bits, bit 31 chosen for an odd set-bit count
    /// (FIREFFACE-UFX-II-PROTOCOL-SPEC §9).
    fn ufxp_word(address: u16, value: u16) -> u32 {
        let raw = (u32::from(address) << 16) | u32::from(value);
        if raw.count_ones() % 2 == 0 {
            raw | 0x8000_0000
        } else {
            raw
        }
    }

    /// One UfxP matrix word (UFX II §9): source in address bits
    /// 6..13, destination base from address bits 0..5 and value
    /// bit 15, row in value bits 13..14, signed 13-bit payload.
    /// The base is even; rows 2 and 3 address the next destination.
    fn ufxp_matrix_word(source: u16, dest_base: u16, row: u16, payload: i16) -> u32 {
        let address = 0x4000 | (source << 6) | (dest_base >> 1);
        let value = (row << 13) | ((payload as u16) & 0x1fff);
        ufxp_word(address, value)
    }

    /// A plausible UFX III stored-state dump, constructed from the
    /// UfxP receive laws (UFX II §9) with the product-`0x28`
    /// register increments (UFX III §6). Synthetic values: no unit
    /// dump has been measured for this class yet. Channel words
    /// address element × `0x30` + register; inputs are elements
    /// 0..93, outputs 94..187.
    fn ufx_iii_dump() -> Vec<u32> {
        let mut words = vec![
            // Version word: version byte 0x12 (above the gate 9).
            ufxp_word(0x3200, 0x1200),
            // Input 0: mute on (field 0x02, register 0), gain 12
            // steps of 0.5 dB (field 0x05, register 9, factor 10).
            ufxp_word(0x0000, 1),
            ufxp_word(0x0009, 120),
            // Input 1: mute off.
            ufxp_word(0x0030, 0),
            // Input pair 1 (inputs 2/3) unlinked (field 0x00,
            // register 2, even member).
            ufxp_word(0x0062, 0),
            // Input 8 (Mic 9): phantom on. Register 0x0a selects
            // field 0x04 first; at elements 8 and above the UfxP
            // receiver retargets it to field 0x0d.
            ufxp_word(0x018a, 1),
            // Output 0 (element 94): volume -6.0 dB (register 0,
            // ×0.1), balance +50 (register 1, ×0.01), mute off
            // (register 2).
            ufxp_word(0x11a0, (-60i16) as u16),
            ufxp_word(0x11a1, 50),
            ufxp_word(0x11a2, 0),
            // Output pair 1 (outputs 2/3, element 96) split
            // (field 0x00, register 4); output 2 muted.
            ufxp_word(0x1204, 0),
            ufxp_word(0x1202, 1),
            // Settings: output-mute enable (0x3052), dim on
            // (0x3054, float law), recall -12.0 dB (0x3055, ×10).
            ufxp_word(0x3052, 1),
            ufxp_word(0x3054, 1),
            ufxp_word(0x3055, (-120i16) as u16),
        ];
        // Matrix cells. Level and pan of one cell share the stream
        // address and differ only in the row bits.
        words.extend([
            // Input 0 -> AN 1/2: -6.0 dB, pan +0.25. Linked input 1
            // follows the even member's cell.
            ufxp_matrix_word(0, 0, 0, -60),
            ufxp_matrix_word(0, 0, 1, 25),
            // Unlinked input 2 -> AN 1/2: -12.0 dB, pan -0.5.
            ufxp_matrix_word(2, 0, 0, -120),
            ufxp_matrix_word(2, 0, 1, -50),
            // Unlinked input 3 -> AN 1/2: -65 dB is off.
            ufxp_matrix_word(3, 0, 0, -650),
            // Input 0 -> split pair 1: even destination -3.0 dB
            // (row 0), odd destination -9.0 dB and pan +0.75
            // (rows 2 and 3).
            ufxp_matrix_word(0, 2, 0, -30),
            ufxp_matrix_word(0, 2, 2, -90),
            ufxp_matrix_word(0, 2, 3, 75),
            // Playback 0 (source 94 = input count + 0) -> AN 1/2:
            // 0 dB.
            ufxp_matrix_word(94, 0, 0, 0),
        ]);
        words
    }

    #[test]
    fn a_ufx_iii_dump_seeds_the_mixer_state() {
        let mut device = ufx_iii();
        // Feed the dump as the driver's live-word path does.
        device.transport.feed_words(&ufx_iii_dump());
        device.poll_events().unwrap();
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let linear = |db: f32| 10f32.powf(db / 20.0);
        // Strip fields.
        assert!(device.mute(ChannelId::Input(0)).unwrap());
        assert!(!device.mute(ChannelId::Input(1)).unwrap());
        assert!(device.mute(ChannelId::Output(2)).unwrap());
        assert!(device.inner().inputs()[8].phantom);
        assert_eq!(device.inner().inputs()[0].gain, Some(12));
        // Matrix cells seed the per-pair volumes and pans.
        assert!(close(device.volume(ChannelId::Input(0), 0).unwrap(), linear(-6.0)));
        assert_eq!(device.pan(ChannelId::Input(0), 0).unwrap(), 25);
        // A linked source pair collapses to the even member's cell.
        assert!(close(device.volume(ChannelId::Input(1), 0).unwrap(), linear(-6.0)));
        // The unlinked even source keeps its own cell.
        assert!(close(device.volume(ChannelId::Input(2), 0).unwrap(), linear(-12.0)));
        assert_eq!(device.pan(ChannelId::Input(2), 0).unwrap(), -50);
        // A level at or below -65 dB is off.
        assert_eq!(device.volume(ChannelId::Input(3), 0).unwrap(), 0.0);
        // The split output pair: even slot from row 0, odd slots
        // from rows 2 and 3.
        assert!(close(device.volume(ChannelId::Input(0), 1).unwrap(), linear(-3.0)));
        assert!(close(
            device.inner().inputs()[0].odd_volumes[1].unwrap(),
            linear(-9.0)
        ));
        assert_eq!(device.inner().inputs()[0].odd_pans[1], Some(75));
        // A playback source seeds the playback strip.
        assert!(close(device.volume(ChannelId::Playback(0), 0).unwrap(), 1.0));
        // Output strip volume and balance.
        assert!(close(device.volume(ChannelId::Output(0), 0).unwrap(), linear(-6.0)));
        assert_eq!(device.inner().outputs()[0].balance, 50);
        // Settings.
        assert!(device.inner().settings().output_mute_enable);
        assert!(device.inner().settings().dim);
        assert!(close(device.inner().settings().recall_db, -12.0));
        // Seeded cells are flushed: the next poll resends nothing.
        device.transport.clear_writes();
        device.poll_events().unwrap();
        assert!(device.transport.writes.is_empty());
        assert!(device.transport.index_bools.is_empty());
    }

    #[test]
    fn a_ufx_iii_connect_capture_completes_on_two_quiet_batches() {
        let mut device = ufx_iii();
        assert!(device.begin_connect_capture().unwrap());
        assert!(device.transport.written_words().contains(&0x3e04_67cd));
        device.transport.feed_words(&ufx_iii_dump());
        // The first drain brings new addresses: the capture stays
        // pending. One quiet batch is not completion — it can fall
        // in a gap between device bursts. Two consecutive quiet
        // batches confirm it.
        device.wait_for_connect_capture().unwrap();
        assert!(device.connect_capture_pending());
        device.wait_for_connect_capture().unwrap();
        assert!(device.connect_capture_pending());
        device.wait_for_connect_capture().unwrap();
        assert!(!device.connect_capture_pending());
        let dump = device.decoded_connect_dump().unwrap();
        assert!(dump.complete);
        assert_eq!(dump.version, Some(0x12));
        // Both halves of one cell survive their shared address:
        // the stream replay carries them, not the word map.
        let (level, pan) = dump.matrix_level_pan(0, 0);
        assert!((level.unwrap() - -6.0).abs() < 1e-4);
        assert!((pan.unwrap() - 0.25).abs() < 1e-4);
    }

    #[test]
    fn a_playback_fx_send_change_sends_host_pan_words() {
        let mut device = ucx_ii();
        device.flushed = Some(device.extract());
        // Playback 0: FX send -6 dB, stereo linked, no M/S,
        // even strip: values [gain, 0].
        device.inner.playbacks_mut()[0].fx_send_db = -6.0;
        let values = playback_pan_values(-6.0, false, false, true, false, false);
        device.flush_cells().unwrap();
        let words = device.transport.written_words();
        for (destination, value) in [0x1eu32, 0x1f].iter().zip(values.iter()) {
            let expected = playback_submit_word(0, 1, *destination, *value).unwrap();
            assert!(words.contains(&expected), "got {words:04x?}");
        }
        // The first word carries the 0x47a0 address of
        // destination 0x1e, plane 1, source 0.
        assert!(words.iter().any(|word| word >> 16 == 0x47a0), "got {words:04x?}");
    }

    #[test]
    fn an_unbound_profile_is_refused() {
        // Babyface Classic states no main flush and no queued
        // cell law, so it stays refused here.
        let result = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::BabyfaceClassic,
            0x05,
            0x20,
        );
        assert!(result.is_err());
    }

    fn digiface_usb() -> PackedFireface<FakePackedTransport> {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::DigifaceUsb,
            0x20,
            0x20,
        )
        .unwrap();
        // Run the first flush so the slot init sweep and the
        // initial output levels settle, then forget them.
        device.flush_cells().unwrap();
        device.transport.clear_writes();
        device.transport.index_bools.clear();
        device.transport.output_levels.clear();
        device.transport.one_shots = 0;
        device
    }

    #[test]
    fn the_renumber_gate_refreshes_only_on_a_bit20_change() {
        // Product 0x27 with the zero-flag word zero: a unit that
        // starts with bit 20 clear never renumbers. A 1-to-0
        // transition sets the gate; the next 0-to-1 clears it.
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::DigifaceRavenna,
            0x27,
            0x20,
        )
        .unwrap();
        device.set_info_words(0, 0, true);
        assert!(!device.queued_renumber());
        device.set_info_words(0, 1 << 20, true);
        assert!(!device.queued_renumber());
        device.set_info_words(0, 0, true);
        assert!(device.queued_renumber());
        device.set_info_words(0, 0, true);
        assert!(device.queued_renumber());
        device.set_info_words(0, 1 << 20, true);
        assert!(!device.queued_renumber());
    }

    #[test]
    fn a_queued_profile_binds_and_sends_the_queued_word() {
        let mut device = digiface_usb();
        assert!(device.is_queued());
        device
            .set_volume(ChannelId::Input(0), 0, 0.5)
            .unwrap();
        let words = device.transport.written_words();
        // First bind of queue slot 0: value word, then address
        // word. No strip words ride a queued flush.
        let expected = queued_device_words(0, 0, queued_packed_value(16384), true);
        assert_eq!(words, expected, "got {words:04x?}");
    }

    #[test]
    fn an_hm_input_fx_send_change_sends_queued_fx_words() {
        let mut device = digiface_usb();
        device.inner.inputs_mut()[0].fx_send_db = -6.0;
        device.flush_cells().unwrap();
        let mode = device.queued_mode();
        let renumber = device.queued_renumber();
        let values = playback_pan_values(-6.0, false, false, true, false, false);
        let address = queued_address(false, 0, 0xc6, mode, renumber);
        let scaled = round_half_away(values[0] * 32768.0);
        let expected = queued_device_words(0, address, queued_packed_value(scaled), true);
        let words = device.transport.written_words();
        assert!(
            words.windows(expected.len()).any(|window| window == expected.as_slice()),
            "got {words:04x?}"
        );
    }

    #[test]
    fn a_queued_playback_send_carries_the_playback_plane() {
        let mut device = digiface_usb();
        device
            .set_volume(ChannelId::Playback(0), 0, 0.5)
            .unwrap();
        let words = device.transport.written_words();
        let expected = queued_device_words(0, 0x100, queued_packed_value(16384), true);
        assert_eq!(words, expected, "got {words:04x?}");
    }

    #[test]
    fn a_queued_pan_only_change_sends_nothing() {
        // Queued sends carry the level only: a pan change with
        // no level change produces no device write.
        let mut device = digiface_usb();
        device.set_pan(ChannelId::Input(0), 0, 50).unwrap();
        assert!(device.transport.writes.is_empty());
        assert!(device.transport.index_bools.is_empty());
        assert!(device.transport.output_levels.is_empty());
    }

    #[test]
    fn a_failed_queued_submit_keeps_the_cell_dirty() {
        let mut device = digiface_usb();
        device.transport.fail_writes = true;
        assert!(device.set_volume(ChannelId::Input(0), 0, 0.5).is_err());
        device.transport.fail_writes = false;
        device.transport.clear_writes();
        device.poll_events().unwrap();
        let words = device.transport.written_words();
        let expected = queued_device_words(0, 0, queued_packed_value(16384), true);
        assert_eq!(words, expected, "got {words:04x?}");
    }

    #[test]
    fn a_loopback_change_sends_the_single_bit_tail() {
        let mut device = digiface_usb();
        device.set_loopback(1, true).unwrap();
        assert_eq!(device.transport.index_bools, vec![(1, true)]);
        device.set_loopback(1, false).unwrap();
        assert_eq!(
            device.transport.index_bools,
            vec![(1, true), (1, false)]
        );
    }

    fn madiface_pro() -> PackedFireface<FakePackedTransport> {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::MadifacePro,
            0x1d,
            0x20,
        )
        .unwrap();
        device.flush_cells().unwrap();
        device.transport.clear_writes();
        device.transport.gains.clear();
        device
    }

    #[test]
    fn a_madiface_pro_gain_sends_the_ep0_write_once_per_change() {
        let mut device = madiface_pro();
        assert!(device.is_queued());
        device.set_gain(0, 30).unwrap();
        assert_eq!(device.transport.gains, vec![(0, 30)]);
        device.set_gain(0, 30).unwrap();
        assert_eq!(device.transport.gains, vec![(0, 30)]);
        device.set_gain(2, 9).unwrap();
        assert_eq!(device.transport.gains, vec![(0, 30), (2, 9)]);
    }

    #[test]
    fn a_madiface_pro_switch_sends_the_ep0_register() {
        let mut device = madiface_pro();
        device.transport.registers.clear();
        device.set_phantom(0, true).unwrap();
        assert_eq!(device.transport.registers, vec![(0x12, 0x0001, 0x0001)]);
        assert!(device.inner.inputs()[0].phantom);
        device.set_pad(1, true).unwrap();
        assert_eq!(device.transport.registers.last(), Some(&(0x12, 0x0020, 0x0020)));
        device.set_instrument(2, true).unwrap();
        assert_eq!(device.transport.registers.last(), Some(&(0x12, 0x0008, 0x0008)));
        device.set_instrument(3, true).unwrap();
        assert_eq!(device.transport.registers.last(), Some(&(0x12, 0x0004, 0x0004)));
        assert!(device.inner.inputs()[2].instrument);
        device.set_phantom(0, false).unwrap();
        assert_eq!(device.transport.registers.last(), Some(&(0x12, 0, 0x0001)));
        assert!(!device.inner.inputs()[0].phantom);
        // Channels without the switch refuse without sending.
        let sent = device.transport.registers.len();
        assert!(device.set_phantom(2, true).is_err());
        assert!(device.set_pad(2, true).is_err());
        assert!(device.set_instrument(0, true).is_err());
        assert_eq!(device.transport.registers.len(), sent);
        // A failed send keeps the model value.
        device.transport.fail_registers = true;
        assert!(device.set_pad(0, true).is_err());
        assert!(!device.inner.inputs()[0].pad);
        device.transport.fail_registers = false;
        assert!(device.transport.gains.is_empty());
        // The MADIface-driver clock law covers this product:
        // Optical packs as 3 under mask 0x0007.
        device.set_clock_source("Optical").unwrap();
        assert_eq!(device.transport.clocks, vec![(3, 0x0007)]);
        assert_eq!(device.settings().clock_source, "Optical");
    }

    #[test]
    fn a_madiface_clock_change_sends_the_ep0_field_once() {
        let mut device = digiface_usb();
        assert_eq!(device.settings().clock_source, "Internal");
        device.set_clock_source("Internal").unwrap();
        assert!(device.transport.clocks.is_empty());
        device.set_clock_source("Input 1").unwrap();
        assert_eq!(device.transport.clocks, vec![(1, 0x0007)]);
        assert_eq!(device.settings().clock_source, "Input 1");
        assert!(device.set_clock_source("Not A Source").is_err());
        assert_eq!(device.settings().clock_source, "Input 1");
        assert_eq!(device.transport.clocks, vec![(1, 0x0007)]);
    }

    #[test]
    fn a_settings_law_clock_change_sends_the_ep0_field_once() {
        let mut device = ucx_ii();
        assert_eq!(device.settings().clock_source, "Internal");
        device.set_clock_source("Internal").unwrap();
        assert!(device.transport.clocks.is_empty());
        device.set_clock_source("Word Clock").unwrap();
        assert_eq!(device.transport.clocks, vec![(2, 0x000f)]);
        assert_eq!(device.settings().clock_source, "Word Clock");
        assert!(device.set_clock_source("Not A Source").is_err());
        assert_eq!(device.settings().clock_source, "Word Clock");
        // A failed send keeps the current source.
        device.transport.fail_clocks = true;
        assert!(device.set_clock_source("Optical In").is_err());
        assert_eq!(device.settings().clock_source, "Word Clock");
        device.transport.fail_clocks = false;
        // A scene clock change sends the same field and applies.
        let mut scene = device.capture_scene();
        scene.settings.clock_source = "AES In".into();
        device.apply_scene(&scene).unwrap();
        assert_eq!(device.settings().clock_source, "AES In");
        assert_eq!(device.transport.clocks, vec![(2, 0x000f), (6, 0x000f)]);
    }

    #[test]
    fn a_settings_law_change_sends_the_ep0_field_once_and_adopts_on_success() {
        let mut device = ucx_ii();
        // No-change calls send nothing.
        device.set_optical_out_format(false).unwrap();
        device.set_spdif_professional(false).unwrap();
        device.set_word_clock_single_speed(false).unwrap();
        device.set_word_clock_termination(false).unwrap();
        device.set_line_in_ref(0).unwrap();
        assert!(device.transport.registers.is_empty());
        device.set_optical_out_format(true).unwrap();
        device.set_spdif_professional(true).unwrap();
        device.set_word_clock_single_speed(true).unwrap();
        device.set_word_clock_termination(true).unwrap();
        device.set_line_in_ref(1).unwrap();
        device.set_line_out_ref(3).unwrap();
        device.set_phones_ref(3).unwrap();
        assert_eq!(
            device.transport.registers,
            vec![
                (0x10, 0x0400, 0x0400),
                (0x10, 0x0080, 0x0080),
                (0x10, 0x0040, 0x0040),
                (0x17, 1, 0x0001),
                (0x17, 3 << 8, 0x0300),
                (0x17, 3 << 6, 0x00c0),
                (0x17, 3 << 10, 0x0c00),
            ]
        );
        let settings = device.settings();
        assert!(settings.optical_out_spdif);
        assert!(settings.spdif_professional);
        assert!(settings.word_clock_single_speed);
        assert!(settings.word_clock_termination);
        assert_eq!(settings.line_in_ref, 1);
        assert_eq!(settings.line_out_ref, 3);
        assert_eq!(settings.phones_ref, 3);
        // An invalid GUI code is refused with no send.
        assert!(device.set_line_in_ref(2).is_err());
        assert_eq!(device.settings().line_in_ref, 1);
        // A failed send keeps the current value.
        device.transport.fail_registers = true;
        assert!(device.set_optical_out_format(false).is_err());
        assert!(device.settings().optical_out_spdif);
        device.transport.fail_registers = false;
        // A scene change sends the same fields and applies.
        let mut scene = device.capture_scene();
        scene.settings.optical_out_spdif = false;
        scene.settings.line_in_ref = 3;
        device.apply_scene(&scene).unwrap();
        assert!(!device.settings().optical_out_spdif);
        assert_eq!(device.settings().line_in_ref, 3);
        assert_eq!(
            device.transport.registers.last().copied(),
            Some((0x17, 1 << 8, 0x0300))
        );
    }

    #[test]
    fn a_settings_change_without_a_law_is_refused_and_the_value_kept() {
        // UFX (product 0x04) has no decoded termination position:
        // bits 0-1 of register 0x17 carry microphone power there.
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::Ufx,
            0x04,
            0x20,
        )
        .unwrap();
        assert!(device.set_word_clock_termination(true).is_err());
        assert!(!device.settings().word_clock_termination);
        assert!(device.set_standalone_midi(true).is_err());
        assert!(!device.settings().standalone_midi);
        // A Df product states no settings law at all.
        let mut df = digiface_usb();
        assert!(df.set_optical_out_format(true).is_err());
        assert!(df.set_line_out_ref(3).is_err());
        assert!(!df.settings().optical_out_spdif);
        assert!(df.transport.registers.is_empty());
    }

    #[test]
    fn input_source_and_word_clock_output_send_their_ep0_fields_once() {
        // UFX (product 0x04): the input-source field sends and
        // adopts on success; no word-clock-output law stands there.
        let mut ufx = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::Ufx,
            0x04,
            0x20,
        )
        .unwrap();
        ufx.set_input_source(false).unwrap();
        assert!(ufx.transport.registers.is_empty());
        ufx.set_input_source(true).unwrap();
        assert_eq!(ufx.transport.registers, vec![(0x10, 0x0200, 0x0200)]);
        assert!(ufx.settings().input_source_adat2);
        assert!(ufx.set_word_clock_output(true).is_err());
        assert!(!ufx.settings().word_clock_output);
        // A failed send keeps the current value.
        ufx.transport.fail_registers = true;
        assert!(ufx.set_input_source(false).is_err());
        assert!(ufx.settings().input_source_adat2);
        ufx.transport.fail_registers = false;
        // A scene change sends the same field and applies.
        let mut scene = ufx.capture_scene();
        scene.settings.input_source_adat2 = false;
        ufx.apply_scene(&scene).unwrap();
        assert!(!ufx.settings().input_source_adat2);
        assert_eq!(
            ufx.transport.registers.last().copied(),
            Some((0x10, 0, 0x0200))
        );

        // UCX II (product 0x25): the word-clock-output field at
        // register 0x17 bit 1; no input-source law stands there.
        let mut device = ucx_ii();
        device.set_word_clock_output(false).unwrap();
        assert!(device.transport.registers.is_empty());
        device.set_word_clock_output(true).unwrap();
        assert_eq!(device.transport.registers, vec![(0x17, 0x0002, 0x0002)]);
        assert!(device.settings().word_clock_output);
        assert!(device.set_input_source(true).is_err());
        assert!(!device.settings().input_source_adat2);
    }

    #[test]
    fn an_802_fs_unit_sends_the_dual_optical_and_termination_fields() {
        // Product 0x0a with the FS gate word (register `0x1c` high
        // word) at least 200.
        let mut transport = FakePackedTransport::new();
        transport.revision_word = Some(200);
        let mut device = PackedFireface::with_transport(
            transport,
            ProfileId::Fireface802,
            0x0a,
            0x20,
        )
        .unwrap();
        let caps = device.capabilities();
        assert!(caps.optical_out_fs);
        assert!(caps.word_clock_termination);
        assert!(caps.standalone_midi);
        // No-change calls send nothing.
        device.set_optical1_format(false).unwrap();
        device.set_optical2_format(0).unwrap();
        assert!(device.transport.registers.is_empty());
        // Optical 1 SPDIF: register `0x17` bit 0.
        device.set_optical1_format(true).unwrap();
        assert_eq!(device.transport.registers, vec![(0x17, 0x0001, 0x0001)]);
        assert!(device.settings().optical1_spdif);
        // Optical 2 AES: register `0x17` bit 1 and register `0x10`
        // bit 10.
        device.set_optical2_format(1).unwrap();
        assert_eq!(
            device.transport.registers[1..],
            [(0x17, 0x0002, 0x0002), (0x10, 0x0400, 0x0400)]
        );
        assert_eq!(device.settings().optical2_format, 1);
        assert!(device.settings().optical_out_spdif);
        // Optical 2 SPDIF: bit 1 set, bit 10 clear.
        device.set_optical2_format(2).unwrap();
        assert_eq!(
            device.transport.registers[3..],
            [(0x17, 0x0002, 0x0002), (0x10, 0, 0x0400)]
        );
        assert!(!device.settings().optical_out_spdif);
        // Termination: register `0x17` bit 2.
        device.set_word_clock_termination(true).unwrap();
        assert_eq!(device.transport.registers.last().copied(), Some((0x17, 0x0004, 0x0004)));
        assert!(device.settings().word_clock_termination);
        // An invalid Optical 2 value is refused with no send.
        assert!(device.set_optical2_format(3).is_err());
        assert_eq!(device.settings().optical2_format, 2);
        // A scene change sends the same fields and applies.
        let mut scene = device.capture_scene();
        scene.settings.optical2_format = 0;
        scene.settings.optical1_spdif = false;
        scene.settings.word_clock_termination = false;
        device.apply_scene(&scene).unwrap();
        assert_eq!(device.settings().optical2_format, 0);
        assert!(!device.settings().optical1_spdif);
        assert!(!device.settings().word_clock_termination);
        // A non-FS 802 unit states no FS law.
        let mut plain = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::Fireface802,
            0x0a,
            0x20,
        )
        .unwrap();
        assert!(!plain.capabilities().optical_out_fs);
        assert!(!plain.capabilities().word_clock_termination);
        assert!(plain.set_optical1_format(true).is_err());
        assert!(plain.set_optical2_format(1).is_err());
        assert!(plain.set_word_clock_termination(true).is_err());
        assert!(plain.transport.registers.is_empty());
    }

    #[test]
    fn the_802_standalone_midi_gate_is_word_0x3d43() {
        // Packed words carry odd parity in bit 31.
        let packed = |addr: u32, value: u32| {
            let word = (addr << 16) | value;
            if word.count_ones() % 2 == 0 {
                word | (1 << 31)
            } else {
                word
            }
        };
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::Fireface802,
            0x0a,
            0x20,
        )
        .unwrap();
        assert!(device.capabilities().standalone_midi);
        // No-change calls send nothing.
        device.set_standalone_midi(false).unwrap();
        assert!(device.transport.writes.is_empty());
        device.set_standalone_midi(true).unwrap();
        assert_eq!(device.transport.writes, vec![(0x3d43, 1)]);
        assert!(device.settings().standalone_midi);
        device.set_standalone_midi(false).unwrap();
        assert_eq!(device.transport.writes, vec![(0x3d43, 1), (0x3d43, 0)]);
        // The live mirror word seeds the model.
        device.apply_live_words(&[packed(0x3d43, 1)]);
        assert!(device.settings().standalone_midi);
        device.apply_live_words(&[packed(0x3d43, 0)]);
        assert!(!device.settings().standalone_midi);
        // A scene change carries the same word.
        let mut scene = device.capture_scene();
        scene.settings.standalone_midi = true;
        device.apply_scene(&scene).unwrap();
        assert!(device.settings().standalone_midi);
        assert_eq!(device.transport.writes.last().copied(), Some((0x3d43, 1)));
    }

    #[test]
    fn a_df_profile_fires_the_one_shot_once_under_countdown() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::DigifaceDante,
            0x21,
            0x20,
        )
        .unwrap();
        assert!(device.is_queued());
        // The Df construction countdown is 5: matrix sends are
        // suppressed, the slot init sweep and the one-shot fire.
        device
            .set_volume(ChannelId::Input(0), 0, 0.5)
            .unwrap();
        assert_eq!(
            device.transport.written_words(),
            queued_init_words(0x21),
            "got {:04x?}",
            device.transport.written_words()
        );
        assert_eq!(device.transport.one_shots, 1);
        device.flush_cells().unwrap();
        assert_eq!(device.transport.one_shots, 1);
        // Five poll ticks expire the countdown; the queued cell
        // then sends through its newly bound queue slot.
        device.transport.clear_writes();
        for _ in 0..5 {
            device.poll_events().unwrap();
        }
        let words = device.transport.written_words();
        let expected = queued_device_words(0, 0, queued_packed_value(16384), true);
        assert_eq!(words, expected, "got {words:04x?}");
    }

    #[test]
    fn hm_countdown_seed_follows_the_product_law() {
        assert_eq!(hm_countdown_seed(7), 10);
        assert_eq!(hm_countdown_seed(9), 0);
        assert_eq!(hm_countdown_seed(0x20), 0);
        assert_eq!(hm_countdown_seed(0x2c), 0);
        assert_eq!(hm_countdown_seed(0x1d), 14);
        assert_eq!(hm_countdown_seed(8), 14);
    }

    #[test]
    fn a_madiface_pro_profile_seeds_the_hm_countdown() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::MadifacePro,
            0x1d,
            0x20,
        )
        .unwrap();
        assert!(device.is_queued());
        // Product `0x1d` seeds the Hm countdown at 14: queued
        // cell sends stay suppressed until the poll ticks expire it.
        device.set_volume(ChannelId::Input(0), 0, 0.5).unwrap();
        device.flush_cells().unwrap();
        assert!(
            device.transport.written_words().is_empty()
                || device.countdown.0 > 0,
            "seeded countdown expired before the first flush"
        );
        assert_eq!(device.countdown.0, 14);
        device.transport.clear_writes();
        for _ in 0..14 {
            device.poll_events().unwrap();
        }
        assert_eq!(device.countdown.0, 0);
    }

    #[test]
    fn a_forwarded_key_press_toggles_mono_on_a_packed_ufx() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::Ufx,
            0x04,
            0x20,
        )
        .unwrap();
        let packed = |addr: u32, value: u32| (addr << 16) | value;
        let before = device.inner.settings().mono;
        // B press: key mask bit 3 set (`0x3f03` = `0x0008`); the
        // device-bank default for B is Mono (toggle).
        device.apply_live_words(&[packed(0x3f03, 0x0008)]);
        assert_eq!(device.inner.settings().mono, !before);
        // The same word again carries no new edge.
        device.apply_live_words(&[packed(0x3f03, 0x0008)]);
        assert_eq!(device.inner.settings().mono, !before);
        // Release, then press again: the assignment toggles back.
        device.apply_live_words(&[packed(0x3f03, 0x0001)]);
        device.apply_live_words(&[packed(0x3f03, 0x0008)]);
        assert_eq!(device.inner.settings().mono, before);
    }

    #[test]
    fn a_forwarded_arc_usb_press_toggles_mono_on_a_packed_ucx_ii() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::UcxIi,
            0x25,
            0x20,
        )
        .unwrap();
        let packed = |addr: u32, value: u32| {
            let word = (addr << 16) | value;
            if word.count_ones() % 2 == 0 {
                word | 0x8000_0000
            } else {
                word
            }
        };
        let before = device.inner.settings().mono;
        // ARC USB key 9 press: PC-bank mask bit 8 set in word
        // `0x3084`; the PC-bank default for key 9 is Mono (toggle).
        device.apply_live_words(&[packed(0x3084, 0x0100)]);
        assert_eq!(device.inner.settings().mono, !before);
        // The same word again carries no new edge.
        device.apply_live_words(&[packed(0x3084, 0x0100)]);
        assert_eq!(device.inner.settings().mono, !before);
        // Release, then press again: the assignment toggles back.
        device.apply_live_words(&[packed(0x3084, 0x0000)]);
        device.apply_live_words(&[packed(0x3084, 0x0100)]);
        assert_eq!(device.inner.settings().mono, before);
    }

    #[test]
    fn a_forwarded_arc_usb_press_toggles_mono_on_a_packed_madiface_xt() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::MadifaceXt,
            0x08,
            0x20,
        )
        .unwrap();
        device.set_countdown(0);
        let packed = |addr: u32, value: u32| {
            let word = (addr << 16) | value;
            if word.count_ones() % 2 == 0 {
                word | 0x8000_0000
            } else {
                word
            }
        };
        let before = device.inner.settings().mono;
        // ARC USB key 9 press: PC-bank mask bit 8 set in word
        // `0x3cbc` (Hm class case 6).
        device.apply_live_words(&[packed(0x3cbc, 0x0100)]);
        assert_eq!(device.inner.settings().mono, !before);
        device.apply_live_words(&[packed(0x3cbc, 0x0000)]);
        device.apply_live_words(&[packed(0x3cbc, 0x0100)]);
        assert_eq!(device.inner.settings().mono, before);
    }

    #[test]
    fn a_df_avb_profile_takes_no_one_shot() {
        let mut device = PackedFireface::with_transport(
            FakePackedTransport::new(),
            ProfileId::DigifaceAvb,
            0x1e,
            0x20,
        )
        .unwrap();
        device.set_countdown(0);
        device.flush_cells().unwrap();
        assert_eq!(device.transport.one_shots, 0);
    }

    #[test]
    fn usb_product_selection_maps_each_bound_pid() {
        use crate::fireface::abi::*;
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_UCX_II),
            Some(ProfileId::UcxIi)
        );
        assert_eq!(
            profile_for_usb_product(0x0424, PRODUCT_MADIFACE_XT_USB3),
            Some(ProfileId::MadifaceXt)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_MADIFACE_XT_USB2),
            Some(ProfileId::MadifaceXtUsb2)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_UFX_III_USB3),
            Some(ProfileId::UfxIii)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_UFX_III_USB2),
            Some(ProfileId::UfxIiiUsb2)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_UFX_PLUS_USB3),
            Some(ProfileId::UfxPlus)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_BABYFACE_PRO_FX),
            Some(ProfileId::BabyfaceProFx)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_UFX_PLUS_USB2),
            Some(ProfileId::UfxPlusUsb2)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_MADIFACE_USB),
            Some(ProfileId::MadifaceUsb)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_DIGIFACE_USB),
            Some(ProfileId::DigifaceUsb)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_MADIFACE_PRO),
            Some(ProfileId::MadifacePro)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_USB_MADI),
            Some(ProfileId::UsbMadi)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_DIGIFACE_AVB_USB3),
            Some(ProfileId::DigifaceAvb)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_DIGIFACE_DANTE_USB2),
            Some(ProfileId::DigifaceDante)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_DIGIFACE_RAVENNA_USB3),
            Some(ProfileId::DigifaceRavenna)
        );
        assert_eq!(
            profile_for_usb_product(0x2a39, PRODUCT_RME_USB_IO_USB2),
            Some(ProfileId::RmeUsbIo)
        );
        assert_eq!(profile_for_usb_product(0x2a39, 0x9999), None);
        assert_eq!(profile_for_usb_product(0x1234, PRODUCT_UCX_II), None);
    }
}
