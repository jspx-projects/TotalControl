//! Device profiles for the mixer-state model.
//!
//! The profile supplies the stable channel identities, channel kinds, matrix
//! shape and monitor paths. It does not serve state and does not open a
//! device. The UCX profile is the first concrete instance.

#![allow(dead_code)]

use totalcontrol_core::capabilities::DeviceCapabilities;
use totalcontrol_core::presets::Block5Table;
use totalcontrol_core::RmeDevice;
use totalcontrol_core::profile::{
    GlobalControl, GlobalSet, HostConnection, LayoutSpec, MeterLayout, MeterSpec, Operation,
    OperationSet, PreampSpec, ProfileId, ReadPolicy, Requirements, RoutingMode,
};

use crate::mixer_model::{
    ChannelId, ChannelKind, Destination, DigitalTransport, Family, FieldId, MatrixTopology,
    MonitorPath, PathId,
};

/// One channel in a device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelSpec {
    pub id: ChannelId,
    pub kind: ChannelKind,
    pub name: &'static str,
    pub present: bool,
}

/// One monitor path in a device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorPathSpec {
    pub id: PathId,
    pub name: &'static str,
}

/// Whether the host can read the current value from the unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    No,
    /// Read with a request, dump or direct register read.
    Request,
    /// Reported only as a live event, not as a current snapshot.
    Live,
}

/// Whether the unit retains the value across power-off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    No,
    Yes,
    Unknown,
}

/// The read surface that reports the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadPath {
    None,
    /// The requested UCX state dump.
    Dump,
    /// An EP0 vendor request.
    Vendor(u8),
    /// A live `0x8d`/`0x8b` event.
    Live,
}

/// The state facts of one field in one device profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateFacts {
    pub writable: bool,
    pub readable: Readable,
    pub stored: Stored,
    pub read_path: ReadPath,
}

impl StateFacts {
    /// A host setting that is not read from the unit.
    pub const fn host() -> Self {
        Self {
            writable: true,
            readable: Readable::No,
            stored: Stored::No,
            read_path: ReadPath::None,
        }
    }

    pub const fn dump() -> Self {
        Self {
            writable: true,
            readable: Readable::Request,
            stored: Stored::Yes,
            read_path: ReadPath::Dump,
        }
    }

    pub const fn vendor(request: u8) -> Self {
        Self {
            writable: true,
            readable: Readable::Request,
            stored: Stored::Yes,
            read_path: ReadPath::Vendor(request),
        }
    }

    pub const fn live() -> Self {
        Self {
            writable: true,
            readable: Readable::Live,
            stored: Stored::Unknown,
            read_path: ReadPath::Live,
        }
    }

    /// A device-written value with no host readback.
    pub const fn hidden() -> Self {
        Self {
            writable: true,
            readable: Readable::No,
            stored: Stored::Unknown,
            read_path: ReadPath::None,
        }
    }

    /// A field the model does not expose on this device.
    pub const fn absent() -> Self {
        Self {
            writable: false,
            readable: Readable::No,
            stored: Stored::No,
            read_path: ReadPath::None,
        }
    }

    /// Whether the profile offers an on-request value for a startup compare.
    ///
    /// A live-only field is readable for reconciliation, but it has no
    /// current value at connect and is not a startup mismatch candidate.
    pub const fn comparable(&self) -> bool {
        matches!(self.readable, Readable::Request)
    }
}

/// One field row in a device profile's state table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateSpec {
    pub field: FieldId,
    /// `None` applies to every family; `Some` narrows one family.
    pub family: Option<Family>,
    pub facts: StateFacts,
}

const fn dump(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::dump(),
    }
}

const fn vendor(field: FieldId, family: Option<Family>, request: u8) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::vendor(request),
    }
}

const fn live(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::live(),
    }
}

const fn hidden(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::hidden(),
    }
}

const fn absent(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::absent(),
    }
}

const fn host(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts::host(),
    }
}

const fn write_only(field: FieldId, family: Option<Family>) -> StateSpec {
    StateSpec {
        field,
        family,
        facts: StateFacts {
            writable: true,
            readable: Readable::No,
            stored: Stored::No,
            read_path: ReadPath::None,
        },
    }
}

/// The model-specific data behind the mixer state.
#[derive(Clone, Copy, Debug)]
pub struct DeviceProfile {
    pub model: &'static str,
    /// Host connection to the computer.
    pub connection: HostConnection,
    pub channels: &'static [ChannelSpec],
    pub matrix: MatrixTopology,
    pub monitor: &'static [MonitorPathSpec],
    /// Output channels in TotalMix display-row order.
    pub output_display_order: &'static [ChannelId],
    pub routing: RoutingMode,
    pub input_ops: OperationSet,
    pub playback_ops: OperationSet,
    pub output_ops: OperationSet,
    pub globals: GlobalSet,
    pub clock_sources: &'static [&'static str],
    pub preamps: &'static [PreampSpec],
    pub meters: MeterSpec,
    pub layout: LayoutSpec,
    pub device_layout: Option<u32>,
    pub main_display_pairs: Option<usize>,
    pub requires: Requirements,
    pub block5: &'static [Block5Table],
    pub phase_without_eq: bool,
    pub channel_width: bool,
    pub dsp: bool,
    /// Record-arm writes are accepted (the record-arm feature gate).
    pub record_arm: bool,
    /// Output balance is derived from the two channel volumes instead
    /// of read from a balance register (mirrors the core profile).
    pub balance_derived: bool,
    /// Per-field readable, stored and writable facts.
    pub state: &'static [StateSpec],
}

/// The output pairs the Main display scans at one sample rate.
///
/// `cell_helper_a` uses the presence row the device layout selects.  The UCX
/// row has one entry per present output pair: nine at 1x, seven at 2x and six
/// at 4x.  The present channel set carries the same rate rule, so the Main
/// display follows it instead of one fixed captured layout.
pub fn main_display_pairs(profile: &DeviceProfile, sample_rate: u32) -> usize {
    let outputs = present_channels(profile, sample_rate)
        .iter()
        .filter(|channel| channel.family == Family::Output)
        .count();
    (outputs / 2).max(1)
}

