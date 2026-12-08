//! The live host audio engine as the settings window reports it.
//!
//! The mixer GUI observes the same kernel and PipeWire facts.  The settings
//! window reads them directly so its Audio Config tab shows the engine that is
//! running now, without opening the device.

use totalcontrol_core::audio_path::{self, AudioPath, ExternalOwner, PcmOwner, RateCaps};
use totalcontrol_core::pw_clock::{
    self, CardStream, Conductor, PcmStatus, PwClock, DEVICE_SAMPLE_RATES,
};

/// One reading of the host audio path.
#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub path: AudioPath,
    pub owner: PcmOwner,
    pub owner_name: Option<String>,
    pub clock: Option<PwClock>,
    pub stream: Option<CardStream>,
    pub conductor: Option<Conductor>,
    pub status: Option<PcmStatus>,
    /// The driver's period floor and step per rate.
    pub caps: RateCaps,
}

impl EngineSnapshot {
    /// Read the current engine facts.  `card_id` is the served unit's ALSA
    /// card id; without one only the PipeWire graph is read.
    pub fn read(card_id: Option<&str>) -> Self {
        let clock = pw_clock::read();
        let status = card_id.and_then(pw_clock::card_pcm_status);
        let owner_name = status
            .as_ref()
            .and_then(|status| status.owner_pid)
            .and_then(pw_clock::process_comm);
        let owner = PcmOwner::from_comm(owner_name.as_deref());
        // The Pro Audio nodes disambiguate an owner the kernel could not
        // name.  Reading them runs `pw-dump`, so only ask when needed.
        let pro_nodes = (owner == PcmOwner::Unknown)
            .then(|| pw_clock::fireface_pro_node_ids().is_some());
        let path = audio_path::classify(owner, pro_nodes);
        let stream = card_id.and_then(pw_clock::card_stream);
        let caps = card_id
            .and_then(pw_clock::card_number)
            .and_then(totalcontrol_core::fireface::hwdep::query_rate_envelope)
            .map(|env| {
                RateCaps::new(
                    env.rate_list(),
                    env.rates.iter().map(|r| (r.rate, r.period_floor)).collect(),
                    env.urb_frames,
                )
                .with_iso(env.iso)
                .with_iso_packets(env.iso_packets)
            })
            .unwrap_or_else(|| {
                RateCaps::new(
                    DEVICE_SAMPLE_RATES.to_vec(),
                    Vec::new(),
                    pw_clock::driver_period_floor().unwrap_or(16),
                )
            });
        let conductor = if clock.is_some() || path.is_pipewire() {
            let rate = clock
                .as_ref()
                .map(PwClock::effective_rate)
                .or_else(|| stream.map(|stream| stream.rate))
                .unwrap_or(0);
            let quantum = clock
                .as_ref()
                .map(PwClock::effective_quantum)
                .or_else(|| stream.map(|stream| stream.period))
                .unwrap_or(0);
            pw_clock::conductors()
                .and_then(|list| pw_clock::select_conductor(&list, rate, quantum))
        } else {
            None
        };
        Self {
            path,
            owner,
            owner_name,
            clock,
            stream,
            conductor,
            status,
            caps,
        }
    }

    /// The driver floor at `rate`.
    pub fn period_floor(&self, rate: u32) -> u32 {
        self.caps.period_floor(rate)
    }

    /// The listening stability minimum at `rate`.
    pub fn stability_minimum(&self, rate: u32) -> u32 {
        self.caps.stability_minimum(rate)
    }

    /// The selectable quantum/period values at `rate`.
    pub fn quantum_values(
        &self,
        rate: u32,
        policy_min: u32,
        policy_max: u32,
    ) -> Vec<u32> {
        self.caps.quantum_values(rate, policy_min, policy_max)
    }

    /// The section heading, in the same form as the mixer GUI.
    pub fn name(&self) -> String {
        if let AudioPath::External(owner) = self.path {
            return match owner {
                ExternalOwner::Jack => "AUDIO ENGINE \u{00b7} JACK".into(),
                ExternalOwner::Alsa => "AUDIO ENGINE \u{00b7} ALSA".into(),
            };
        }
        if let Some(conductor) = &self.conductor {
            return format!("AUDIO ENGINE \u{00b7} {}", conductor.name);
        }
        "AUDIO ENGINE \u{00b7} PIPEWIRE".into()
    }

