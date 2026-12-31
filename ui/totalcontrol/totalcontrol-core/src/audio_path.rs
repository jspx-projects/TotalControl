//! The host audio path: who owns the device clock, and TotalControl's
//! authority on it.
//!
//! Three paths share one device-centric model. PipeWire owns the PCM and
//! TotalControl follows the graph: it reads the actual rate and quantum and
//! writes only graph defaults or requests, never a force. JACK (`jackd`) or a
//! DAW opening `hw:` directly owns the PCM instead; TotalControl reads the
//! rate and never writes it. With nobody holding the PCM the path is idle.
//! The path is *detected* from kernel facts (the PCM owner, `hw_params`, the
//! stream epoch), never configured: a setting expresses intent, reality is
//! read back.
//!
//! This module is the pure heart of that model. It holds the fact snapshot,
//! the owner→path classification, the clock-authority decisions and the
//! scheduling policy as functions over an immutable snapshot, with no I/O, so
//! every decision is unit-tested without PipeWire. The effectful shell (the
//! kernel-fact collector, the bounded PipeWire backend and the latest-value
//! snapshot the GUI reads) lives in the GUI's audio-path service; the PipeWire
//! CLI transport stays in [`crate::pw_clock`].
//!
//! Device-centric invariant: TotalControl is never a PCM owner on a pro path.
//! It controls the mixer over hwdep and observes the path over procfs + hwdep.
//! Ownership (server/DAW), control (TotalControl hwdep) and observation
//! (TotalControl procfs) stay separate.

use crate::pw_clock::{
    CardStream, Conductor, PlaybackSource, PwClock, SchedPolicy, DEVICE_SAMPLE_RATES,
};

/// The retired playback-mode setting. It is read from older preferences and
/// written back unchanged. The application ignores it and always applies
/// interrupt scheduling with the period-aligned cushion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum EngineRateMode {
    /// The legacy convenience setting; ignored.
    #[default]
    #[serde(alias = "Follow")]
    Auto,
    /// The legacy fixed-rate setting; ignored.
    Fixed,
}

/// Who holds the card's playback PCM, resolved from the kernel's `owner_pid`
/// through `/proc/<pid>/comm`. The classification follows the PCM owner, not a
/// server's presence: a DAW running on PipeWire's JACK emulation is a PipeWire
/// client and owns nothing, so the path stays PipeWire (the pipewire-jack trap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmOwner {
    /// Nobody holds the PCM (`hw_params` reads `closed`).
    Idle,
    /// `pipewire` / `pipewire-pulse`.
    PipeWire,
    /// `jackd` / `jackdbus`.
    Jack,
    /// Any other process: the DAW holds `hw:` directly.
    DirectAlsa,
    /// The PCM is open but `owner_pid` could not be resolved. Defensive only:
    /// every kernel that can run PipeWire prints `owner_pid`. The graph's Pro
    /// Audio nodes disambiguate this case in [`classify`].
    Unknown,
}

impl PcmOwner {
    /// Resolve an owner from the owning process's `comm`. `None` means the PCM
    /// is closed. Kernel `comm` is bounded to 15 characters; the server names
    /// fit.
    pub fn from_comm(comm: Option<&str>) -> Self {
        match comm {
            None => PcmOwner::Idle,
            Some(c) if c == "pipewire" || c == "pipewire-pulse" => PcmOwner::PipeWire,
            Some(c) if c == "jackd" || c == "jackdbus" => PcmOwner::Jack,
            Some(_) => PcmOwner::DirectAlsa,
        }
    }
}

/// The external PCM owner: JACK or direct ALSA. One behaviour (read the rate,
/// never write it, reapply on stream start / rate change); the labels differ
/// only in display and manual guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalOwner {
    Jack,
    Alsa,
}

/// The detected audio path with TotalControl's authority on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPath {
    /// PipeWire owns the PCM. The host stream and the graph default apply;
    /// TotalControl always uses interrupt scheduling with the cushion.
    PipeWire,
    /// JACK or a direct-ALSA DAW owns the PCM; TotalControl reads the rate and
    /// writes nothing to the clock.
    External(ExternalOwner),
    /// Nobody holds the PCM. TotalControl applies nothing and waits; it
    /// classifies when a stream opens.
    Idle,
}

impl AudioPath {
    /// Whether PipeWire owns the PCM.
    pub fn is_pipewire(self) -> bool {
        matches!(self, AudioPath::PipeWire)
    }

    /// Whether an external process (JACK or a DAW) owns the PCM.
    pub fn is_external(self) -> bool {
        matches!(self, AudioPath::External(_))
    }
}

/// Classify the path from the PCM owner and (for the defensive unknown-owner
/// case) whether the graph has Pro Audio nodes. Pure: the pipewire-jack trap
/// classifies as PipeWire because the owner is PipeWire, regardless of the
/// DAW's own "JACK" label.
pub fn classify(owner: PcmOwner, pro_nodes_present: Option<bool>) -> AudioPath {
    match owner {
        PcmOwner::Idle => AudioPath::Idle,
        PcmOwner::PipeWire => AudioPath::PipeWire,
        PcmOwner::Jack => AudioPath::External(ExternalOwner::Jack),
        PcmOwner::DirectAlsa => AudioPath::External(ExternalOwner::Alsa),
        // Defensive fallback: Pro Audio nodes present → PipeWire; PCM open but
        // no nodes → an external owner (JACK-or-ALSA, indistinguishable, one
        // behaviour). The degradation is cosmetic, not behavioural.
        PcmOwner::Unknown => match pro_nodes_present {
            Some(true) => AudioPath::PipeWire,
            _ => AudioPath::External(ExternalOwner::Alsa),
        },
    }
}

/// The presentation of a rate/quantum picker, derived from the detected path
/// and whether a conductor forces the value. `Active`: TotalControl sets
/// the value. `Grayed`: visible but read-only — a forcing conductor or an
/// external owner sets it, and the picker reports the actual value.
/// `Filler`: the row keeps its slot as a nonvisible placeholder (the rate
/// under an external clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerState {
    Active,
    Grayed,
    Filler,
}

/// The DEVICE sample-rate picker state. Editable on the internal clock
/// while no conductor forces the rate: it sets the graph default
/// `clock.rate` (and the device rate server-free while idle). PipeWire's
/// own driver stream holding the PCM open does not force the rate, so
/// the picker stays active while it is open and no client plays. A
/// forcing conductor, a JACK client or a direct-ALSA DAW sets the rate
/// while it runs, so the picker is a grayed read-only report. Under an
/// external clock the rate is not the user's to set and the row is a
/// filler.
pub fn rate_picker_state(
    path: AudioPath,
    clock_source_external: bool,
    rate_forced: bool,
) -> PickerState {
    if clock_source_external {
        return PickerState::Filler;
    }
    if path.is_external() || rate_forced {
        return PickerState::Grayed;
    }
    PickerState::Active
}

/// The engine-group quantum picker state. A forcing conductor sets the
/// quantum while it runs, so the picker is a grayed read-only report;
/// under an external owner it is the owner's period. Otherwise
/// TotalControl sets the graph default `clock.quantum`.
pub fn quantum_picker_state(path: AudioPath, quantum_forced: bool) -> PickerState {
    if path.is_external() || quantum_forced {
        PickerState::Grayed
    } else {
        PickerState::Active
    }
}

