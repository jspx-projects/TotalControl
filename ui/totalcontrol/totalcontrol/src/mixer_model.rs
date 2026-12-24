//! Server adapter for the pure mixer model.
//!
//! The vocabulary lives in `totalcontrol-mixer`. This module keeps the
//! existing `crate::mixer_model` path stable for the server while the model
//! moves behind the crate boundary.

pub use totalcontrol_mixer::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn ucx_input(lane: u16) -> ChannelId {
        ChannelId::new(Family::Input, 1, lane)
    }

    fn ucx_output(lane: u16) -> ChannelId {
        ChannelId::new(Family::Output, 1, lane)
    }

    #[test]
    fn a_channel_identity_keeps_the_port_and_lane() {
        let adat = ChannelId::new(Family::Input, 3, 2);
        assert_eq!(adat.family, Family::Input);
        assert_eq!(adat.port, PortId(3));
        assert_eq!(adat.lane, 2);
        assert_ne!(adat, ChannelId::new(Family::Input, 3, 3));
    }

    #[test]
    fn cell_flags_preserve_unknown_bits() {
        let flags = CellFlags::from_bits(0x10040);
        assert!(flags.solo());
        assert_eq!(flags.bits(), 0x10040);
        assert_eq!(flags.with_solo(false).bits(), 0x10000);
        assert_eq!(flags.with_solo(true).bits(), 0x10040);
    }

    #[test]
    fn the_value_axes_reject_illegal_combinations() {
        assert!(ValueMeta::default().is_legal());
        assert!(!ValueMeta::new(
            Authority::None,
            Sync::Reported,
            Storage::Primary,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(!ValueMeta::new(
            Authority::Derived,
            Sync::Pending,
            Storage::MirroredCache,
            Persistence::Never
        )
        .is_legal());
        assert!(!ValueMeta::new(
            Authority::Derived,
            Sync::InSync,
            Storage::MirroredCache,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(ValueMeta::new(
            Authority::Host,
            Sync::Pending,
            Storage::Primary,
            Persistence::Snapshot
        )
        .is_legal());
        assert!(ValueMeta::new(
            Authority::Device,
            Sync::Reported,
            Storage::Primary,
            Persistence::Reset
        )
        .is_legal());
    }

    #[test]
    fn the_address_reports_its_scope() {
        let channel = Address::Channel {
            channel: ucx_input(0),
            field: FieldId::Mute,
        };
        let cell = Address::Cell {
            source: Source::Channel(ucx_input(0)),
            destination: Destination::Output(ucx_output(2)),
            field: FieldId::CellLevel,
        };
        let monitor = Address::Monitor {
            path: PathId {
                kind: MonitorPath::Phones,
                index: 0,
            },
            field: FieldId::MonitorLevel,
        };
        let setting = Address::Setting {
            field: FieldId::SampleRate,
        };
        assert_eq!(channel.scope(), Scope::Channel);
        assert_eq!(cell.scope(), Scope::Cell);
        assert_eq!(monitor.scope(), Scope::Monitor);
        assert_eq!(setting.scope(), Scope::Setting);
        assert!(channel.is_valid());
        assert!(cell.is_valid());
        assert!(monitor.is_valid());
        assert!(setting.is_valid());
    }

    #[test]
    fn an_address_must_match_the_registry() {
        assert!(!Address::Cell {
            source: Source::Channel(ucx_input(0)),
            destination: Destination::Output(ucx_output(2)),
            field: FieldId::Mute,
        }
        .is_valid());

        assert!(!Address::Channel {
            channel: ucx_input(0),
            field: FieldId::OutputFaderLevel,
        }
        .is_valid());

        assert!(Address::Channel {
            channel: ucx_output(2),
            field: FieldId::OutputFaderLevel,
        }
        .is_valid());
    }

    #[test]
    fn the_core_registry_is_global_and_scoped() {
        let mute = field(FieldId::Mute).expect("mute");
        assert!(mute.applies_to(Family::Input, Scope::Channel));
        assert!(mute.applies_to(Family::Playback, Scope::Channel));
        assert!(mute.applies_to(Family::Output, Scope::Channel));
        assert!(!mute.applies_to(Family::Input, Scope::Cell));

        let gain = field(FieldId::PreampGain).expect("gain");
        assert_eq!(gain.families, &[Family::Input]);
        assert_eq!(gain.hazard, Hazard::Physical);

        let fader = field(FieldId::OutputFaderLevel).expect("fader");
        let strip = field(FieldId::OutputStripLevel).expect("strip");
        assert_eq!(fader.families, &[Family::Output]);
        assert_eq!(strip.families, &[Family::Output]);
        assert_ne!(fader.id, strip.id);
    }

    #[test]
    fn the_mixer_state_starts_empty() {
        let state = MixerState::default();
        assert!(state.channels.is_empty());
        assert!(state.cells.is_empty());
        assert!(state.monitor.paths.is_empty());
        assert!(state.settings.fields.is_empty());
    }

    fn sample_channel(family: Family) -> ChannelId {
        match family {
            Family::Input => ChannelId::new(Family::Input, 1, 0),
            Family::Playback => ChannelId::new(Family::Playback, 1, 0),
            Family::Output => ChannelId::new(Family::Output, 1, 0),
        }
    }

    /// The wire property -> semantic field map for the current UCX served set.
    /// This is a test map, not a registry field: the protocol code stays out
    /// of the field identity.
    fn channel_field(property: u16, family: Family) -> Option<FieldId> {
        use Family::*;
        Some(match (property, family) {
            (0x0000, _) => FieldId::Link,
            (0x0001, _) => FieldId::Label,
            (0x0002, _) => FieldId::Mute,
            (0x0003, _) => FieldId::FxReturn,
            (0x0004, Playback) => FieldId::Status04,
            (0x0004, Input | Output) => FieldId::ReferenceLevel,
            (0x0005, Input) => FieldId::PreampGain,
            (0x0005, Playback | Output) => FieldId::ChannelGain,
            (0x0006, _) => FieldId::Status06,
            (0x0007, _) => FieldId::Phase,
            (0x0008, _) => FieldId::MsCoding,
            (0x0009, _) => FieldId::Width,
            (0x000a, _) => FieldId::Pfl,
            (0x000b, Output) => FieldId::Status0b,
            (0x000b, Input | Playback) => FieldId::FxSend,
            (0x000c, _) => FieldId::Loopback,
            (0x000d, Input) => FieldId::Phantom,
            (0x000d, Playback | Output) => FieldId::Status0d,
            (0x000e, Input) => FieldId::Instrument,
            (0x000e, Playback | Output) => FieldId::Status0e,
            (0x000f, _) => FieldId::Record,
            (0x0010, Input) => FieldId::AutoSet,
            (0x0010, Playback | Output) => FieldId::Status10,
            (0x0011, _) => FieldId::TalkbackSelect,
            (0x0012, _) => FieldId::NoTrim,
            (0x0013, _) => FieldId::MirrorTo,
            (0x0014, Input) => FieldId::Pad,
            (0x0014, Playback | Output) => FieldId::Status14,
            (0x0015, Input | Output) => FieldId::LowCutEnabled,
            (0x0016, Input | Output) => FieldId::EqEnabled,
            (0x0017, Input | Output) => FieldId::LowCutSlope,
            (0x0018, Input | Output) => FieldId::LowCutFreq,
            (0x0019, Input | Output) => FieldId::EqBand1Freq,
            (0x001a, Input | Output) => FieldId::EqBand1Q,
            (0x001b, Input | Output) => FieldId::EqBand1Gain,
            (0x001c, Input | Output) => FieldId::EqBand2Freq,
            (0x001d, Input | Output) => FieldId::EqBand2Q,
            (0x001e, Input | Output) => FieldId::EqBand2Gain,
            (0x001f, Input | Output) => FieldId::EqBand3Freq,
            (0x0020, Input | Output) => FieldId::EqBand3Q,
            (0x0021, Input | Output) => FieldId::EqBand3Gain,
            (0x0022, Input | Output) => FieldId::EqBand1Type,
            (0x0023, Input | Output) => FieldId::EqBand3Type,
            (0x0024, Input | Output) => FieldId::AutoLevelEnabled,
            (0x0025, Input | Output) => FieldId::DynamicsEnabled,
            (0x0026, Input | Output) => FieldId::AutoMaxGain,
            (0x0027, Input | Output) => FieldId::AutoHeadroom,
            (0x0028, Input | Output) => FieldId::AutoRise,
            (0x0029, Input | Output) => FieldId::CompGain,
            (0x002a, Input | Output) => FieldId::CompAttack,
            (0x002b, Input | Output) => FieldId::CompRelease,
            (0x002c, Input | Output) => FieldId::CompThreshold,
            (0x002d, Input | Output) => FieldId::CompRatio,
            (0x002e, Input | Output) => FieldId::ExpThreshold,
            (0x002f, Input | Output) => FieldId::ExpRatio,
            (0x0030, _) => FieldId::HideState,
            (0x0031, _) => FieldId::RemoteControls,
            (0x0032, Input) => FieldId::LayoutOpenClose,
            (0x0033, _) => FieldId::Reserved1,
            _ => return None,
        })
    }

    fn assert_channel_field(property: u16, family: Family) {
        let id = channel_field(property, family).unwrap_or_else(|| {
            panic!("no semantic field for property {property:#06x} in {family:?}")
        });
        let spec = field(id).unwrap_or_else(|| panic!("field {id:?} is not in the registry"));
        assert!(
            spec.families.contains(&family),
            "field {id:?} does not apply to {family:?}"
        );
        let address = Address::Channel {
            channel: sample_channel(family),
            field: id,
        };
        assert!(address.is_valid(), "invalid address for {id:?} in {family:?}");
    }

    #[test]
    fn the_ucx_served_channel_fields_are_in_the_registry() {
        for &property in crate::reset_defaults::INPUT_FIELDS {
            assert_channel_field(property, Family::Input);
        }
        for &property in crate::reset_defaults::PLAYBACK_FIELDS {
            assert_channel_field(property, Family::Playback);
        }
        for &property in crate::reset_defaults::OUTPUT_FIELDS {
            assert_channel_field(property, Family::Output);
        }
        for &property in crate::reset_defaults::HIDDEN_FIELDS {
            for family in [Family::Input, Family::Playback, Family::Output] {
                assert_channel_field(property, family);
            }
        }

        let host_only: &[(Family, &[u16])] = &[
            (
                Family::Input,
                &[0x0006, 0x000c, 0x0012, 0x0013, 0x0030, 0x0031, 0x0032],
            ),
            (
                Family::Playback,
                &[0x0006, 0x000c, 0x000d, 0x0012, 0x0013, 0x0014, 0x0030, 0x0031],
            ),
            (
                Family::Output,
                &[0x0006, 0x000c, 0x000d, 0x000e, 0x0012, 0x0013, 0x0030, 0x0031],
            ),
        ];
        for (family, properties) in host_only {
            for &property in *properties {
                assert_channel_field(property, *family);
            }
        }
    }
}