    /// PipeWire is absent and no external process holds the card.
    pub fn pipewire_missing(&self) -> bool {
        self.clock.is_none() && !self.path.is_external() && self.conductor.is_none()
    }

    /// The graph rate: the force when one is set, else the graph default.
    pub fn graph_rate(&self) -> u32 {
        self.clock
            .as_ref()
            .map(PwClock::effective_rate)
            .filter(|rate| *rate > 0)
            .or_else(|| self.stream.map(|stream| stream.rate))
            .unwrap_or(0)
    }

    /// The graph quantum: the force when one is set, else the graph default.
    pub fn graph_quantum(&self) -> u32 {
        self.clock
            .as_ref()
            .map(PwClock::effective_quantum)
            .filter(|quantum| *quantum > 0)
            .or_else(|| self.stream.map(|stream| stream.period))
            .unwrap_or(0)
    }

    /// One graph quantum in milliseconds.
    pub fn graph_latency_ms(&self) -> f32 {
        let rate = self.graph_rate();
        if rate == 0 {
            return 0.0;
        }
        self.graph_quantum() as f32 * 1000.0 / rate as f32
    }

    /// A host stream or an external owner holds the card.
    pub fn audio_running(&self) -> bool {
        self.stream.is_some() || self.owner != PcmOwner::Idle
    }

    /// A stream sets the rate and quantum while it runs.
    pub fn host_stream(&self) -> bool {
        self.stream.is_some() || self.conductor.is_some()
    }

    /// The process that holds the card, for a read-only report.
    pub fn owner_label(&self) -> String {
        match self.owner {
            PcmOwner::Idle => "\u{2014}".into(),
            PcmOwner::PipeWire => "PipeWire".into(),
            PcmOwner::Jack => "JACK".into(),
            PcmOwner::DirectAlsa => self
                .owner_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Direct ALSA".into()),
            PcmOwner::Unknown => self
                .owner_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "\u{2014}".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EngineSnapshot;
    use totalcontrol_core::audio_path::{AudioPath, ExternalOwner, PcmOwner, RateCaps};
    use totalcontrol_core::pw_clock::{CardStream, PcmFormat, PwClock};

    fn snapshot() -> EngineSnapshot {
        EngineSnapshot {
            path: AudioPath::PipeWire,
            owner: PcmOwner::PipeWire,
            owner_name: Some("pipewire".into()),
            clock: Some(PwClock {
                rate: 48_000,
                quantum: 64,
                force_rate: 0,
                force_quantum: 0,
                min_quantum: 0,
                max_quantum: 0,
            }),
            stream: Some(CardStream {
                rate: 48_000,
                period: 32,
                buffer: 64,
                channels: 8,
                format: PcmFormat::default(),
            }),
            conductor: None,
            status: None,
            caps: RateCaps::default(),
        }
    }

    #[test]
    fn the_engine_reads_the_graph_authority() {
        let engine = snapshot();
        assert_eq!(engine.name(), "AUDIO ENGINE \u{00b7} PIPEWIRE");
        assert_eq!(engine.graph_rate(), 48_000);
        assert_eq!(engine.graph_quantum(), 64);
        assert!((engine.graph_latency_ms() - 1.333_333_4).abs() < 0.001);
        assert!(engine.audio_running());
        assert!(engine.host_stream());
        assert_eq!(engine.owner_label(), "PipeWire");
    }

    #[test]
    fn an_external_owner_names_its_engine() {
        let mut engine = snapshot();
        engine.path = AudioPath::External(ExternalOwner::Jack);
        engine.owner = PcmOwner::Jack;
        engine.owner_name = Some("jackd".into());
        assert_eq!(engine.name(), "AUDIO ENGINE \u{00b7} JACK");
        assert!(engine.audio_running());
        assert_eq!(engine.owner_label(), "JACK");
    }

    #[test]
    fn an_idle_card_is_not_an_audio_stream() {
        let mut engine = snapshot();
        engine.owner = PcmOwner::Idle;
        engine.owner_name = None;
        engine.stream = None;
        engine.clock = None;
        engine.path = AudioPath::Idle;
        assert!(!engine.audio_running());
        assert!(!engine.host_stream());
        assert!(engine.pipewire_missing());
        assert_eq!(engine.owner_label(), "\u{2014}");
    }
}