/// Whether the DEVICE group's device-path controls (clock source, pitch,
/// word clock) are shown. They are shown on every path; the clock-source
/// picker is active only while audio is stopped.
pub fn device_controls_visible(_path: AudioPath) -> bool {
    true
}

/// The device's achievable rate/quantum envelope, device-agnostic. The driver
/// is the single owner of the supported rates and the per-rate period floor;
/// the GUI fills this from the driver's reported envelope (or the mock's
/// defaults) and the pure decisions read it.
#[derive(Debug, Clone, Default)]
pub struct RateCaps {
    rates: Vec<u32>,
    /// `(rate, period_floor)` per supported rate.
    floors: Vec<(u32, u32)>,
    /// The floor for a rate the driver did not report (the mock, or an absent
    /// envelope): the driver's global `urb_frames`, else a low default.
    fallback_floor: u32,
    /// ISO transport: the pitch envelope derives from the per-band packet
    /// capacity. Interrupt transports carry no per-microframe frame ceiling.
    iso: bool,
    /// ISO packets in one URB from the driver envelope. The period floor is
    /// one URB, so this converts it back to a per-microframe capacity.
    iso_packets: u32,
}

impl RateCaps {
    pub fn new(rates: Vec<u32>, floors: Vec<(u32, u32)>, fallback_floor: u32) -> Self {
        Self {
            rates,
            floors,
            fallback_floor: fallback_floor.max(1),
            iso: false,
            iso_packets: 8,
        }
    }

    /// The device's rate envelope from the driver, when the card is present
    /// and reports one.
    pub fn for_card(card_id: &str) -> Option<Self> {
        let card = crate::pw_clock::card_number(card_id)?;
        let envelope = crate::fireface::hwdep::query_rate_envelope(card)?;
        Some(
            Self::new(
                envelope.rate_list(),
                envelope
                    .rates
                    .iter()
                    .map(|rate| (rate.rate, rate.period_floor))
                    .collect(),
                envelope.urb_frames,
            )
            .with_iso(envelope.iso)
            .with_iso_packets(envelope.iso_packets),
        )
    }

    /// Mark the transport ISO (the driver-reported envelope carries the flag).
    pub fn with_iso(mut self, iso: bool) -> Self {
        self.iso = iso;
        self
    }

    /// Set the ISO packets per URB the driver reports. The pitch ceiling is
    /// independent of the URB length; only the per-microframe capacity counts.
    pub fn with_iso_packets(mut self, packets: u32) -> Self {
        self.iso_packets = packets.max(1);
        self
    }

    /// The transport is ISO. Interrupt transports use whole-URB periods.
    pub fn is_iso(&self) -> bool {
        self.iso
    }

    /// The supported rates, in the driver's order. Empty means "use the
    /// canonical device rate list" (the mock).
    pub fn rates(&self) -> &[u32] {
        &self.rates
    }

    /// The smallest period (one URB) the driver accepts at `rate`.
    pub fn period_floor(&self, rate: u32) -> u32 {
        self.floors
            .iter()
            .find(|(r, _)| *r == rate)
            .map(|(_, f)| *f)
            .unwrap_or(self.fallback_floor)
            .max(1)
    }

    /// The increment the driver accepts above the floor. The interrupt
    /// transport accepts whole multiples of the floor; the ISO transport
    /// accepts every whole frame at or above the floor.
    pub fn period_step(&self, rate: u32) -> u32 {
        if self.iso {
            1
        } else {
            self.period_floor(rate)
        }
    }

    /// The listening stability minimum at `rate`: 1 ms, rounded up to the
    /// driver's accepted step, and never below the driver floor.
    pub fn stability_minimum(&self, rate: u32) -> u32 {
        if rate == 0 {
            return 1;
        }
        let one_ms = rate.div_ceil(1000);
        let step = self.period_step(rate).max(1);
        let rounded = one_ms.div_ceil(step) * step;
        rounded.max(self.period_floor(rate)).max(1)
    }

    /// The smallest quantum that keeps one graph cycle of slack for pitch.
    ///
    /// The graph follower's wake deadline is about one 1 ms USB period behind
    /// the driver. A quantum equal to that one period is the zero-slack corner;
    /// one further period of slack is required. The stability minimum is that
    /// 1 ms cycle rounded up to the driver's step, so the pitch-safe minimum is
    /// twice it: 96 at 48 kHz, 192 at 96 kHz and 384 at 192 kHz. Below this
    /// value varispeed can miss follower cycles and drop out.
    pub fn pitch_safe_quantum(&self, rate: u32) -> u32 {
        self.stability_minimum(rate).saturating_mul(2)
    }

    /// Whether a quantum is achievable at `rate`: at or above the driver
    /// floor and on an accepted step.
    pub fn quantum_allowed(&self, rate: u32, quantum: u32) -> bool {
        if quantum < self.period_floor(rate) {
            return false;
        }
        let step = self.period_step(rate).max(1);
        step == 1 || quantum % step == 0
    }

    /// The picker values at `rate` for an explicit user choice: the
    /// standard listening steps that the driver accepts, from the
    /// stability minimum (1 ms) upward. The pitch-safe minimum (2 ms) is
    /// included as a value but is not the floor: a user may choose the
    /// 1 ms minimum and accept the pitch warning. `policy_min`/
    /// `policy_max` are the host policy bounds; zero means no bound.
    pub fn quantum_values(&self, rate: u32, policy_min: u32, policy_max: u32) -> Vec<u32> {
        self.quantum_values_with_floor(
            rate,
            policy_min,
            policy_max,
            self.stability_minimum(rate),
        )
    }

    /// The picker values at `rate` from an explicit `floor` upward. The
    /// source-rate lock passes the pitch-safe minimum: automatic rate
    /// following carries the safe buffer, not a discretionary 1 ms choice.
    pub fn quantum_values_with_floor(
        &self,
        rate: u32,
        policy_min: u32,
        policy_max: u32,
        picker_floor: u32,
    ) -> Vec<u32> {
        const STANDARD: [u32; 11] =
            [16, 24, 32, 48, 64, 96, 128, 256, 512, 1024, 2048];
        let floor = picker_floor.max(self.period_floor(rate)).max(1);
        let pitch_safe = self.pitch_safe_quantum(rate);
        let in_policy = |q: u32| {
            self.quantum_allowed(rate, q)
                && q >= policy_min.max(floor)
                && (policy_max == 0 || q <= policy_max)
        };
        let mut values: Vec<u32> = STANDARD
            .iter()
            .copied()
            .filter(|q| in_policy(*q))
            .collect();
        for q in [floor, pitch_safe] {
            if in_policy(q) && !values.contains(&q) {
                values.push(q);
            }
        }
        values.sort_unstable();
        values.dedup();
        values
    }
}