/// The channels present at one sample rate.
///
/// The optical port carries six ADAT channels named ADAT 3..8.  At 2x the last
/// four are absent; at 4x all six are absent.  The SPDIF pair stays present.
pub fn present_channels(profile: &DeviceProfile, sample_rate: u32) -> Vec<ChannelId> {
    let adat_limit: u32 = if sample_rate >= 176_400 {
        2
    } else if sample_rate >= 88_200 {
        4
    } else {
        8
    };
    let keep_lanes = adat_limit.saturating_sub(2) as u16;
    profile
        .channels
        .iter()
        .filter(|channel| {
            !matches!(
                channel.kind,
                ChannelKind::Digital(DigitalTransport::Adat)
            ) || channel.id.lane < 2 + keep_lanes
        })
        .map(|channel| channel.id)
        .collect()
}

impl DeviceProfile {
    /// The readable, stored and writable facts for one field.
    ///
    /// A family-specific row wins over an all-family row. A field with no
    /// row is host state: writable, not readable and not device-stored.
    pub fn state(&self, field: FieldId, family: Family) -> StateFacts {
        self.state
            .iter()
            .find(|spec| {
                spec.field == field
                    && match spec.family {
                        Some(row_family) => row_family == family,
                        None => true,
                    }
            })
            .map(|spec| spec.facts)
            .unwrap_or_else(StateFacts::host)
    }

    /// Derive the backend-facing capability view from the profile data.
    /// This mirrors the core profile derivation so the two stay comparable.
    pub fn capabilities(&self) -> DeviceCapabilities {
        let has_input = |operation| self.input_ops.contains(operation);
        let has_playback = |operation| self.playback_ops.contains(operation);
        let has_output = |operation| self.output_ops.contains(operation);
        let has_global = |control| self.globals.contains(control);
        DeviceCapabilities {
            protocol_features: self.dsp,
            eq: has_input(Operation::Eq) || has_output(Operation::Eq),
            low_cut: has_input(Operation::LowCut) || has_output(Operation::LowCut),
            loopback: has_output(Operation::Loopback),
            no_trim: has_output(Operation::NoTrim),
            record_arm: self.record_arm,
            talkback: has_global(GlobalControl::Talkback),
            dim: has_global(GlobalControl::Dim),
            speaker_b: has_global(GlobalControl::SpeakerB),
            cue: has_output(Operation::Cue),
            control_room: has_global(GlobalControl::Dim)
                || has_global(GlobalControl::Talkback)
                || has_global(GlobalControl::SpeakerB),
            phase: has_input(Operation::Phase),
            phase_without_eq: self.phase_without_eq,
            output_phase: has_output(Operation::Phase),
            output_balance: has_output(Operation::Balance),
            output_balance_derived: self.balance_derived,
            // One source of truth: the core profile table row for this
            // model (generic-audit I6). No second count lives here.
            midi_ports: totalcontrol_core::profiles::by_model_name(self.model)
                .map(|profile| profile.midi_ports)
                .unwrap_or(0),
            stereo_split: has_input(Operation::Link)
                || has_playback(Operation::Link)
                || has_output(Operation::Link),
            matrix_cells: self.routing == RoutingMode::Cell,
            class_compliant: false,
            input_phantom: self.preamps.iter().any(|preamp| preamp.phantom),
            input_pad: self.preamps.iter().any(|preamp| preamp.pad),
            input_level: self.preamps.iter().any(|preamp| preamp.level),
            input_autoset: self.preamps.iter().any(|preamp| preamp.autoset),
            dynamics: has_input(Operation::Dynamics) || has_output(Operation::Dynamics),
            fx: has_input(Operation::FxSend)
                && has_playback(Operation::FxSend)
                && has_output(Operation::FxReturn),
            pitch: has_global(GlobalControl::Pitch),
            width: (has_input(Operation::Width) || has_playback(Operation::Width))
                && !self.channel_width,
            channel_width: self.channel_width,
            ms_proc: has_input(Operation::Ms) || has_playback(Operation::Ms),
            an12: has_global(GlobalControl::An12Link),
            input_link: false,
            eq_for_record: has_global(GlobalControl::EqForRecord),
            optical_out: has_global(GlobalControl::OpticalFormat),
            word_clock_termination: has_global(GlobalControl::WordClockTermination),
        }
    }
}

const ANALOG_1_2: u16 = 1;
const ANALOG_3_4: u16 = 2;
const ANALOG_5_6: u16 = 3;
const ANALOG_7_8: u16 = 4;
const COAXIAL: u16 = 5;
const OPTICAL: u16 = 6;

const fn input(port: u16, lane: u16, kind: ChannelKind, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Input, port, lane),
        kind,
        name,
        present: true,
    }
}

const fn playback(port: u16, lane: u16, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Playback, port, lane),
        kind: ChannelKind::Software,
        name,
        present: true,
    }
}

const fn output(port: u16, lane: u16, kind: ChannelKind, name: &'static str) -> ChannelSpec {
    ChannelSpec {
        id: ChannelId::new(Family::Output, port, lane),
        kind,
        name,
        present: true,
    }
}

