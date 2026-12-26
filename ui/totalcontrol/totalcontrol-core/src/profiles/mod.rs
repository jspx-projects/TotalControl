//! Per-model device profiles — see [`crate::profile::DeviceProfile`].
//!
//! Each supported model has one profile const. The profile is the single
//! source for channel names, topology and output display order. Backends and
//! mocks build their channels from it, so they cannot drift apart.

pub mod babyface_classic;
pub mod babyface_pro;
pub mod babyface_pro_fx;
pub mod digiface_usb;
pub mod uc;
pub mod ucx;
pub mod ucx_ii;
pub mod digiface_aes;
pub mod digiface_dante;
pub mod digiface_ravenna;
pub mod fireface_802;
pub mod madiface_pro;
pub mod madiface_usb;
pub mod multiface_dante;
pub mod multiface_iii;
pub mod uc_ii;
pub mod ufx;
pub mod ufx_ii;
pub mod ufx_iii;
pub mod ufx_plus;

use crate::profile::{DeviceProfile, ProfileId};

/// The compiled profile table. One entry per supported `(model, transport)`.
/// The Babyface Pro, Babyface Pro FX, UFX, UFX II, UCX II and Digiface USB
/// entries are experimental: no kernel driver or hardware backend serves
/// them yet, and selection reaches them only through the mock simulation.
pub const ALL: [&DeviceProfile; 22] = [
    &uc::PC,
    &uc::AP,
    &ucx::IF0,
    &ucx::IF5,
    &babyface_classic::PROFILE,
    &babyface_pro::PROFILE,
    &babyface_pro_fx::PROFILE,
    &ufx::PROFILE,
    &ufx_ii::PROFILE,
    &ufx_iii::PROFILE,
    &ufx_plus::PROFILE,
    &fireface_802::PROFILE,
    &ucx_ii::PROFILE,
    &uc_ii::PROFILE,
    &madiface_pro::PROFILE,
    &madiface_usb::PROFILE,
    &digiface_usb::PROFILE,
    &digiface_aes::PROFILE,
    &digiface_dante::PROFILE,
    &digiface_ravenna::PROFILE,
    &multiface_iii::PROFILE,
    &multiface_dante::PROFILE,
];

pub fn profile(id: ProfileId) -> &'static DeviceProfile {
    match id {
        ProfileId::UcPc => &uc::PC,
        ProfileId::UcAp => &uc::AP,
        ProfileId::UcxIf0 => &ucx::IF0,
        ProfileId::UcxIf5 => &ucx::IF5,
        ProfileId::BabyfaceClassic => &babyface_classic::PROFILE,
        ProfileId::BabyfacePro => &babyface_pro::PROFILE,
        ProfileId::BabyfaceProFx => &babyface_pro_fx::PROFILE,
        ProfileId::Ufx => &ufx::PROFILE,
        ProfileId::UfxIi => &ufx_ii::PROFILE,
        ProfileId::UfxIii => &ufx_iii::PROFILE,
        ProfileId::UfxPlus => &ufx_plus::PROFILE,
        ProfileId::Fireface802 => &fireface_802::PROFILE,
        ProfileId::UcxIi => &ucx_ii::PROFILE,
        ProfileId::UcIi => &uc_ii::PROFILE,
        ProfileId::MadifacePro => &madiface_pro::PROFILE,
        ProfileId::MadifaceUsb => &madiface_usb::PROFILE,
        ProfileId::DigifaceUsb => &digiface_usb::PROFILE,
        ProfileId::DigifaceAes => &digiface_aes::PROFILE,
        ProfileId::DigifaceDante => &digiface_dante::PROFILE,
        ProfileId::DigifaceRavenna => &digiface_ravenna::PROFILE,
        ProfileId::MultifaceIii => &multiface_iii::PROFILE,
        ProfileId::MultifaceDante => &multiface_dante::PROFILE,
    }
}

/// The profile whose canonical `model_name` is `name`, exactly.
/// A trailing `" (mock)"` (the simulation's own name suffix) is
/// stripped first, so a mock device's canonical name resolves to
/// its profile. This is the one canonical-name dispatch: callers
/// must not substring-match model names (generic-audit B4/U5) —
/// `"Fireface UCX II"` contains `"UCX"` but is not the UCX profile.
pub fn by_model_name(name: &str) -> Option<&'static DeviceProfile> {
    let name = name.strip_suffix(" (mock)").unwrap_or(name);
    ALL.iter().find(|p| p.model_name == name).copied()
}