/// The immutable snapshot the pure clock decisions read: the kernel and graph
/// observations plus TotalControl's stored intent. One source of truth per
/// fact; every decision derives from this, never re-reads the world.
#[derive(Debug, Clone)]
pub struct ClockFacts {
    /// The rate / quantum TotalControl writes as the current/default (`0` =
    /// no override), kept in the host preferences and re-applied at launch.
    pub force_rate: u32,
    pub force_quantum: u32,
    /// The live PipeWire graph clock, when readable.
    pub clock: Option<PwClock>,
    /// The card's open playback stream (kernel `hw_params`), `None` when idle.
    pub stream: Option<CardStream>,
    /// The PipeWire node that requests the rate/quantum, when one does.
    pub conductor: Option<Conductor>,
    /// The graph quantum the server actually runs (`pw-top`), when probed.
    pub graph_quantum: Option<u32>,
    /// The rate the unit reports it is set to (device state word `0x11`).
    pub device_rate: Option<u32>,
    /// Whether the device clock source is external (not Internal).
    pub clock_source_external: bool,
    /// The rate stored in the device settings (the model's sample rate).
    pub device_set_rate: u32,
    /// The device's achievable rate/quantum envelope.
    pub caps: RateCaps,
}

impl ClockFacts {
    /// Whether a host stream is open. The stream owns the rate and quantum
    /// while it runs.
    pub fn host_stream_active(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether a PipeWire node requests the graph rate/quantum.
    pub fn conductor_present(&self) -> bool {
        self.conductor.is_some()
    }

    /// Whether TotalControl may write the graph default rate/quantum: no
    /// stream, no conducting node and no live global force. A global force is
    /// a client's request (or the external-clock override, handled apart).
    pub fn tc_may_write_clock(&self) -> bool {
        self.stream.is_none()
            && self.conductor.is_none()
            && self.clock.map(|clock| clock.force_rate).unwrap_or(0) == 0
            && self.clock.map(|clock| clock.force_quantum).unwrap_or(0) == 0
    }

    /// The supported rates the GUI offers: the driver-reported envelope when
    /// present, otherwise the canonical device list (the mock).
    pub fn device_rates(&self) -> Vec<u32> {
        if self.caps.rates().is_empty() {
            DEVICE_SAMPLE_RATES.to_vec()
        } else {
            self.caps.rates().to_vec()
        }
    }

    /// The smallest graph quantum the driver can run at `rate` (one URB). The
    /// graph quantum is the ALSA period under IRQ scheduling and two periods
    /// under timer scheduling; either way the period floor is the quantum floor.
    pub fn quantum_floor(&self, rate: u32) -> u32 {
        self.caps.period_floor(rate)
    }

    /// The transport is ISO. The interrupt transport accepts whole-URB periods
    /// only; ISO accepts any period at or above the floor.
    pub fn is_iso(&self) -> bool {
        self.caps.is_iso()
    }

    /// The safe default quantum: the highest period floor across the device's
    /// supported rates. A quantum at or above it is achievable at every rate,
    /// so a rate switch never leaves an impossible default.
    pub fn safe_default_quantum(&self) -> u32 {
        self.device_rates()
            .iter()
            .map(|r| self.quantum_floor(*r))
            .max()
            .unwrap_or(1)
            .max(1)
    }

    /// The listening stability minimum at `rate`: 1 ms, rounded up to the
    /// driver's accepted step, and never below the driver floor.
    pub fn stability_minimum(&self, rate: u32) -> u32 {
        self.caps.stability_minimum(rate)
    }

    /// The value below which the listening warning is shown.
    pub fn stability_warning_below(&self, rate: u32) -> u32 {
        self.stability_minimum(rate)
    }

    /// The smallest quantum that keeps one graph cycle of slack for pitch.
    pub fn pitch_safe_quantum(&self, rate: u32) -> u32 {
        self.caps.pitch_safe_quantum(rate)
    }

    /// Whether a quantum is achievable at `rate`.
    pub fn quantum_allowed(&self, rate: u32, quantum: u32) -> bool {
        self.caps.quantum_allowed(rate, quantum)
    }

    /// The picker values at `rate`.
    pub fn quantum_values(
        &self,
        rate: u32,
        policy_min: u32,
        policy_max: u32,
    ) -> Vec<u32> {
        self.caps.quantum_values(rate, policy_min, policy_max)
    }

    /// The picker values at `rate` from an explicit floor upward.
    pub fn quantum_values_with_floor(
        &self,
        rate: u32,
        policy_min: u32,
        policy_max: u32,
        picker_floor: u32,
    ) -> Vec<u32> {
        self.caps
            .quantum_values_with_floor(rate, policy_min, policy_max, picker_floor)
    }

    /// The pitch envelope: the highest varispeed percent the transport carries
    /// at `rate`. The ISO endpoint delivers at most `max_frames` frames per
    /// microframe packet — the band's per-URB period floor divided by the URB's
    /// packet count, plus one — so the programmed clock
    /// `rate * (1 + pitch/100)` must stay at or below `8000 * max_frames`. The
    /// driver clamps every DDS write to the same ceiling (`ff_dds_clamp`); the
    /// slider offers the envelope so the displayed value is what the device
    /// runs. Non-ISO transports carry no per-microframe frame ceiling and keep
    /// the full ±5 % range.
    pub fn pitch_max_percent(&self, rate: u32) -> f32 {
        if !self.caps.iso || rate == 0 {
            return 5.0;
        }
        let band = |r: u32| if r <= 48_000 { 1 } else if r <= 96_000 { 2 } else { 4 };
        let band_floor = self
            .device_rates()
            .iter()
            .filter(|r| band(**r) == band(rate))
            .map(|r| self.quantum_floor(*r))
            .max()
            .unwrap_or_else(|| self.quantum_floor(rate));
        let packets = self.caps.iso_packets.max(1);
        // The period floor is one ISO URB: packets × frames per microframe.
        let max_frames = band_floor / packets + 1;
        let capacity = 8000 * max_frames;
        let max = (capacity as f64 / rate as f64 - 1.0) * 100.0;
        (max.min(5.0).max(0.0)) as f32
    }

    /// The zero-slack zone: the effective quantum is below the pitch-safe
    /// minimum. Nominal playback can be clean there; varispeed can miss
    /// follower cycles and silence playback. One graph cycle of slack above
    /// the 1 ms corner removes the penalty.
    pub fn zero_slack(&self, rate: u32) -> bool {
        let q = if self.force_quantum > 0 {
            self.force_quantum
        } else {
            self.graph_quantum.unwrap_or(0)
        };
        q > 0 && q < self.pitch_safe_quantum(rate)
    }

    /// The lowest quantum at `rate`: the rate's period floor. The safe default
    /// is a preference, not a lower bound.
    pub fn minimum_quantum(&self, rate: u32) -> u32 {
        self.quantum_floor(rate)
    }

    /// The graph rate as it stands: the open card stream (the running truth),
    /// else the graph clock (a force or the default), else the device's set
    /// rate.
    pub fn current_graph_rate(&self) -> u32 {
        self.stream
            .map(|stream| stream.rate)
            .filter(|rate| *rate > 0)
            .or_else(|| self.clock.map(|clock| clock.effective_rate()).filter(|rate| *rate > 0))
            .or_else(|| (self.force_rate > 0).then_some(self.force_rate))
            .unwrap_or(self.device_set_rate)
    }

    /// The graph's configured default rate (`clock.rate`): the idle value a
    /// non-conducting stream uses.
    pub fn default_graph_rate(&self) -> u32 {
        self.clock
            .map(|c| c.rate)
            .filter(|r| *r > 0)
            .unwrap_or(48_000)
    }

    /// The stored device rate: the current/default rate TotalControl uses
    /// while no stream runs. Falls back to the running graph rate.
    pub fn device_mode_rate(&self) -> u32 {
        if self.device_set_rate > 0 {
            self.device_set_rate
        } else if self.force_rate > 0 {
            self.force_rate
        } else {
            self.current_graph_rate()
        }
    }

    /// The rate TotalControl uses while idle. On the internal clock it is the
    /// stored current/default; slaved to an external clock the device's own
    /// reported rate is the authority and the readback wins.
    pub fn device_authority_rate(&self) -> u32 {
        if self.clock_source_external {
            if let Some(rate) = self.device_rate.filter(|r| *r > 0) {
                return rate;
            }
        }
        if self.force_rate > 0 {
            self.force_rate
        } else {
            self.device_mode_rate()
        }
    }

    /// The rate the device is running or about to run: the open card stream,
    /// else the graph clock, else the stored current/default, else the device
    /// set rate.
    pub fn running_rate(&self) -> u32 {
        self.stream
            .map(|stream| stream.rate)
            .filter(|rate| *rate > 0)
            .or_else(|| self.clock.map(|clock| clock.effective_rate()).filter(|rate| *rate > 0))
            .or_else(|| (self.force_rate > 0).then_some(self.force_rate))
            .or_else(|| self.device_rate.filter(|rate| *rate > 0))
            .unwrap_or(self.device_set_rate)
    }

    /// The period the scheduling cushion aligns to: the running graph quantum
    /// while a host stream owns the graph, else the user's target quantum,
    /// raised to the rate's floor. The running value is the audio truth: the
    /// stored target can lag a host stream and must not size the cushion for a
    /// period the PCM is not using.
    pub fn cushion_period(&self, rate: u32) -> u32 {
        let quantum = if self.host_stream_active() {
            self.graph_quantum
                .filter(|q| *q > 0)
                .or_else(|| self.stream.map(|s| s.period).filter(|p| *p > 0))
                .or_else(|| self.clock.map(|c| c.effective_quantum()))
                .or_else(|| (self.force_quantum > 0).then_some(self.force_quantum))
                .unwrap_or(0)
        } else {
            (self.force_quantum > 0)
                .then_some(self.force_quantum)
                .or(self.graph_quantum)
                .or_else(|| self.clock.map(|c| c.effective_quantum()))
                .unwrap_or(0)
        };
        quantum.max(self.quantum_floor(rate)).max(1)
    }

    /// The scheduling policy: interrupt scheduling with the period-aligned
    /// cushion `H = 2·P`, placed before each deliberate rate/quantum change.
    /// This is the only policy the application applies. `period_size` pins the
    /// ALSA period to `P`: the node keeps its last negotiated period as a
    /// sticky property, so a bump or a previous stream would otherwise leave
    /// the PCM at a period the policy did not choose.
    pub fn sched_policy(&self, rate: u32) -> SchedPolicy {
        let period = self.cushion_period(rate);
        SchedPolicy {
            disable_tsched: true,
            headroom: cushion_headroom(period),
            start_delay: 0,
            period_num: 32,
            period_size: period,
        }
    }

    /// The timer fallback, retained for an evidence-driven return. It is not
    /// applied by the application and has no user control.
    #[allow(dead_code)]
    pub fn timer_sched_policy(&self, rate: u32) -> SchedPolicy {
        SchedPolicy {
            disable_tsched: false,
            headroom: 336,
            start_delay: 3 * self.quantum_floor(rate),
            period_num: 16,
            // Timer scheduling serves a batch device at two ALSA periods per
            // graph cycle; leave the period to the graph.
            period_size: 0,
        }
    }

    /// The preferred graph rate under an external clock source, or `None`
    /// when the internal clock or the default already matches. TotalControl
    /// writes this as `clock.rate`; it never forces it.
    pub fn rate_authority_target(&self) -> Option<u32> {
        if !self.clock_source_external {
            return None;
        }
        let desired = self.device_authority_rate();
        if desired == 0 || self.clock.map(|c| c.rate).unwrap_or(0) == desired {
            return None;
        }
        Some(desired)
    }
}

/// The scheduling cushion: `H = 2·P`, a whole multiple of the ALSA period.
/// PipeWire's IRQ-mode wake threshold must stay period-aligned: at fractional
/// rates a non-aligned target doubles the write-skip rate and collapses the
/// ring fill. Two periods give a comfortable startup margin. This is the
/// PipeWire equivalent of the reference host's safety offset; JACK never sees
/// it (it opens the PCM directly).
pub fn cushion_headroom(period: u32) -> u32 {
    period.saturating_mul(2)
}

/// A change between two observed card rates. `None` means "no open stream";
/// the last known rate is kept across that gap so a rate switch made while the
/// stream was briefly closed is still detected when it reopens.
pub fn card_rate_changed(last: Option<u32>, current: Option<u32>) -> bool {
    matches!((last, current), (Some(old), Some(new)) if old != new)
}

/// Whether the first observed card rate differs from the rate the device
/// reported when TotalControl opened it. The common startup case: the scene is
/// applied while the card is at its old rate, then the owner opens it at a
/// different rate and the unit reloads its stored mixer.
pub fn first_rate_needs_reapply(last: Option<u32>, current: Option<u32>, model_rate: u32) -> bool {
    last.is_none() && current.is_some_and(|rate| rate != model_rate)
}

/// Whether an observed card-rate transition needs a mixer scene reapply.
pub fn rate_needs_mixer_reapply(last: Option<u32>, current: Option<u32>, model_rate: u32) -> bool {
    card_rate_changed(last, current) || first_rate_needs_reapply(last, current, model_rate)
}

/// What an engine quantum change does on the detected path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantumApply {
    /// No stream runs: write the default; the next graph start uses it.
    Default,
    /// A stream runs and TCS owns the path: run the bounded transfer now.
    Transfer,
    /// A conductor or an external owner holds the quantum: report it pending.
    Pending,
}