/// The UCX channels in TotalMix row order. The output row is AN, PH, SPDIF,
/// AS, ADAT; the internal device model is separate.
pub static UCX_CHANNELS: &[ChannelSpec] = &[
    // Inputs.
    input(ANALOG_1_2, 0, ChannelKind::MicPreamp, "Mic 1"),
    input(ANALOG_1_2, 1, ChannelKind::MicPreamp, "Mic 2"),
    input(ANALOG_3_4, 0, ChannelKind::Instrument, "AN 3"),
    input(ANALOG_3_4, 1, ChannelKind::Instrument, "AN 4"),
    input(ANALOG_5_6, 0, ChannelKind::Line, "AN 5"),
    input(ANALOG_5_6, 1, ChannelKind::Line, "AN 6"),
    input(ANALOG_7_8, 0, ChannelKind::Line, "AN 7"),
    input(ANALOG_7_8, 1, ChannelKind::Line, "AN 8"),
    input(COAXIAL, 0, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF L"),
    input(COAXIAL, 1, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF R"),
    input(OPTICAL, 0, ChannelKind::Digital(DigitalTransport::Adat), "AS 1"),
    input(OPTICAL, 1, ChannelKind::Digital(DigitalTransport::Adat), "AS 2"),
    input(OPTICAL, 2, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 3"),
    input(OPTICAL, 3, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 4"),
    input(OPTICAL, 4, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 5"),
    input(OPTICAL, 5, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 6"),
    input(OPTICAL, 6, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 7"),
    input(OPTICAL, 7, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 8"),
    // Software playback.
    playback(ANALOG_1_2, 0, "AN 1"),
    playback(ANALOG_1_2, 1, "AN 2"),
    playback(ANALOG_3_4, 0, "AN 3"),
    playback(ANALOG_3_4, 1, "AN 4"),
    playback(ANALOG_5_6, 0, "AN 5"),
    playback(ANALOG_5_6, 1, "AN 6"),
    playback(ANALOG_7_8, 0, "PH 7"),
    playback(ANALOG_7_8, 1, "PH 8"),
    playback(COAXIAL, 0, "SPDIF L"),
    playback(COAXIAL, 1, "SPDIF R"),
    playback(OPTICAL, 0, "AS 1"),
    playback(OPTICAL, 1, "AS 2"),
    playback(OPTICAL, 2, "ADAT 3"),
    playback(OPTICAL, 3, "ADAT 4"),
    playback(OPTICAL, 4, "ADAT 5"),
    playback(OPTICAL, 5, "ADAT 6"),
    playback(OPTICAL, 6, "ADAT 7"),
    playback(OPTICAL, 7, "ADAT 8"),
    // Hardware outputs in TotalMix row order.
    output(ANALOG_1_2, 0, ChannelKind::Line, "AN 1"),
    output(ANALOG_1_2, 1, ChannelKind::Line, "AN 2"),
    output(ANALOG_3_4, 0, ChannelKind::Line, "AN 3"),
    output(ANALOG_3_4, 1, ChannelKind::Line, "AN 4"),
    output(ANALOG_5_6, 0, ChannelKind::Line, "AN 5"),
    output(ANALOG_5_6, 1, ChannelKind::Line, "AN 6"),
    output(ANALOG_7_8, 0, ChannelKind::Phones, "PH 7"),
    output(ANALOG_7_8, 1, ChannelKind::Phones, "PH 8"),
    output(COAXIAL, 0, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF L"),
    output(COAXIAL, 1, ChannelKind::Digital(DigitalTransport::Spdif), "SPDIF R"),
    output(OPTICAL, 0, ChannelKind::Digital(DigitalTransport::Adat), "AS 1"),
    output(OPTICAL, 1, ChannelKind::Digital(DigitalTransport::Adat), "AS 2"),
    output(OPTICAL, 2, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 3"),
    output(OPTICAL, 3, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 4"),
    output(OPTICAL, 4, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 5"),
    output(OPTICAL, 5, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 6"),
    output(OPTICAL, 6, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 7"),
    output(OPTICAL, 7, ChannelKind::Digital(DigitalTransport::Adat), "ADAT 8"),
];

const UCX_INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Phase,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Eq,
        Operation::LowCut,
        Operation::Dynamics,
        Operation::FxSend,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Instrument,
        Operation::Level,
        Operation::Autoset,
    ],
    &[Operation::Gain],
);

const UCX_PLAYBACK_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::FxSend,
        Operation::Width,
        Operation::Ms,
    ],
    &[],
);

const UCX_OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Mute,
        Operation::Balance,
        Operation::Phase,
        Operation::Link,
        Operation::Eq,
        Operation::LowCut,
        Operation::Dynamics,
        Operation::FxReturn,
        Operation::NoTrim,
        Operation::Loopback,
        Operation::TalkbackReceive,
        Operation::Cue,
        Operation::RefLevel,
    ],
    &[Operation::Volume, Operation::Balance],
);

const UCX_GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::WordClockTermination,
        GlobalControl::EqForRecord,
        GlobalControl::Talkback,
        GlobalControl::Dim,
        GlobalControl::SpeakerB,
        GlobalControl::Mono,
        GlobalControl::Pitch,
    ],
    &[],
);

const UCX_PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: 65.0,
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: 65.0,
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: true,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: 12.0,
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: true,
        level: true,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: 12.0,
        gain_step: 0.5,
        phantom: false,
        pad: false,
        instrument: true,
        level: true,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const UCX_METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UcxIf1,
    hardware: true,
    playback: true,
};

const UCX_LAYOUT: LayoutSpec = LayoutSpec { template: "fx" };

const UCX_REQUIRES: Requirements = Requirements {
    min_inputs: 18,
    min_outputs: 18,
    min_playback: 18,
    meter_len: Some(244),
};

const UC_INPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Phase,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Width,
        Operation::Ms,
        Operation::Gain,
        Operation::Phantom,
        Operation::Pad,
        Operation::Instrument,
    ],
    &[Operation::Gain],
);

const UC_PLAYBACK_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Send,
        Operation::Routing,
        Operation::Pan,
        Operation::Mute,
        Operation::Solo,
        Operation::Trim,
        Operation::Name,
        Operation::Link,
        Operation::Width,
        Operation::Ms,
    ],
    &[],
);

const UC_OUTPUT_OPS: OperationSet = OperationSet::new(
    &[
        Operation::Volume,
        Operation::Mute,
        Operation::Balance,
        Operation::Phase,
        Operation::Link,
        Operation::NoTrim,
        Operation::Loopback,
        Operation::TalkbackReceive,
        Operation::Cue,
    ],
    &[Operation::Volume, Operation::Balance],
);

const UC_GLOBALS: GlobalSet = GlobalSet::new(
    &[
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::WordClockTermination,
        GlobalControl::Talkback,
        GlobalControl::Dim,
        GlobalControl::SpeakerB,
        GlobalControl::Mono,
        GlobalControl::Pitch,
    ],
    &[],
);

const UC_PREAMPS: &[PreampSpec] = &[
    PreampSpec {
        input: 0,
        gain_min: 0.0,
        gain_max: 65.0,
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 1,
        gain_min: 0.0,
        gain_max: 65.0,
        gain_step: 1.0,
        phantom: true,
        pad: false,
        instrument: false,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 2,
        gain_min: 0.0,
        gain_max: 18.0,
        gain_step: 0.5,
        phantom: false,
        pad: true,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
    PreampSpec {
        input: 3,
        gain_min: 0.0,
        gain_max: 18.0,
        gain_step: 0.5,
        phantom: false,
        pad: true,
        instrument: true,
        level: false,
        autoset: false,
        read: ReadPolicy::Device,
    },
];

const UC_METERS: MeterSpec = MeterSpec {
    layout: MeterLayout::UcClass1,
    hardware: true,
    playback: false,
};

const UC_LAYOUT: LayoutSpec = LayoutSpec { template: "no-fx" };

const UC_REQUIRES: Requirements = Requirements {
    min_inputs: 18,
    min_outputs: 18,
    min_playback: 18,
    meter_len: Some(324),
};

static UCX_MONITOR: &[MonitorPathSpec] = &[
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Main,
            index: 0,
        },
        name: "Main",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::MainB,
            index: 0,
        },
        name: "Main B",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Phones,
            index: 0,
        },
        name: "Phones 1",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Phones,
            index: 1,
        },
        name: "Phones 2",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Phones,
            index: 2,
        },
        name: "Phones 3",
    },
    MonitorPathSpec {
        id: PathId {
            kind: MonitorPath::Phones,
            index: 3,
        },
        name: "Phones 4",
    },
];