/// The profile for a slug: a `ProfileId::label()`, plus the historical
/// simulation spellings (`uc`, `ucx`, `classic`). One dynamic lookup
/// over the table — callers must not re-implement the slug list.
pub fn by_slug(slug: &str) -> Option<&'static DeviceProfile> {
    let slug = match slug {
        "uc" => "uc_pc",
        "ucx" => "ucx_if0",
        "classic" => "babyface_classic",
        other => other,
    };
    ALL.iter().copied().find(|p| p.id.label() == slug)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Operation, ReadPolicy};

    #[test]
    fn by_model_name_is_exact_not_substring() {
        // Generic-audit B4: substring dispatch sent UCX II to the
        // UCX profile. Exact lookup must not.
        let ucx_ii = by_model_name("Fireface UCX II").expect("UCX II profile");
        assert_eq!(ucx_ii.id, crate::profile::ProfileId::UcxIi);
        assert_eq!(
            by_model_name("Fireface UCX").expect("UCX profile").id,
            crate::profile::ProfileId::UcxIf0
        );
        assert_eq!(
            by_model_name("Fireface UCX (mock)").expect("mock UCX profile").id,
            crate::profile::ProfileId::UcxIf0
        );
        assert!(by_model_name("Fireface UFX IV").is_none());
        assert!(by_model_name("").is_none());
    }

    #[test]
    fn by_slug_resolves_labels_and_historical_aliases() {
        use crate::profile::ProfileId;
        assert_eq!(by_slug("uc").expect("uc").id, ProfileId::UcPc);
        assert_eq!(by_slug("ucx").expect("ucx").id, ProfileId::UcxIf0);
        assert_eq!(
            by_slug("classic").expect("classic").id,
            ProfileId::BabyfaceClassic
        );
        assert_eq!(by_slug("ufx_iii").expect("ufx_iii").id, ProfileId::UfxIii);
        assert_eq!(
            by_slug("multiface_dante").expect("md").id,
            ProfileId::MultifaceDante
        );
        assert!(by_slug("fireface_ucx").is_none());
        assert!(by_slug("").is_none());
    }

    #[test]
    fn balance_derived_is_profile_data_not_model_identity() {
        // Generic-audit I7/B1: the GUI law reads this capability,
        // never a model name. Measured: UC + Babyface-classic derive;
        // UCX has a balance register.
        for name in ["Fireface UC", "Babyface-classic"] {
            let p = by_model_name(name).expect(name);
            assert!(p.capabilities().output_balance_derived, "{name}");
            assert!(p.capabilities().output_balance, "{name}");
        }
        let ucx = by_model_name("Fireface UCX").expect("UCX");
        assert!(!ucx.capabilities().output_balance_derived);
        assert!(ucx.capabilities().output_balance);
    }

    #[test]
    fn midi_ports_match_the_profile_spec_table() {
        // Generic-audit I6: every profile states its logical MIDI port
        // count (0 = none), per the profile table in
        // TOTALCONTROL-DEVICE-PROFILE-SPEC §2. Exhaustive match: a new
        // profile must state its count here and in the spec together.
        use crate::profile::ProfileId::*;
        fn expected(id: crate::profile::ProfileId) -> u8 {
            match id {
                UcPc | UcAp | UcxIf0 | UcxIf5 | Ufx | UfxIi | UfxIii | UcxIi => 2,
                BabyfaceClassic | BabyfacePro | BabyfaceProFx | UfxPlus | Fireface802 | UcIi => 1,
                MadifacePro | MadifaceUsb | DigifaceUsb | DigifaceAes | DigifaceDante
                | DigifaceRavenna | MultifaceIii | MultifaceDante => 0,
            }
        }
        for entry in ALL {
            assert_eq!(
                entry.midi_ports,
                expected(entry.id),
                "profile {}",
                entry.id.label()
            );
        }
    }

    #[test]
    fn table_has_one_entry_per_id() {
        let ids: Vec<_> = ALL.iter().map(|p| p.id).collect();
        assert_eq!(ids, ProfileId::ALL.to_vec());
        for id in ProfileId::ALL {
            assert_eq!(profile(id).id, id, "{}", id.label());
        }
    }

    #[test]
    fn every_profile_meets_its_own_requirements() {
        for p in ALL {
            assert!(p.input_count() >= p.requires.min_inputs, "{}", p.id.label());
            assert!(
                p.output_pair_count() * 2 >= p.requires.min_outputs,
                "{}",
                p.id.label()
            );
            assert!(
                p.channels.playback_pairs.len() * 2 >= p.requires.min_playback,
                "{}",
                p.id.label()
            );
        }
    }

    #[test]
    fn uc_and_ucx_share_topology_but_not_dsp() {
        let uc = profile(ProfileId::UcPc);
        let ucx = profile(ProfileId::UcxIf0);
        assert_eq!(uc.input_count(), ucx.input_count());
        assert_eq!(uc.output_pair_count(), ucx.output_pair_count());
        assert!(!uc.dsp);
        assert!(ucx.dsp);
        assert_eq!(uc.meters.layout, crate::profile::MeterLayout::UcClass1);
        assert_eq!(ucx.meters.layout, crate::profile::MeterLayout::UcxIf1);
    }

    #[test]
    fn output_volume_is_a_device_readback() {
        for id in [ProfileId::UcPc, ProfileId::UcxIf0] {
            let p = profile(id);
            assert_eq!(
                p.output_op(Operation::Volume),
                ReadPolicy::Device,
                "{}",
                id.label()
            );
        }
        // The Babyface-classic has no output readback: the host model
        // holds the masters, like its input gains.
        let bf = profile(ProfileId::BabyfaceClassic);
        assert_eq!(bf.output_op(Operation::Volume), ReadPolicy::Host);
        assert_eq!(bf.input_op(Operation::Gain), ReadPolicy::Host);
        assert!(bf.globals.contains(crate::profile::GlobalControl::ClockSource));
        assert_eq!(bf.clock_sources, &["Internal", "Optical In"]);
        assert!(bf.meters.playback);
    }

    #[test]
    fn every_profile_carries_both_tmfx_classes() {
        use crate::profile::{IoClass, ProfileId, SettingsClass};
        // Settings class follows the factory product table.
        let settings: &[(ProfileId, SettingsClass)] = &[
            (ProfileId::UcPc, SettingsClass::UcBf),
            (ProfileId::BabyfaceClassic, SettingsClass::UcBf),
            (ProfileId::BabyfacePro, SettingsClass::UcBf),
            (ProfileId::MadifacePro, SettingsClass::UcBf),
            (ProfileId::UcxIf0, SettingsClass::UcxUfx),
            (ProfileId::Ufx, SettingsClass::UcxUfx),
            (ProfileId::Fireface802, SettingsClass::UcxUfx),
            (ProfileId::UfxPlus, SettingsClass::UfxP),
            (ProfileId::UfxIi, SettingsClass::UfxP),
            (ProfileId::UfxIii, SettingsClass::UfxP),
            (ProfileId::MultifaceIii, SettingsClass::UsbH19),
            (ProfileId::MultifaceDante, SettingsClass::UsbH19),
            (ProfileId::UcIi, SettingsClass::UsbH19),
            (ProfileId::UcxIi, SettingsClass::UsbH19),
            (ProfileId::DigifaceAes, SettingsClass::UsbH19),
            (ProfileId::BabyfaceProFx, SettingsClass::UsbH19),
            (ProfileId::DigifaceDante, SettingsClass::Df),
            (ProfileId::DigifaceRavenna, SettingsClass::Df),
            (ProfileId::MadifaceUsb, SettingsClass::Hm),
            (ProfileId::DigifaceUsb, SettingsClass::Hm),
        ];
        for (id, class) in settings {
            assert_eq!(id.settings_class(), *class, "{}", id.label());
            assert_eq!(profile(*id).settings_class(), *class, "{}", id.label());
        }
        // IO class follows the per-class device claim lists (USB).
        let io: &[(ProfileId, IoClass)] = &[
            (ProfileId::UcPc, IoClass::Uc),
            (ProfileId::Ufx, IoClass::Ux),
            (ProfileId::BabyfaceClassic, IoClass::Bf),
            (ProfileId::BabyfacePro, IoClass::Bf),
            (ProfileId::UcxIf0, IoClass::Ucx),
            (ProfileId::UcIi, IoClass::Ucx),
            (ProfileId::UcxIi, IoClass::Ucx),
            (ProfileId::BabyfaceProFx, IoClass::Ucx),
            (ProfileId::Fireface802, IoClass::Ff802),
            (ProfileId::MadifaceUsb, IoClass::MfxtUsb3),
            (ProfileId::UfxPlus, IoClass::MfxtUsb3),
            (ProfileId::MadifacePro, IoClass::MfxtUsb3),
            (ProfileId::UfxIi, IoClass::MfxtUsb3),
            (ProfileId::DigifaceUsb, IoClass::MfxtUsb3),
            (ProfileId::DigifaceDante, IoClass::MfxtUsb3),
            (ProfileId::MultifaceIii, IoClass::MfxtUsb3),
            (ProfileId::MultifaceDante, IoClass::MfxtUsb3),
            (ProfileId::DigifaceAes, IoClass::MfxtUsb3),
            (ProfileId::DigifaceRavenna, IoClass::MfxtUsb3),
            (ProfileId::UfxIii, IoClass::MfxtUsb3),
        ];
        for (id, class) in io {
            assert_eq!(id.io_class(), *class, "{}", id.label());
            assert_eq!(profile(*id).io_class(), *class, "{}", id.label());
        }
        // Personalities sharing a model share its classes.
        for id in ProfileId::ALL {
            let _ = id.settings_class();
            let _ = id.io_class();
            assert_ne!(id.io_class(), IoClass::UfxPtb, "{}", id.label());
        }
    }

    #[test]
    fn switches_without_readback_are_host_held() {
        let uc = profile(ProfileId::UcPc);
        assert_eq!(uc.input_op(Operation::Phantom), ReadPolicy::Host);
        assert_eq!(uc.input_op(Operation::Gain), ReadPolicy::Device);
    }
}