/// Decide how a desired quantum applies. The bounded transfer runs only for a
/// running PipeWire graph that no conductor owns; under a conductor or an
/// external owner the quantum is read-only.
pub fn quantum_apply(
    path: AudioPath,
    stream_active: bool,
    conductor_forces_quantum: bool,
) -> QuantumApply {
    if path.is_external() || conductor_forces_quantum {
        QuantumApply::Pending
    } else if stream_active {
        QuantumApply::Transfer
    } else {
        QuantumApply::Default
    }
}

/// The rate the source-rate lock forces. The lock is for a source that does not
/// conduct: a node that forces or locks the rate wins and the lock releases.
/// `None` means release.
pub fn source_lock_rate(
    enabled: bool,
    source: Option<&PlaybackSource>,
    conductors: &[Conductor],
) -> Option<u32> {
    if !enabled {
        return None;
    }
    if conductors.iter().any(|c| c.forces_rate() || c.lock_rate) {
        return None;
    }
    source.map(|source| source.rate).filter(|rate| *rate > 0)
}

/// Whether the source-rate lock must apply a global rate force.
///
/// The lock writes the source rate as the graph default. A force is needed
/// only when a running PCM is actually at another rate and TCS is not already
/// holding its own force. With no running PCM the default is enough; the next
/// stream opens at the source rate or at its own request.
pub fn source_force_needed(
    desired: u32,
    card_rate: Option<u32>,
    forced: Option<u32>,
) -> bool {
    desired > 0
        && card_rate.is_some_and(|rate| rate != desired)
        && forced != Some(desired)
}