static UCX_OUTPUT_ROW: &[ChannelId] = &[
    ChannelId::new(Family::Output, ANALOG_1_2, 0),
    ChannelId::new(Family::Output, ANALOG_1_2, 1),
    ChannelId::new(Family::Output, ANALOG_3_4, 0),
    ChannelId::new(Family::Output, ANALOG_3_4, 1),
    ChannelId::new(Family::Output, ANALOG_5_6, 0),
    ChannelId::new(Family::Output, ANALOG_5_6, 1),
    ChannelId::new(Family::Output, ANALOG_7_8, 0),
    ChannelId::new(Family::Output, ANALOG_7_8, 1),
    ChannelId::new(Family::Output, COAXIAL, 0),
    ChannelId::new(Family::Output, COAXIAL, 1),
    ChannelId::new(Family::Output, OPTICAL, 0),
    ChannelId::new(Family::Output, OPTICAL, 1),
    ChannelId::new(Family::Output, OPTICAL, 2),
    ChannelId::new(Family::Output, OPTICAL, 3),
    ChannelId::new(Family::Output, OPTICAL, 4),
    ChannelId::new(Family::Output, OPTICAL, 5),
    ChannelId::new(Family::Output, OPTICAL, 6),
    ChannelId::new(Family::Output, OPTICAL, 7),
];

static UCX_STATE: &[StateSpec] = &[
    // Input channel and preamp, all reported by the requested dump.
    dump(FieldId::Mute, Some(Family::Input)),
    dump(FieldId::Link, Some(Family::Input)),
    dump(FieldId::PreampGain, Some(Family::Input)),
    dump(FieldId::Phantom, Some(Family::Input)),
    dump(FieldId::Instrument, Some(Family::Input)),
    dump(FieldId::Pad, Some(Family::Input)),
    dump(FieldId::AutoSet, Some(Family::Input)),
    dump(FieldId::ReferenceLevel, Some(Family::Input)),
    dump(FieldId::Phase, Some(Family::Input)),
    dump(FieldId::MsCoding, Some(Family::Input)),
    dump(FieldId::FxSend, Some(Family::Input)),
    dump(FieldId::EqEnabled, Some(Family::Input)),
    dump(FieldId::LowCutEnabled, Some(Family::Input)),
    dump(FieldId::LowCutSlope, Some(Family::Input)),
    dump(FieldId::LowCutFreq, Some(Family::Input)),
    dump(FieldId::EqBand1Freq, Some(Family::Input)),
    dump(FieldId::EqBand1Q, Some(Family::Input)),
    dump(FieldId::EqBand1Gain, Some(Family::Input)),
    dump(FieldId::EqBand2Freq, Some(Family::Input)),
    dump(FieldId::EqBand2Q, Some(Family::Input)),
    dump(FieldId::EqBand2Gain, Some(Family::Input)),
    dump(FieldId::EqBand3Freq, Some(Family::Input)),
    dump(FieldId::EqBand3Q, Some(Family::Input)),
    dump(FieldId::EqBand3Gain, Some(Family::Input)),
    dump(FieldId::EqBand1Type, Some(Family::Input)),
    dump(FieldId::EqBand3Type, Some(Family::Input)),
    dump(FieldId::DynamicsEnabled, Some(Family::Input)),
    dump(FieldId::AutoLevelEnabled, Some(Family::Input)),
    dump(FieldId::AutoMaxGain, Some(Family::Input)),
    dump(FieldId::AutoHeadroom, Some(Family::Input)),
    dump(FieldId::AutoRise, Some(Family::Input)),
    dump(FieldId::CompGain, Some(Family::Input)),
    dump(FieldId::CompAttack, Some(Family::Input)),
    dump(FieldId::CompRelease, Some(Family::Input)),
    dump(FieldId::CompThreshold, Some(Family::Input)),
    dump(FieldId::CompRatio, Some(Family::Input)),
    dump(FieldId::ExpThreshold, Some(Family::Input)),
    dump(FieldId::ExpRatio, Some(Family::Input)),
    dump(FieldId::Record, Some(Family::Input)),
    // Output channel and DSP, all reported by the requested dump.
    dump(FieldId::Mute, Some(Family::Output)),
    dump(FieldId::Link, Some(Family::Output)),
    dump(FieldId::Phase, Some(Family::Output)),
    dump(FieldId::FxReturn, Some(Family::Output)),
    dump(FieldId::ReferenceLevel, Some(Family::Output)),
    dump(FieldId::OutputFaderLevel, Some(Family::Output)),
    dump(FieldId::OutputFaderBalance, Some(Family::Output)),
    dump(FieldId::EqEnabled, Some(Family::Output)),
    dump(FieldId::LowCutEnabled, Some(Family::Output)),
    dump(FieldId::LowCutSlope, Some(Family::Output)),
    dump(FieldId::LowCutFreq, Some(Family::Output)),
    dump(FieldId::EqBand1Freq, Some(Family::Output)),
    dump(FieldId::EqBand1Q, Some(Family::Output)),
    dump(FieldId::EqBand1Gain, Some(Family::Output)),
    dump(FieldId::EqBand2Freq, Some(Family::Output)),
    dump(FieldId::EqBand2Q, Some(Family::Output)),
    dump(FieldId::EqBand2Gain, Some(Family::Output)),
    dump(FieldId::EqBand3Freq, Some(Family::Output)),
    dump(FieldId::EqBand3Q, Some(Family::Output)),
    dump(FieldId::EqBand3Gain, Some(Family::Output)),
    dump(FieldId::EqBand1Type, Some(Family::Output)),
    dump(FieldId::EqBand3Type, Some(Family::Output)),
    dump(FieldId::DynamicsEnabled, Some(Family::Output)),
    dump(FieldId::AutoLevelEnabled, Some(Family::Output)),
    dump(FieldId::AutoMaxGain, Some(Family::Output)),
    dump(FieldId::AutoHeadroom, Some(Family::Output)),
    dump(FieldId::AutoRise, Some(Family::Output)),
    dump(FieldId::CompGain, Some(Family::Output)),
    dump(FieldId::CompAttack, Some(Family::Output)),
    dump(FieldId::CompRelease, Some(Family::Output)),
    dump(FieldId::CompThreshold, Some(Family::Output)),
    dump(FieldId::CompRatio, Some(Family::Output)),
    dump(FieldId::ExpThreshold, Some(Family::Output)),
    dump(FieldId::ExpRatio, Some(Family::Output)),
    hidden(FieldId::Loopback, Some(Family::Output)),
    absent(FieldId::Record, Some(Family::Output)),
    // Playback sends and cells are host state; the dump does not carry them.
    hidden(FieldId::Mute, Some(Family::Playback)),
    hidden(FieldId::Link, Some(Family::Playback)),
    hidden(FieldId::Phase, Some(Family::Playback)),
    hidden(FieldId::FxSend, Some(Family::Playback)),
    absent(FieldId::Record, Some(Family::Playback)),
    dump(FieldId::CellLevel, Some(Family::Input)),
    dump(FieldId::CellPan, Some(Family::Input)),
    hidden(FieldId::CellLevel, None),
    hidden(FieldId::CellPan, None),
    hidden(FieldId::CellFlags, None),
    // Device-wide readable state.
    dump(FieldId::DimEnabled, None),
    dump(FieldId::DimLevel, None),
    dump(FieldId::RecallLevel, None),
    dump(FieldId::SpeakerB, None),
    live(FieldId::Mono, None),
    vendor(FieldId::ClockSource, None, 0x10),
    vendor(FieldId::SampleRate, None, 0x11),
    write_only(FieldId::Pitch, None),
    absent(FieldId::LineInRef, None),
    host(FieldId::LineInRef_58, None),
    host(FieldId::LineOutRef, None),
    host(FieldId::PhonesRef, None),
    dump(FieldId::ReverbEnabled, None),
    dump(FieldId::ReverbType, None),
    dump(FieldId::ReverbPreDelay, None),
    dump(FieldId::ReverbLowCut, None),
    dump(FieldId::ReverbHighCut, None),
    dump(FieldId::ReverbAttack, None),
    dump(FieldId::ReverbHold, None),
    dump(FieldId::ReverbRelease, None),
    dump(FieldId::ReverbRoomScale, None),
    dump(FieldId::ReverbTime, None),
    dump(FieldId::ReverbHighDamp, None),
    dump(FieldId::ReverbSmoothness, None),
    dump(FieldId::ReverbVolume, None),
    dump(FieldId::ReverbWidth, None),
    dump(FieldId::EchoEnabled, None),
    dump(FieldId::EchoType, None),
    dump(FieldId::EchoDelay, None),
    dump(FieldId::EchoFeedback, None),
    dump(FieldId::EchoHighCut, None),
    dump(FieldId::EchoVolume, None),
    dump(FieldId::EchoWidth, None),
];

static UC_STATE: &[StateSpec] = &[
    // The UC reads the switch/reference register and the options word.
    vendor(FieldId::Phantom, Some(Family::Input), 0x17),
    vendor(FieldId::Pad, Some(Family::Input), 0x17),
    vendor(FieldId::Instrument, Some(Family::Input), 0x17),
    vendor(FieldId::ReferenceLevel, Some(Family::Input), 0x17),
    live(FieldId::PreampGain, Some(Family::Input)),
    hidden(FieldId::Mute, Some(Family::Input)),
    hidden(FieldId::Link, Some(Family::Input)),
    hidden(FieldId::Phase, Some(Family::Input)),
    absent(FieldId::AutoSet, Some(Family::Input)),
    absent(FieldId::FxSend, Some(Family::Input)),
    absent(FieldId::EqEnabled, Some(Family::Input)),
    absent(FieldId::LowCutEnabled, Some(Family::Input)),
    absent(FieldId::DynamicsEnabled, Some(Family::Input)),
    absent(FieldId::Record, Some(Family::Input)),
    // Output faders are front-panel events; the mixer has no readback.
    live(FieldId::OutputFaderLevel, Some(Family::Output)),
    hidden(FieldId::OutputFaderBalance, Some(Family::Output)),
    hidden(FieldId::Mute, Some(Family::Output)),
    hidden(FieldId::Link, Some(Family::Output)),
    hidden(FieldId::Phase, Some(Family::Output)),
    hidden(FieldId::Loopback, Some(Family::Output)),
    vendor(FieldId::ReferenceLevel, Some(Family::Output), 0x17),
    absent(FieldId::FxReturn, Some(Family::Output)),
    absent(FieldId::EqEnabled, Some(Family::Output)),
    absent(FieldId::DynamicsEnabled, Some(Family::Output)),
    absent(FieldId::Record, Some(Family::Output)),
    hidden(FieldId::Mute, Some(Family::Playback)),
    hidden(FieldId::Link, Some(Family::Playback)),
    hidden(FieldId::Phase, Some(Family::Playback)),
    absent(FieldId::FxSend, Some(Family::Playback)),
    absent(FieldId::Record, Some(Family::Playback)),
    hidden(FieldId::CellLevel, None),
    hidden(FieldId::CellPan, None),
    hidden(FieldId::CellFlags, None),
    vendor(FieldId::ClockSource, None, 0x10),
    vendor(FieldId::SampleRate, None, 0x11),
    write_only(FieldId::Pitch, None),
    host(FieldId::LineInRef, None),
    absent(FieldId::LineInRef_58, None),
    host(FieldId::LineOutRef, None),
    host(FieldId::PhonesRef, None),
    absent(FieldId::ReverbEnabled, None),
    absent(FieldId::ReverbType, None),
    absent(FieldId::ReverbPreDelay, None),
    absent(FieldId::ReverbLowCut, None),
    absent(FieldId::ReverbHighCut, None),
    absent(FieldId::ReverbAttack, None),
    absent(FieldId::ReverbHold, None),
    absent(FieldId::ReverbRelease, None),
    absent(FieldId::ReverbRoomScale, None),
    absent(FieldId::ReverbTime, None),
    absent(FieldId::ReverbHighDamp, None),
    absent(FieldId::ReverbSmoothness, None),
    absent(FieldId::ReverbVolume, None),
    absent(FieldId::ReverbWidth, None),
    absent(FieldId::EchoEnabled, None),
    absent(FieldId::EchoType, None),
    absent(FieldId::EchoDelay, None),
    absent(FieldId::EchoFeedback, None),
    absent(FieldId::EchoHighCut, None),
    absent(FieldId::EchoVolume, None),
    absent(FieldId::EchoWidth, None),
];