/// The quantum an automatic rate adoption must raise a stored desired
/// quantum to: the pitch-safe minimum at the new rate. `None` when the
/// stored value is already at or above it. Automatic adoption is an owner
/// takeover, an adopted graph rate change, and a source-rate lock follow.
/// The system made that choice, so the system guarantees the safe buffer.
/// An explicit user choice stays governed by the stability minimum.
pub fn raised_quantum(caps: &RateCaps, rate: u32, current: Option<u32>) -> Option<u32> {
    if rate == 0 {
        return None;
    }
    let floor = caps.pitch_safe_quantum(rate);
    match current {
        Some(current) if current >= floor => None,
        _ => Some(floor),
    }
}

/// The stored quantum a rate change must keep.
///
/// `floor` is the stability minimum at the new rate. A stored value below it
/// is raised to it; a stored value at or above it is kept, including values
/// below the pitch-safe minimum that the user chose explicitly. `force`
/// requests the target regardless (used by the source-rate lock path);
/// `running_low` reports a running period that differs from the target.
pub fn quantum_target_for_rate_change(
    floor: u32,
    desired: Option<u32>,
    running_low: bool,
    force: bool,
) -> Option<u32> {
    let below = desired.is_none_or(|q| q < floor);
    if !force && !below && !running_low {
        return None;
    }
    Some(desired.filter(|q| *q >= floor).unwrap_or(floor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pw_clock::PcmFormat;

    fn caps_ucx() -> RateCaps {
        // The UCX envelope: per-rate period floors (one URB), 192 the highest.
        RateCaps::new(
            DEVICE_SAMPLE_RATES.to_vec(),
            vec![
                (32_000, 32), (44_100, 48), (48_000, 48), (64_000, 64),
                (88_200, 96), (96_000, 96), (128_000, 128),
                (176_400, 184), (192_000, 192),
            ],
            48,
        )
        .with_iso(true)
        .with_iso_packets(8)
    }

    fn facts() -> ClockFacts {
        ClockFacts {
            force_rate: 0,
            force_quantum: 0,
            clock: None,
            stream: None,
            conductor: None,
            graph_quantum: None,
            device_rate: None,
            clock_source_external: false,
            device_set_rate: 48_000,
            caps: caps_ucx(),
        }
    }

    // ── Classification ──────────────────────────────────────────────

    #[test]
    fn owner_from_comm_resolves_the_servers() {
        assert_eq!(PcmOwner::from_comm(None), PcmOwner::Idle);
        assert_eq!(PcmOwner::from_comm(Some("pipewire")), PcmOwner::PipeWire);
        assert_eq!(PcmOwner::from_comm(Some("pipewire-pulse")), PcmOwner::PipeWire);
        assert_eq!(PcmOwner::from_comm(Some("jackd")), PcmOwner::Jack);
        assert_eq!(PcmOwner::from_comm(Some("jackdbus")), PcmOwner::Jack);
        assert_eq!(PcmOwner::from_comm(Some("reaper")), PcmOwner::DirectAlsa);
    }

    #[test]
    fn pipewire_owner_classifies_as_pipewire() {
        assert_eq!(classify(PcmOwner::PipeWire, None), AudioPath::PipeWire);
    }

    #[test]
    fn external_owners_are_read_only_paths() {
        assert_eq!(
            classify(PcmOwner::Jack, None),
            AudioPath::External(ExternalOwner::Jack)
        );
        assert_eq!(
            classify(PcmOwner::DirectAlsa, None),
            AudioPath::External(ExternalOwner::Alsa)
        );
        assert_eq!(classify(PcmOwner::Idle, None), AudioPath::Idle);
    }

    #[test]
    fn the_pipewire_jack_trap_classifies_as_pipewire() {
        // The DAW calls itself "JACK" but runs on PipeWire's emulation, so the
        // PCM owner is pipewire. Ownership, not the server's presence, decides.
        let path = classify(PcmOwner::PipeWire, Some(true));
        assert_eq!(path, AudioPath::PipeWire);
        assert!(path.is_pipewire());
        assert!(!path.is_external());
    }

    #[test]
    fn unknown_owner_falls_back_to_the_pro_nodes() {
        assert_eq!(classify(PcmOwner::Unknown, Some(true)), AudioPath::PipeWire);
        assert!(classify(PcmOwner::Unknown, Some(false)).is_external());
        assert!(classify(PcmOwner::Unknown, None).is_external());
    }

    // ── Picker state (gray-when-owned) ──────────────────────────────

    #[test]
    fn rate_picker_is_active_while_nothing_forces_the_rate() {
        // PipeWire's own driver stream open with no client playing and
        // no forcing conductor: TotalControl sets the graph default.
        assert_eq!(
            rate_picker_state(AudioPath::PipeWire, false, false),
            PickerState::Active
        );
        assert_eq!(rate_picker_state(AudioPath::Idle, false, false), PickerState::Active);
    }

    #[test]
    fn rate_picker_is_grayed_under_a_forcing_conductor_or_an_external_owner() {
        // A forcing conductor sets the rate; the picker reports it.
        assert_eq!(
            rate_picker_state(AudioPath::PipeWire, false, true),
            PickerState::Grayed
        );
        assert_eq!(
            rate_picker_state(AudioPath::External(ExternalOwner::Jack), false, false),
            PickerState::Grayed
        );
        assert_eq!(
            rate_picker_state(AudioPath::External(ExternalOwner::Alsa), false, false),
            PickerState::Grayed
        );
    }

    #[test]
    fn rate_picker_is_a_filler_under_an_external_clock() {
        assert_eq!(
            rate_picker_state(AudioPath::PipeWire, true, false),
            PickerState::Filler
        );
        assert_eq!(
            rate_picker_state(AudioPath::External(ExternalOwner::Jack), true, true),
            PickerState::Filler
        );
    }

    #[test]
    fn quantum_picker_is_grayed_under_a_forcing_conductor_or_an_external_owner() {
        assert_eq!(
            quantum_picker_state(AudioPath::External(ExternalOwner::Jack), false),
            PickerState::Grayed
        );
        assert_eq!(
            quantum_picker_state(AudioPath::External(ExternalOwner::Alsa), false),
            PickerState::Grayed
        );
        assert_eq!(quantum_picker_state(AudioPath::PipeWire, true), PickerState::Grayed);
        assert_eq!(quantum_picker_state(AudioPath::PipeWire, false), PickerState::Active);
        assert_eq!(quantum_picker_state(AudioPath::PipeWire, false), PickerState::Active);
        assert_eq!(quantum_picker_state(AudioPath::Idle, false), PickerState::Active);
    }

    #[test]
    fn device_controls_are_shown_on_every_path() {
        // The clock source and word-clock rows are always present; the clock
        // source is active only while audio is stopped.
        assert!(device_controls_visible(AudioPath::PipeWire));
        assert!(device_controls_visible(AudioPath::Idle));
        for path in [
            AudioPath::External(ExternalOwner::Jack),
            AudioPath::External(ExternalOwner::Alsa),
        ] {
            assert!(device_controls_visible(path));
        }
    }

    // ── Quantum floor / convenience minimum ─────────────────────────

    #[test]
    fn quantum_floor_comes_from_the_envelope() {
        let f = facts();
        assert_eq!(f.quantum_floor(48_000), 48);
        assert_eq!(f.quantum_floor(176_400), 184);
        assert_eq!(f.quantum_floor(192_000), 192);
        // An unreported rate uses the fallback floor.
        assert_eq!(f.quantum_floor(22_050), 48);
    }

    #[test]
    fn safe_default_is_the_highest_floor_and_the_minimum_is_the_rate_floor() {
        let f = facts();
        assert_eq!(f.safe_default_quantum(), 192);
        // The safe default is a preference; the picker's lower bound is the
        // rate's own floor.
        assert_eq!(f.minimum_quantum(48_000), 48);
        assert_eq!(f.minimum_quantum(192_000), 192);
    }

    #[test]
    fn pitch_envelope_is_the_transport_capacity() {
        let f = facts();
        // Every rate whose +5% clock fits the band capacity keeps the full
        // range: 1x 56000, 2x 104000, 4x 200000 frames/s.
        for rate in [32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 128_000, 176_400] {
            assert_eq!(f.pitch_max_percent(rate), 5.0, "rate {rate}");
        }
        // 192k +5% programs 201600 > 200000: the ceiling is +4.1667%.
        let max = f.pitch_max_percent(192_000);
        assert!((max - 4.166667).abs() < 0.001, "192k max {max}");
        // The ceiling clock stays at or below the capacity.
        let clock = 192_000.0 * (1.0 + max as f64 / 100.0);
        assert!(clock <= 200_000.0, "ceiling clock {clock}");
        // A non-ISO transport keeps the full range at every rate.
        let mut interrupt = f.clone();
        interrupt.caps = RateCaps::new(
            interrupt.device_rates(),
            vec![(192_000, 1024)],
            48,
        );
        assert_eq!(interrupt.pitch_max_percent(192_000), 5.0);
        assert_eq!(f.pitch_max_percent(0), 5.0);
    }

    #[test]
    fn pitch_envelope_does_not_depend_on_the_urb_length() {
        // The same UCX at four ISO packets per URB: the period floors halve,
        // but the per-microframe endpoint capacity is unchanged. Deriving it
        // from the URB length without dividing by the packet count made the
        // 1x ceiling zero and pinned the slider at its right end at 0 %.
        let p4 = RateCaps::new(
            DEVICE_SAMPLE_RATES.to_vec(),
            vec![
                (32_000, 16), (44_100, 24), (48_000, 24), (64_000, 32),
                (88_200, 48), (96_000, 48), (128_000, 64),
                (176_400, 92), (192_000, 96),
            ],
            24,
        )
        .with_iso(true)
        .with_iso_packets(4);
        let mut f4 = facts();
        f4.caps = p4;
        for rate in [32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 128_000, 176_400] {
            assert_eq!(f4.pitch_max_percent(rate), 5.0, "rate {rate}");
        }
        let max = f4.pitch_max_percent(192_000);
        assert!((max - 4.166667).abs() < 0.001, "192k max {max}");
    }

    #[test]
    fn stability_minimum_is_one_ms_step_rounded() {
        let mut f = facts();
        f.caps = RateCaps::new(
            DEVICE_SAMPLE_RATES.to_vec(),
            vec![
                (32_000, 16), (44_100, 16), (48_000, 16),
                (64_000, 32), (88_200, 32), (96_000, 32),
                (128_000, 64), (176_400, 64), (192_000, 64),
            ],
            16,
        );
        assert_eq!(f.stability_minimum(48_000), 48);
        assert_eq!(f.stability_minimum(96_000), 96);
        assert_eq!(f.stability_minimum(192_000), 192);
        // 1 ms at 44.1k is 45 frames, rounded up to the 16-frame step.
        assert_eq!(f.stability_minimum(44_100), 48);
        // The UCX ISO floor is 48 at 48k, so the 1 ms value is the floor.
        let iso = facts();
        assert_eq!(iso.stability_minimum(48_000), 48);
        assert_eq!(iso.stability_minimum(96_000), 96);
        assert_eq!(iso.stability_minimum(192_000), 192);
    }

    #[test]
    fn quantum_values_start_at_the_stability_minimum() {
        let mut f = facts();
        f.caps = RateCaps::new(
            DEVICE_SAMPLE_RATES.to_vec(),
            vec![
                (32_000, 16), (44_100, 16), (48_000, 16),
                (64_000, 32), (88_200, 32), (96_000, 32),
                (128_000, 64), (176_400, 64), (192_000, 64),
            ],
            16,
        );
        // The floor is the 1 ms stability minimum; the driver floor below
        // it is not offered, but the pitch-safe 2 ms value is included.
        let at_48 = f.quantum_values(48_000, 0, 2048);
        assert_eq!(at_48.first(), Some(&48), "the 1 ms minimum: {at_48:?}");
        assert!(at_48.contains(&96), "the pitch-safe value: {at_48:?}");
        assert!(!at_48.contains(&32), "below the stability minimum: {at_48:?}");
        let at_96 = f.quantum_values(96_000, 0, 2048);
        assert_eq!(at_96.first(), Some(&96), "the 1 ms minimum: {at_96:?}");
        assert!(at_96.contains(&192), "the pitch-safe value: {at_96:?}");
        assert!(at_96.contains(&512), "the default 512: {at_96:?}");
        assert!(at_96.iter().all(|q| q % 32 == 0));
        let at_192 = f.quantum_values(192_000, 0, 2048);
        assert_eq!(at_192.first(), Some(&192), "the 1 ms minimum: {at_192:?}");
        assert!(at_192.contains(&384), "the pitch-safe value: {at_192:?}");
        assert!(at_192.contains(&256), "a legal step above the floor: {at_192:?}");
        // The driver floor itself is still a valid driver value; the picker
        // floor is host policy, not the driver limit.
        assert!(f.quantum_allowed(96_000, 32));
        assert!(!f.quantum_allowed(96_000, 48));
        // A policy maximum below the stability minimum yields no values.
        assert!(f.quantum_values(192_000, 0, 128).is_empty());
        // With an explicit pitch-safe floor (the source-rate lock), the
        // 1 ms values disappear and the picker starts at the safe value.
        let locked = f.quantum_values_with_floor(48_000, 0, 2048, 96);
        assert_eq!(locked.first(), Some(&96), "the pitch-safe floor: {locked:?}");
        assert!(!locked.contains(&48), "below the lock floor: {locked:?}");
    }

    #[test]
    fn zero_slack_is_below_the_pitch_safe_minimum() {
        let mut f = facts();
        // 48k floor 48: the 1 ms corner is zero-slack, 96 is safe.
        f.force_quantum = 48;
        assert!(f.zero_slack(48_000));
        f.force_quantum = 96;
        assert!(!f.zero_slack(48_000));
        // 192k floor 192: 256 is still zero-slack, 384 is safe.
        f.force_quantum = 256;
        assert!(f.zero_slack(192_000));
        f.force_quantum = 384;
        assert!(!f.zero_slack(192_000));
        // No force: the graph quantum decides; unknown is not warned.
        f.force_quantum = 0;
        f.graph_quantum = Some(192);
        assert!(f.zero_slack(192_000));
        f.graph_quantum = None;
        assert!(!f.zero_slack(192_000));
    }

    #[test]
    fn default_graph_rate_is_the_configured_clock_rate() {
        let mut f = facts();
        // No engine snapshot: the canonical 48 kHz default.
        assert_eq!(f.default_graph_rate(), 48_000);
        f.clock = Some(PwClock {
            rate: 44_100,
            quantum: 0,
            force_rate: 0,
            force_quantum: 0,
            min_quantum: 0,
            max_quantum: 0,
        });
        assert_eq!(f.default_graph_rate(), 44_100);
        // A missing rate falls back to the default.
        f.clock = Some(PwClock {
            rate: 0,
            quantum: 0,
            force_rate: 0,
            force_quantum: 0,
            min_quantum: 0,
            max_quantum: 0,
        });
        assert_eq!(f.default_graph_rate(), 48_000);
    }

    // ── Scheduling policy (three-tier) ──────────────────────────────

    #[test]
    fn device_policy_is_irq_plus_aligned_cushion() {
        let mut f = facts();
        f.force_quantum = 96;
        let p = f.sched_policy(48_000);
        assert!(p.disable_tsched);
        assert_eq!(p.headroom, 192); // 2·P, P = max(96, floor 48)
        assert_eq!(p.start_delay, 0);
        assert_eq!(p.period_num, 32);
        // At 176.4k the cushion tracks the higher floor.
        assert_eq!(f.sched_policy(176_400).headroom, 368); // 2·184
    }

    #[test]
    fn timer_fallback_is_retained_but_not_the_app_policy() {
        let f = facts();
        let p = f.timer_sched_policy(48_000);
        assert!(!p.disable_tsched);
        assert_eq!(p.headroom, 336);
        assert_eq!(p.start_delay, 144); // 3·floor(48k) = 3·48
        assert_eq!(p.period_num, 16);
        assert_eq!(f.timer_sched_policy(176_400).start_delay, 552); // 3·184
        // The application always applies the IRQ cushion.
        assert!(f.sched_policy(48_000).disable_tsched);
    }

    #[test]
    fn cushion_targets_the_running_graph_quantum_under_a_host_stream() {
        let mut f = facts();
        f.force_quantum = 96;
        // The stored target is not the running value while a host stream owns
        // the graph: the running graph quantum sizes the cushion and pins the
        // period. A stale stored 96 must not override a 1024 host graph.
        f.graph_quantum = Some(1024);
        f.stream = Some(CardStream { rate: 48_000, period: 1024, buffer: 32768, channels: 18, format: PcmFormat::S32Le });
        assert_eq!(f.cushion_period(48_000), 1024);
        assert_eq!(f.sched_policy(48_000).headroom, 2048);
        assert_eq!(f.sched_policy(48_000).period_size, 1024);
        // The running period is the fallback when the graph probe is missing.
        f.graph_quantum = None;
        assert_eq!(f.cushion_period(48_000), 1024);
    }

    #[test]
    fn idle_cushion_targets_the_forced_quantum_before_the_transition() {
        let mut f = facts();
        f.force_quantum = 96;
        // While idle the stored target is what the PCM will re-prepare at;
        // a stale probed graph quantum must not override it.
        f.graph_quantum = Some(64);
        assert_eq!(f.cushion_period(48_000), 96);
        assert_eq!(f.sched_policy(48_000).headroom, 192);
        assert_eq!(f.sched_policy(48_000).period_size, 96);
        // Without a target, the graph quantum raised to the floor is the
        // period.
        f.force_quantum = 0;
        f.graph_quantum = None;
        assert_eq!(f.cushion_period(48_000), 48);
        assert_eq!(f.sched_policy(48_000).period_size, 48);
    }

    // ── Rate authority ──────────────────────────────────────────────

    #[test]
    fn device_authority_prefers_the_external_readback() {
        let mut f = facts();
        f.force_rate = 48_000;
        f.clock_source_external = true;
        f.device_rate = Some(96_000);
        assert_eq!(f.device_authority_rate(), 96_000);
        // Internal clock: the stored fixed choice wins.
        f.clock_source_external = false;
        assert_eq!(f.device_authority_rate(), 48_000);
    }

    #[test]
    fn the_external_clock_targets_the_preferred_graph_default() {
        let mut f = facts();
        f.force_rate = 48_000;
        f.clock = Some(PwClock {
            rate: 48_000, quantum: 256, force_rate: 0, force_quantum: 0,
            min_quantum: 0, max_quantum: 0,
        });
        // Internal clock: the host stream/default owns the rate.
        assert_eq!(f.rate_authority_target(), None);
        // External clock: the device readback is the preferred default.
        f.clock_source_external = true;
        f.device_rate = Some(48_000);
        assert_eq!(f.rate_authority_target(), None); // default already matches
        f.device_rate = Some(96_000);
        assert_eq!(f.rate_authority_target(), Some(96_000));
        f.clock.as_mut().unwrap().rate = 96_000;
        assert_eq!(f.rate_authority_target(), None);
    }

    #[test]
    fn running_rate_prefers_the_stream_then_the_graph_then_the_stored_rate() {
        let mut f = facts();
        f.device_set_rate = 44_100;
        assert_eq!(f.running_rate(), 44_100); // the device set rate
        f.clock = Some(PwClock {
            rate: 96_000, quantum: 256, force_rate: 0, force_quantum: 0,
            min_quantum: 0, max_quantum: 0,
        });
        assert_eq!(f.running_rate(), 96_000); // the default
        f.force_rate = 192_000;
        assert_eq!(f.running_rate(), 96_000); // the default still wins
        f.stream = Some(CardStream { rate: 48_000, period: 48, buffer: 1024, channels: 18, format: PcmFormat::S32Le });
        assert_eq!(f.running_rate(), 48_000); // the running stream wins
        f.stream = None;
        f.clock.as_mut().unwrap().force_rate = 176_400;
        assert_eq!(f.running_rate(), 176_400); // a live force (a conductor)
        f.clock.as_mut().unwrap().force_rate = 0;
        f.device_rate = Some(88_200);
        assert_eq!(f.running_rate(), 96_000); // the default
    }

    #[test]
    fn tc_writes_the_clock_only_when_idle_and_unconducted() {
        let mut f = facts();
        assert!(f.tc_may_write_clock());
        f.stream = Some(CardStream { rate: 48_000, period: 48, buffer: 1024, channels: 18, format: PcmFormat::S32Le });
        assert!(!f.tc_may_write_clock());
        f.stream = None;
        f.conductor = Some(Conductor {
            node_id: 1,
            name: "Bitwig Studio".into(),
            force_rate: 48_000,
            force_quantum: 256,
            lock_rate: true,
            lock_quantum: true,
        });
        assert!(!f.tc_may_write_clock());
        f.conductor = None;
        f.clock = Some(PwClock {
            rate: 48_000, quantum: 256, force_rate: 48_000, force_quantum: 0,
            min_quantum: 0, max_quantum: 0,
        });
        assert!(!f.tc_may_write_clock());
    }

    // ── Reapply predicates ──────────────────────────────────────────

    #[test]
    fn rate_change_detection_keeps_the_last_rate_across_a_gap() {
        assert!(rate_needs_mixer_reapply(Some(48_000), Some(44_100), 48_000));
        assert!(!rate_needs_mixer_reapply(Some(48_000), Some(48_000), 48_000));
        // A brief close does not lose the switch.
        assert!(!rate_needs_mixer_reapply(Some(48_000), None, 48_000));
        assert!(rate_needs_mixer_reapply(Some(48_000), Some(96_000), 48_000));
        // First sight at a different rate than the model: the startup case.
        assert!(rate_needs_mixer_reapply(None, Some(44_100), 48_000));
        assert!(!rate_needs_mixer_reapply(None, Some(48_000), 48_000));
        assert!(!rate_needs_mixer_reapply(None, None, 48_000));
    }

    // ── Source-rate lock / quantum transfer ─────────────────────────

    fn source(rate: u32) -> PlaybackSource {
        PlaybackSource {
            node_id: 136,
            serial: 11,
            name: "DeaDBeeF Music Player".into(),
            rate,
            latency: 0,
            running: true,
        }
    }

    fn rate_conductor(force_rate: u32, lock_rate: bool) -> Conductor {
        Conductor {
            node_id: 7,
            name: "Bitwig Studio".into(),
            force_rate,
            force_quantum: 0,
            lock_rate,
            lock_quantum: false,
        }
    }

    #[test]
    fn the_source_lock_forces_the_active_source_rate() {
        let playing = source(44_100);
        assert_eq!(source_lock_rate(true, Some(&playing), &[]), Some(44_100));
        // The lock is opt-in.
        assert_eq!(source_lock_rate(false, Some(&playing), &[]), None);
        // No source or no rate: release.
        assert_eq!(source_lock_rate(true, None, &[]), None);
        let unknown = source(0);
        assert_eq!(source_lock_rate(true, Some(&unknown), &[]), None);
    }

    #[test]
    fn a_rate_conductor_wins_over_the_source_lock() {
        let playing = source(44_100);
        let force = rate_conductor(96_000, false);
        assert_eq!(source_lock_rate(true, Some(&playing), &[force]), None);
        let lock = rate_conductor(0, true);
        assert_eq!(source_lock_rate(true, Some(&playing), &[lock]), None);
        // A node that only conducts the quantum does not own the rate.
        let quantum = Conductor {
            node_id: 8,
            name: "A quantum client".into(),
            force_rate: 0,
            force_quantum: 256,
            lock_rate: false,
            lock_quantum: false,
        };
        assert_eq!(
            source_lock_rate(true, Some(&playing), &[quantum]),
            Some(44_100)
        );
    }

    #[test]
    fn a_running_stream_without_a_conductor_gets_the_quantum_transfer() {
        assert_eq!(
            quantum_apply(AudioPath::PipeWire, true, false),
            QuantumApply::Transfer
        );
        assert_eq!(
            quantum_apply(AudioPath::PipeWire, false, false),
            QuantumApply::Default
        );
        // A conductor owns the quantum.
        assert_eq!(
            quantum_apply(AudioPath::PipeWire, true, true),
            QuantumApply::Pending
        );
        // An external owner owns the period.
        assert_eq!(
            quantum_apply(AudioPath::External(ExternalOwner::Jack), false, false),
            QuantumApply::Pending
        );
        assert_eq!(
            quantum_apply(AudioPath::External(ExternalOwner::Alsa), true, false),
            QuantumApply::Pending
        );
    }

    #[test]
    fn the_pitch_safe_quantum_is_two_graph_cycles() {
        let caps = caps_ucx();
        // The 1 ms cycle is 48/96/192; one cycle of slack doubles it.
        assert_eq!(caps.stability_minimum(48_000), 48);
        assert_eq!(caps.stability_minimum(96_000), 96);
        assert_eq!(caps.stability_minimum(192_000), 192);
        assert_eq!(caps.pitch_safe_quantum(48_000), 96);
        assert_eq!(caps.pitch_safe_quantum(96_000), 192);
        assert_eq!(caps.pitch_safe_quantum(192_000), 384);
        // The pitch-safe value is valid at every supported rate.
        for rate in DEVICE_SAMPLE_RATES {
            let safe = caps.pitch_safe_quantum(rate);
            assert!(caps.quantum_allowed(rate, safe), "{rate}: {safe}");
        }
    }

    #[test]
    fn a_rate_change_raises_a_below_safe_desired_quantum() {
        let caps = caps_ucx();
        // 96 at 48k is the 2 ms minimum; at 192k it must become 384.
        assert_eq!(raised_quantum(&caps, 48_000, Some(96)), None);
        assert_eq!(raised_quantum(&caps, 192_000, Some(96)), Some(384));
        // Automatic adoption clears the pitch-safe floor, not merely the
        // 1 ms stability floor: 256 at 192k (above stability, below safe)
        // is raised.
        assert_eq!(raised_quantum(&caps, 192_000, Some(256)), Some(384));
        // Nothing stored: the pitch-safe minimum.
        assert_eq!(raised_quantum(&caps, 96_000, None), Some(192));
        // Already safe values are kept.
        assert_eq!(raised_quantum(&caps, 192_000, Some(512)), None);
        assert_eq!(raised_quantum(&caps, 0, Some(96)), None);
    }

    #[test]
    fn a_rate_change_reprepares_even_at_an_unchanged_quantum() {
        // Down-switch 192k -> 96k: the carried-over 384 already satisfies the
        // 192 minimum, but the transfer must run at the unchanged value to
        // reset the stream converters. Without it the audio arrived chopped.
        assert_eq!(
            quantum_target_for_rate_change(192, Some(384), false, true),
            Some(384)
        );
        // No rate change, nothing below the minimum, period healthy: settle.
        assert_eq!(
            quantum_target_for_rate_change(192, Some(384), false, false),
            None
        );
        // Below the minimum: raise with or without a rate change.
        assert_eq!(
            quantum_target_for_rate_change(384, Some(192), false, false),
            Some(384)
        );
        assert_eq!(
            quantum_target_for_rate_change(384, Some(192), false, true),
            Some(384)
        );
        // A running period below the minimum re-prepares at the stored value.
        assert_eq!(
            quantum_target_for_rate_change(192, Some(256), true, false),
            Some(256)
        );
        // Nothing stored: the pitch-safe minimum.
        assert_eq!(
            quantum_target_for_rate_change(192, None, false, false),
            Some(192)
        );
    }

    #[test]
    fn the_source_lock_forces_only_a_running_pcm_at_another_rate() {
        // A running PCM at another rate, no force yet: force it.
        assert!(source_force_needed(44_100, Some(48_000), None));
        // The card already runs at the source rate: no force.
        assert!(!source_force_needed(44_100, Some(44_100), None));
        // No running PCM: the default is enough; a force cannot act.
        assert!(!source_force_needed(44_100, None, None));
        // TCS already holds the force for this rate.
        assert!(!source_force_needed(44_100, Some(48_000), Some(44_100)));
        // A force for an older source rate is replaced.
        assert!(source_force_needed(44_100, Some(48_000), Some(96_000)));
        // No source rate: nothing to force.
        assert!(!source_force_needed(0, Some(48_000), None));
    }
}