/// The Fireface UCX as a device profile.
pub static UCX: DeviceProfile = DeviceProfile {
    model: "Fireface UCX",
    connection: HostConnection::Usb,
    channels: UCX_CHANNELS,
    matrix: MatrixTopology {
        sources: 36,
        destinations: 19,
        main_destination: Destination::Main,
        fader_column: true,
    },
    monitor: UCX_MONITOR,
    output_display_order: UCX_OUTPUT_ROW,
    routing: RoutingMode::Cell,
    input_ops: UCX_INPUT_OPS,
    playback_ops: UCX_PLAYBACK_OPS,
    output_ops: UCX_OUTPUT_OPS,
    globals: UCX_GLOBALS,
    clock_sources: &["Internal", "SPDIF Coaxial", "Optical", "Word Clock"],
    preamps: UCX_PREAMPS,
    meters: UCX_METERS,
    layout: UCX_LAYOUT,
    device_layout: Some(5),
    main_display_pairs: Some(7),
    requires: UCX_REQUIRES,
    block5: totalcontrol_core::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: false,
    channel_width: true,
    dsp: true,
    record_arm: true,
    balance_derived: false,
    state: UCX_STATE,
};

/// The profile of an open device.
///
/// The server opens the UCX and the UC. Dispatch is over the core
/// [`ProfileId`] (generic-audit §C.2): the two UCX personalities take the
/// UCX static and the two UC personalities take the UC static. Every
/// other profile is an explicit unsupported panic — it must never
/// silently receive another model's writes. A backend that carries no
/// profile id resolves one through the exact core profile table by
/// canonical model name.
pub fn for_device<D: RmeDevice>(device: &D) -> &'static DeviceProfile {
    let id = device.profile_id().or_else(|| {
        totalcontrol_core::profiles::by_model_name(device.canonical_model())
            .map(|profile| profile.id)
    });
    let unsupported = id.map(|id| id.label()).unwrap_or_default();
    match id {
        Some(ProfileId::UcxIf0 | ProfileId::UcxIf5) => &UCX,
        Some(ProfileId::UcPc | ProfileId::UcAp) => &UC,
        Some(
            ProfileId::BabyfaceClassic
            | ProfileId::BabyfacePro
            | ProfileId::BabyfaceProFx
            | ProfileId::Ufx
            | ProfileId::UfxIi
            | ProfileId::UfxIii
            | ProfileId::UfxPlus
            | ProfileId::Fireface802
            | ProfileId::UcxIi
            | ProfileId::UcIi
            | ProfileId::MadifacePro
            | ProfileId::MadifaceUsb
            | ProfileId::DigifaceUsb
            | ProfileId::DigifaceAes
            | ProfileId::DigifaceDante
            | ProfileId::DigifaceRavenna
            | ProfileId::MultifaceIii
            | ProfileId::MultifaceDante,
        ) => panic!("no device profile for profile {unsupported}"),
        None => panic!("no device profile for model {:?}", device.canonical_model()),
    }
}

/// The Fireface UC. It shares the UCX row topology but not the DSP
/// capabilities, preamps, meters or globals.
pub static UC: DeviceProfile = DeviceProfile {
    model: "Fireface UC",
    connection: HostConnection::Usb,
    channels: UCX_CHANNELS,
    matrix: MatrixTopology {
        sources: 36,
        destinations: 19,
        main_destination: Destination::Main,
        fader_column: true,
    },
    monitor: UCX_MONITOR,
    output_display_order: UCX_OUTPUT_ROW,
    routing: RoutingMode::Cell,
    input_ops: UC_INPUT_OPS,
    playback_ops: UC_PLAYBACK_OPS,
    output_ops: UC_OUTPUT_OPS,
    globals: UC_GLOBALS,
    clock_sources: &["Internal", "SPDIF Coaxial", "Optical", "Word Clock", "LTC"],
    preamps: UC_PREAMPS,
    meters: UC_METERS,
    layout: UC_LAYOUT,
    device_layout: None,
    main_display_pairs: None,
    requires: UC_REQUIRES,
    block5: totalcontrol_core::presets::DEFAULT_BLOCK5_TABLES,
    phase_without_eq: true,
    channel_width: true,
    dsp: false,
    record_arm: false,
    balance_derived: true,
    state: UC_STATE,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_ucx_state_table_marks_the_dump_fields() {
        let mute = UCX.state(FieldId::Mute, Family::Input);
        assert_eq!(mute.readable, Readable::Request);
        assert_eq!(mute.stored, Stored::Yes);
        assert_eq!(mute.read_path, ReadPath::Dump);
        assert!(mute.comparable());

        let gain = UCX.state(FieldId::PreampGain, Family::Input);
        assert_eq!(gain.read_path, ReadPath::Dump);
        assert!(gain.stored == Stored::Yes);

        let loopback = UCX.state(FieldId::Loopback, Family::Output);
        assert_eq!(loopback.readable, Readable::No);
        assert_eq!(loopback.stored, Stored::Unknown);
        assert!(!loopback.comparable());

        let playback = UCX.state(FieldId::Mute, Family::Playback);
        assert_eq!(playback.readable, Readable::No);

        let record = UCX.state(FieldId::Record, Family::Input);
        assert!(record.writable);
        assert_eq!(record.read_path, ReadPath::Dump);
        assert!(record.comparable());

        let mono = UCX.state(FieldId::Mono, Family::Input);
        assert_eq!(mono.readable, Readable::Live);
        assert!(!mono.comparable());

        let pitch = UCX.state(FieldId::Pitch, Family::Input);
        assert_eq!(pitch.readable, Readable::No);
        assert_eq!(pitch.stored, Stored::No);
        assert!(!pitch.comparable());

        let input_cell = UCX.state(FieldId::CellLevel, Family::Input);
        assert_eq!(input_cell.readable, Readable::Request);
        assert_eq!(input_cell.read_path, ReadPath::Dump);
        assert!(input_cell.comparable());

        let playback_cell = UCX.state(FieldId::CellLevel, Family::Playback);
        assert_eq!(playback_cell.readable, Readable::No);
        assert!(!playback_cell.comparable());

        let reverb = UCX.state(FieldId::ReverbPreDelay, Family::Input);
        assert_eq!(reverb.read_path, ReadPath::Dump);
        assert!(reverb.comparable());

        // The UC has one input reference group; the 5-8 group exists only on
        // the UCX.
        assert!(UCX.state(FieldId::LineInRef_58, Family::Input).writable);
        assert!(!UCX.state(FieldId::LineInRef, Family::Input).writable);
    }

    #[test]
    fn the_uc_state_table_marks_the_switch_and_options_reads() {
        let phantom = UC.state(FieldId::Phantom, Family::Input);
        assert_eq!(phantom.read_path, ReadPath::Vendor(0x17));
        assert!(phantom.stored == Stored::Yes);
        assert!(phantom.comparable());

        let gain = UC.state(FieldId::PreampGain, Family::Input);
        assert_eq!(gain.readable, Readable::Live);
        assert!(!gain.comparable());

        let mute = UC.state(FieldId::Mute, Family::Input);
        assert_eq!(mute.readable, Readable::No);
        assert_eq!(mute.stored, Stored::Unknown);

        let clock = UC.state(FieldId::ClockSource, Family::Input);
        assert_eq!(clock.read_path, ReadPath::Vendor(0x10));

        let rate = UC.state(FieldId::SampleRate, Family::Input);
        assert_eq!(rate.read_path, ReadPath::Vendor(0x11));

        let pitch = UC.state(FieldId::Pitch, Family::Input);
        assert_eq!(pitch.stored, Stored::No);
        assert!(!pitch.comparable());

        let eq = UC.state(FieldId::EqEnabled, Family::Input);
        assert!(!eq.writable);
        assert!(!eq.comparable());

        // The UC has one input reference group and no effect block.
        assert!(UC.state(FieldId::LineInRef, Family::Input).writable);
        assert!(!UC.state(FieldId::LineInRef_58, Family::Input).writable);
        assert!(!UC.state(FieldId::ReverbPreDelay, Family::Input).comparable());
    }

    #[test]
    fn the_ucx_has_eighteen_channels_per_family() {
        for family in [Family::Input, Family::Playback, Family::Output] {
            assert_eq!(
                UCX.channels.iter().filter(|c| c.id.family == family).count(),
                18,
                "{family:?}"
            );
        }
    }

    #[test]
    fn the_ucx_main_display_scans_the_present_output_pairs() {
        // The presence row follows the device layout, which follows the
        // sample rate: nine output pairs at 1x, seven at 2x, six at 4x.
        assert_eq!(main_display_pairs(&UCX, 44_100), 9);
        assert_eq!(main_display_pairs(&UCX, 48_000), 9);
        assert_eq!(main_display_pairs(&UCX, 96_000), 7);
        assert_eq!(main_display_pairs(&UCX, 192_000), 6);
    }

    #[test]
    fn the_front_inputs_are_instrument_and_the_line_inputs_stay_line() {
        assert_eq!(UCX_CHANNELS[2].kind, ChannelKind::Instrument);
        assert_eq!(UCX_CHANNELS[3].kind, ChannelKind::Instrument);
        for input in &UCX_CHANNELS[4..8] {
            assert_eq!(input.kind, ChannelKind::Line);
        }
    }

    #[test]
    fn every_ucx_channel_identity_is_unique() {
        let ids: BTreeSet<_> = UCX.channels.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), UCX.channels.len());
    }

    #[test]
    fn the_optical_port_keeps_its_lanes_across_the_families() {
        let adat8: Vec<_> = UCX
            .channels
            .iter()
            .filter(|c| c.id.port == crate::mixer_model::PortId(OPTICAL) && c.id.lane == 7)
            .map(|c| c.id.family)
            .collect();
        assert!(adat8.contains(&Family::Input));
        assert!(adat8.contains(&Family::Playback));
        assert!(adat8.contains(&Family::Output));
        assert!(UCX.channels.iter().any(|c| c.name == "ADAT 8"));
    }

    #[test]
    fn the_ucx_matrix_has_thirty_six_sources_and_nineteen_destinations() {
        assert_eq!(UCX.matrix.sources, 36);
        assert_eq!(UCX.matrix.destinations, 19);
        assert_eq!(UCX.matrix.main_destination, Destination::Main);
        assert!(UCX.matrix.fader_column);
    }

    #[test]
    fn the_output_row_covers_every_output_once() {
        let row: BTreeSet<_> = UCX.output_display_order.iter().copied().collect();
        let outputs: BTreeSet<_> = UCX
            .channels
            .iter()
            .filter(|c| c.id.family == Family::Output)
            .map(|c| c.id)
            .collect();
        assert_eq!(row, outputs);
        assert_eq!(UCX.output_display_order.len(), 18);
        assert_eq!(
            UCX.output_display_order.first(),
            Some(&ChannelId::new(Family::Output, ANALOG_1_2, 0))
        );
    }

    #[test]
    fn every_profile_channel_is_a_valid_channel_address() {
        use crate::mixer_model::{Address, FieldId};
        for channel in UCX.channels {
            let address = Address::Channel {
                channel: channel.id,
                field: FieldId::Mute,
            };
            assert!(address.is_valid(), "{}", channel.name);
        }
    }

    #[test]
    fn the_monitor_paths_are_main_main_b_and_four_phones() {
        assert_eq!(UCX.monitor.len(), 6);
        assert!(UCX
            .monitor
            .iter()
            .any(|path| path.id.kind == MonitorPath::Main));
        assert!(UCX
            .monitor
            .iter()
            .any(|path| path.id.kind == MonitorPath::MainB));
        for index in 0..4 {
            assert!(UCX.monitor.iter().any(|path| path.id
                == PathId {
                    kind: MonitorPath::Phones,
                    index,
                }));
        }
    }

    use totalcontrol_core::channel::ChannelType;
    use totalcontrol_core::profile::{ChannelTable, DeviceProfile as CoreProfile};

    const ALL_GLOBALS: [GlobalControl; 13] = [
        GlobalControl::ClockSource,
        GlobalControl::SampleRate,
        GlobalControl::OpticalFormat,
        GlobalControl::SpdifProfessional,
        GlobalControl::WordClock,
        GlobalControl::EqForRecord,
        GlobalControl::Talkback,
        GlobalControl::Dim,
        GlobalControl::SpeakerB,
        GlobalControl::Mono,
        GlobalControl::Pitch,
        GlobalControl::An12Link,
        GlobalControl::WordClockTermination,
    ];

    fn ours_names(profile: &DeviceProfile, family: Family) -> Vec<&'static str> {
        profile
            .channels
            .iter()
            .filter(|channel| channel.id.family == family)
            .map(|channel| channel.name)
            .collect()
    }

    fn core_input_names(table: &ChannelTable) -> Vec<&'static str> {
        table.inputs.iter().map(|input| input.name).collect()
    }

    fn core_playback_names(table: &ChannelTable) -> Vec<&'static str> {
        table
            .playback_pairs
            .iter()
            .flat_map(|pair| [pair.left, pair.right])
            .collect()
    }

    fn core_output_row(table: &ChannelTable) -> Vec<&'static str> {
        let mut names = Vec::new();
        for &pair in table.output_order {
            names.push(table.outputs[pair].left);
            names.push(table.outputs[pair].right);
        }
        names
    }

    fn expected_kind(kind: ChannelType) -> ChannelKind {
        match kind {
            ChannelType::Mic => ChannelKind::MicPreamp,
            ChannelType::Instrument => ChannelKind::Instrument,
            ChannelType::Line => ChannelKind::Line,
            ChannelType::SPDIF => ChannelKind::Digital(DigitalTransport::Spdif),
            ChannelType::ADAT => ChannelKind::Digital(DigitalTransport::Adat),
            ChannelType::Madi => ChannelKind::Digital(DigitalTransport::Madi),
            ChannelType::Network => ChannelKind::Digital(DigitalTransport::Network),
        }
    }

    fn assert_channels(profile: &DeviceProfile, core: &ChannelTable) {
        let inputs: Vec<_> = profile
            .channels
            .iter()
            .filter(|channel| channel.id.family == Family::Input)
            .collect();
        assert_eq!(inputs.len(), core.inputs.len());
        for (ours, expected) in inputs.iter().zip(core.inputs) {
            assert_eq!(ours.name, expected.name);
            assert_eq!(ours.kind, expected_kind(expected.channel_type));
        }
        assert_eq!(
            ours_names(profile, Family::Playback),
            core_playback_names(core)
        );
        assert_eq!(ours_names(profile, Family::Output), core_output_row(core));
    }

    fn assert_operations(ours: OperationSet, core: OperationSet) {
        for operation in Operation::ALL {
            assert_eq!(
                ours.contains(operation),
                core.contains(operation),
                "{operation:?}"
            );
            assert_eq!(
                ours.read_policy(operation),
                core.read_policy(operation),
                "{operation:?}"
            );
        }
    }

    fn assert_globals(ours: GlobalSet, core: GlobalSet) {
        for control in ALL_GLOBALS {
            assert_eq!(
                ours.contains(control),
                core.contains(control),
                "{control:?}"
            );
            assert_eq!(
                ours.read_policy(control),
                core.read_policy(control),
                "{control:?}"
            );
        }
    }

    fn assert_preamps(ours: &[PreampSpec], core: &[PreampSpec]) {
        assert_eq!(ours.len(), core.len());
        for (ours, core) in ours.iter().zip(core) {
            assert_eq!(ours.input, core.input);
            assert_eq!(ours.gain_min, core.gain_min);
            assert_eq!(ours.gain_max, core.gain_max);
            assert_eq!(ours.gain_step, core.gain_step);
            assert_eq!(ours.phantom, core.phantom);
            assert_eq!(ours.pad, core.pad);
            assert_eq!(ours.instrument, core.instrument);
            assert_eq!(ours.level, core.level);
            assert_eq!(ours.autoset, core.autoset);
            assert_eq!(ours.read, core.read);
        }
    }

    fn assert_profile(ours: &DeviceProfile, core: &CoreProfile) {
        assert_channels(ours, core.channels);
        assert_eq!(ours.clock_sources, core.clock_sources);
        assert_eq!(ours.routing, core.routing);
        assert_operations(ours.input_ops, core.input_ops);
        assert_operations(ours.playback_ops, core.playback_ops);
        assert_operations(ours.output_ops, core.output_ops);
        assert_globals(ours.globals, core.globals);
        assert_preamps(ours.preamps, core.preamps);
        assert_eq!(ours.connection, core.connection);
        assert_eq!(ours.meters.layout, core.meters.layout);
        assert_eq!(ours.meters.hardware, core.meters.hardware);
        assert_eq!(ours.meters.playback, core.meters.playback);
        assert_eq!(ours.layout.template, core.layout.template);
        assert_eq!(ours.device_layout, core.device_layout);
        assert_eq!(ours.main_display_pairs, core.main_display_pairs);
        assert_eq!(ours.requires.min_inputs, core.requires.min_inputs);
        assert_eq!(ours.requires.min_outputs, core.requires.min_outputs);
        assert_eq!(ours.requires.min_playback, core.requires.min_playback);
        assert_eq!(ours.requires.meter_len, core.requires.meter_len);
        assert_eq!(ours.block5, core.block5);
        assert_eq!(ours.phase_without_eq, core.phase_without_eq);
        assert_eq!(ours.channel_width, core.channel_width);
        assert_eq!(ours.dsp, core.dsp);
        assert_eq!(ours.capabilities(), core.capabilities());
    }

    #[test]
    fn the_ucx_profile_matches_the_core_profile() {
        assert_profile(&UCX, &totalcontrol_core::profiles::ucx::IF0);
    }

    #[test]
    fn the_uc_profile_matches_the_core_profile() {
        assert_profile(&UC, &totalcontrol_core::profiles::uc::PC);
    }
}
