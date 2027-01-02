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
pub mod digiface_avb;
pub mod madiface_xt;
pub mod multiface_dante;
pub mod multiface_iii;
pub mod rme_usb_io;
pub mod usb_madi;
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
pub const ALL: [&DeviceProfile; 29] = [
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
    &madiface_xt::PROFILE,
    &madiface_xt::PROFILE_USB2,
    &ufx_iii::PROFILE_USB2,
    &ufx_plus::PROFILE_USB2,
    &digiface_avb::PROFILE,
    &rme_usb_io::PROFILE,
    &usb_madi::PROFILE,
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
        ProfileId::MadifaceXt => &madiface_xt::PROFILE,
        ProfileId::MadifaceXtUsb2 => &madiface_xt::PROFILE_USB2,
        ProfileId::UfxIiiUsb2 => &ufx_iii::PROFILE_USB2,
        ProfileId::UfxPlusUsb2 => &ufx_plus::PROFILE_USB2,
        ProfileId::DigifaceAvb => &digiface_avb::PROFILE,
        ProfileId::RmeUsbIo => &rme_usb_io::PROFILE,
        ProfileId::UsbMadi => &usb_madi::PROFILE,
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
        // UCX has a balance register. Babyface Pro and MADIface Pro
        // inherit the classic host-derived law (their specifications
        // state no balance difference from the classic).
        for name in [
            "Fireface UC",
            "Babyface-classic",
            "Babyface Pro",
            "MADIface Pro",
        ] {
            let p = by_model_name(name).expect(name);
            assert!(p.capabilities().output_balance_derived, "{name}");
            assert!(p.capabilities().output_balance, "{name}");
        }
        let ucx = by_model_name("Fireface UCX").expect("UCX");
        assert!(!ucx.capabilities().output_balance_derived);
        assert!(ucx.capabilities().output_balance);
    }

    #[test]
    fn production_capabilities_match_verified_support_matrix() {
        // Full derived capability row for each production device,
        // fixed against the verified TotalMix FX support matrix
        // (UC/UCX/Babyface rows). Two Babyface-classic cells are
        // layer-explained, not matrix literals: input Instrument
        // (Hi-Z input 2, classic specification) and derived output
        // balance (host-derived volumes, no device register).
        use crate::capabilities::DeviceCapabilities;
        let uc = DeviceCapabilities {
            protocol_features: false,
            eq: false,
            low_cut: false,
            loopback: true,
            no_trim: true,
            record_arm: false,
            talkback: true,
            talkback_receive: true,
            dim: true,
            speaker_b: true,
            cue: true,
            control_room: true,
            phase: true,
            phase_without_eq: true,
            output_phase: true,
            output_balance: true,
            output_balance_derived: true,
            stereo_split: true,
            matrix_cells: true,
            class_compliant: false,
            input_phantom: true,
            input_pad: true,
            input_level: false,
            input_autoset: false,
            line_in_ref_group58: false,
            midi_ports: 2,
            dynamics: false,
            fx: false,
            pitch: true,
            width: false,
            channel_width: true,
            ms_proc: true,
            an12: false,
            input_link: false,
            eq_for_record: false,
            optical_out: true,
            optical_out_fs: false,
            spdif_professional: true,
            word_clock_single_speed: true,
            global_line_refs: true,
            word_clock_termination: true,
            standalone_midi: false,
            clock_writable: true,
            phones_paths: 4,
            input_source: false,
            word_clock_output: false,
        };
        assert_eq!(profile(ProfileId::UcPc).capabilities(), uc);
        assert_eq!(profile(ProfileId::UcAp).capabilities(), uc);

        let ucx = DeviceCapabilities {
            protocol_features: true,
            eq: true,
            low_cut: true,
            loopback: true,
            no_trim: true,
            record_arm: true,
            talkback: true,
            talkback_receive: true,
            dim: true,
            speaker_b: true,
            cue: true,
            control_room: true,
            phase: true,
            phase_without_eq: false,
            output_phase: true,
            output_balance: true,
            output_balance_derived: false,
            stereo_split: true,
            matrix_cells: true,
            class_compliant: false,
            input_phantom: true,
            input_pad: false,
            input_level: true,
            input_autoset: true,
            line_in_ref_group58: true,
            midi_ports: 2,
            dynamics: true,
            fx: true,
            pitch: true,
            width: false,
            channel_width: true,
            ms_proc: true,
            an12: false,
            input_link: false,
            eq_for_record: true,
            optical_out: true,
            optical_out_fs: false,
            spdif_professional: true,
            word_clock_single_speed: true,
            global_line_refs: false,
            word_clock_termination: true,
            standalone_midi: true,
            clock_writable: true,
            phones_paths: 4,
            input_source: false,
            word_clock_output: false,
        };
        assert_eq!(profile(ProfileId::UcxIf0).capabilities(), ucx);
        assert_eq!(profile(ProfileId::UcxIf5).capabilities(), ucx);

        let classic = DeviceCapabilities {
            protocol_features: false,
            eq: false,
            low_cut: false,
            loopback: false,
            no_trim: false,
            record_arm: false,
            talkback: false,
            talkback_receive: false,
            dim: false,
            speaker_b: false,
            cue: false,
            control_room: false,
            phase: false,
            phase_without_eq: false,
            output_phase: false,
            output_balance: true,
            output_balance_derived: true,
            stereo_split: false,
            matrix_cells: false,
            class_compliant: false,
            input_phantom: true,
            input_pad: false,
            input_level: false,
            input_autoset: false,
            line_in_ref_group58: false,
            midi_ports: 1,
            dynamics: false,
            fx: false,
            pitch: true,
            width: false,
            channel_width: false,
            ms_proc: false,
            an12: false,
            input_link: false,
            eq_for_record: true,
            optical_out: true,
            optical_out_fs: false,
            spdif_professional: true,
            word_clock_single_speed: false,
            global_line_refs: false,
            word_clock_termination: false,
            standalone_midi: false,
            clock_writable: true,
            phones_paths: 4,
            input_source: false,
            word_clock_output: false,
        };
        assert_eq!(profile(ProfileId::BabyfaceClassic).capabilities(), classic);
    }

    #[test]
    fn clock_writable_names_exactly_the_word_pair_babyface_and_settings_law_profiles() {
        use crate::profile::ProfileId;
        for id in ProfileId::ALL {
            let expected = matches!(
                id,
                ProfileId::UcPc
                    | ProfileId::UcAp
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::BabyfaceClassic
                    | ProfileId::BabyfacePro
                    | ProfileId::Ufx
                    | ProfileId::Fireface802
                    | ProfileId::UcxIi
                    | ProfileId::UcIi
                    | ProfileId::BabyfaceProFx
                    | ProfileId::MadifaceXt
                    | ProfileId::MadifaceXtUsb2
                    | ProfileId::MadifaceUsb
                    | ProfileId::MadifacePro
                    | ProfileId::DigifaceUsb
                    | ProfileId::DigifaceAes
                    | ProfileId::MultifaceIii
                    | ProfileId::UfxIi
                    | ProfileId::UfxIii
                    | ProfileId::UfxIiiUsb2
                    | ProfileId::UfxPlus
                    | ProfileId::UfxPlusUsb2
                    | ProfileId::UsbMadi
                    | ProfileId::RmeUsbIo
                    | ProfileId::DigifaceAvb
            );
            assert_eq!(profile(id).clock_writable(), expected, "{id:?}");
            assert_eq!(profile(id).capabilities().clock_writable, expected, "{id:?}");
        }
    }

    #[test]
    fn settings_rows_name_exactly_the_decoded_profiles() {
        use crate::profile::{GlobalControl, ProfileId};
        for id in ProfileId::ALL {
            let p = profile(id);
            let caps = p.capabilities();
            // Termination: word-pair UC/UCX, UCX II and UC II
            // (register 0x17 bit 0), plus the MADIface-driver UFX
            // products (register 0x10 bit 9). UFX, Fireface 802
            // and Babyface Pro FX carry the global but no decoded
            // termination position.
            let termination = matches!(
                id,
                ProfileId::UcPc
                    | ProfileId::UcAp
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::UcxIi
                    | ProfileId::UcIi
                    | ProfileId::UfxIi
                    | ProfileId::UfxIii
                    | ProfileId::UfxIiiUsb2
                    | ProfileId::UfxPlus
                    | ProfileId::UfxPlusUsb2
            );
            assert_eq!(caps.word_clock_termination, termination, "{id:?}");
            // The standalone-MIDI gate word `0x3d43` stands on the
            // UCX profiles and the Fireface 802 only.
            assert_eq!(
                caps.standalone_midi,
                matches!(
                    id,
                    ProfileId::UcxIf0 | ProfileId::UcxIf5 | ProfileId::Fireface802
                ),
                "{id:?}"
            );
            // Optical out: the OpticalFormat-global profiles except
            // the MADIface-driver UFX products, which have no
            // decoded optical-out write position.
            let optical = matches!(
                id,
                ProfileId::UcPc
                    | ProfileId::UcAp
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::BabyfaceClassic
                    | ProfileId::BabyfacePro
                    | ProfileId::Ufx
                    | ProfileId::Fireface802
                    | ProfileId::UcxIi
                    | ProfileId::UcIi
                    | ProfileId::BabyfaceProFx
            );
            assert_eq!(caps.optical_out, optical, "{id:?}");
            // SPDIF professional: the SpdifProfessional-global
            // profiles. The MADIface-driver UFX products carry the
            // global; only their optical row is gated off above.
            // Babyface classic and Pro carry the field in the same
            // settings law (internal types 1 and 13).
            let spdif = matches!(
                id,
                ProfileId::UcPc
                    | ProfileId::UcAp
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::BabyfaceClassic
                    | ProfileId::BabyfacePro
                    | ProfileId::BabyfaceProFx
                    | ProfileId::Ufx
                    | ProfileId::UfxIi
                    | ProfileId::UfxIii
                    | ProfileId::UfxPlus
                    | ProfileId::Fireface802
                    | ProfileId::UcxIi
                    | ProfileId::UcIi
                    | ProfileId::UfxIiiUsb2
                    | ProfileId::UfxPlusUsb2
            );
            assert_eq!(caps.spdif_professional, spdif, "{id:?}");
            // Single-speed word clock: the WordClock-global profiles
            // except the Babyface types, whose bit 6 carries EQ for
            // Record inverted instead.
            let single = spdif
                && !matches!(
                    id,
                    ProfileId::BabyfaceClassic
                        | ProfileId::BabyfacePro
                        | ProfileId::BabyfaceProFx
                );
            assert_eq!(caps.word_clock_single_speed, single, "{id:?}");
            // EQ for Record (inverted everywhere): the three
            // Babyface profiles on bit 6 through the vendor and
            // packed setters, the UCX profiles through the
            // word-pair options word, and the packed UFX, Fireface
            // 802, UC II and UCX II on bit 8 beside single-speed.
            // The MADIface-driver UFX profiles carry no decoded
            // EQ write (bit 8 is SPDIF professional there), so the
            // row must not stand there or on any other profile.
            let eq_for_record = matches!(
                id,
                ProfileId::BabyfaceClassic
                    | ProfileId::BabyfacePro
                    | ProfileId::BabyfaceProFx
                    | ProfileId::UcxIf0
                    | ProfileId::UcxIf5
                    | ProfileId::Ufx
                    | ProfileId::Fireface802
                    | ProfileId::UcIi
                    | ProfileId::UcxIi
            );
            assert_eq!(caps.eq_for_record, eq_for_record, "{id:?}");
            // Global references: UC plus the five packed
            // settings-law profiles.
            let refs = matches!(
                id,
                ProfileId::UcPc
                    | ProfileId::UcAp
                    | ProfileId::Ufx
                    | ProfileId::Fireface802
                    | ProfileId::UcxIi
                    | ProfileId::UcIi
                    | ProfileId::BabyfaceProFx
            );
            assert_eq!(caps.global_line_refs, refs, "{id:?}");
            assert_eq!(p.global_line_refs(), refs, "{id:?}");
        }
    }

    #[test]
    fn capability_gates_match_descriptor_evidence_on_experimental_profiles() {
        use crate::profile::GlobalControl;
        // Digiface AES: descriptor head carries Pad (field 0x14), no
        // FxSend and no reference-level field; settings carry only
        // clock source and sample rate.
        let aes = profile(ProfileId::DigifaceAes);
        let caps = aes.capabilities();
        assert!(caps.input_pad, "Digiface AES pad");
        assert!(caps.input_autoset, "Digiface AES autoset");
        assert!(!caps.fx, "Digiface AES fx");
        assert!(!caps.input_level, "Digiface AES level");
        for control in [
            GlobalControl::Talkback,
            GlobalControl::Dim,
            GlobalControl::SpeakerB,
            GlobalControl::Pitch,
            GlobalControl::EqForRecord,
            GlobalControl::OpticalFormat,
            GlobalControl::WordClockTermination,
            GlobalControl::An12Link,
        ] {
            assert!(!aes.globals.contains(control), "Digiface AES {control:?}");
        }
        assert!(aes.globals.contains(GlobalControl::ClockSource));
        assert!(aes.globals.contains(GlobalControl::SampleRate));

        // Multiface III / Dante: six-entry input head has no AutoSet
        // field; no preamp row offers AutoSet; settings carry only
        // clock source and sample rate.
        for id in [ProfileId::MultifaceIii, ProfileId::MultifaceDante] {
            let p = profile(id);
            let caps = p.capabilities();
            assert!(!caps.input_autoset, "{id:?} autoset");
            assert!(!p.input_ops.contains(Operation::Autoset), "{id:?} op");
            assert!(p.preamps_at(None).iter().all(|r| !r.autoset), "{id:?} rows");
            assert!(!caps.pitch, "{id:?} pitch");
            assert!(!caps.eq_for_record, "{id:?} eq-for-record");
            assert!(!caps.word_clock_termination, "{id:?} termination");
            assert!(!caps.an12, "{id:?} an12");
        }

        // UC II: capability masks carry no Dynamics or FxSend bits;
        // settings carry clock, sample rate and the decoded
        // optical, SPDIF-format, word-clock and reference fields.
        let uc2 = profile(ProfileId::UcIi);
        let caps = uc2.capabilities();
        assert!(!uc2.input_ops.contains(Operation::Dynamics), "UC II dynamics op");
        assert!(!uc2.input_ops.contains(Operation::FxSend), "UC II fx op");
        assert!(!caps.dynamics, "UC II dynamics");
        assert!(!caps.fx, "UC II fx");
        assert!(caps.input_level, "UC II level");
        assert!(!caps.talkback, "UC II talkback");
        assert!(caps.talkback_receive, "UC II talkback receive");
        assert!(!caps.line_in_ref_group58, "UC II grouped ref");
        // Template `0x36` (internal type 33) carries the pitch
        // combo and slider; the DDS law is type-generic, as on
        // the UCX II sibling template.
        assert!(caps.pitch, "UC II pitch");
        // UC II carries the decoded termination position (register
        // `0x17` bit 0, internal type 33).
        assert!(caps.word_clock_termination, "UC II termination");
        assert!(caps.optical_out, "UC II optical out");
        assert!(caps.spdif_professional, "UC II SPDIF format");
        assert!(caps.word_clock_single_speed, "UC II single speed");
        assert!(caps.global_line_refs, "UC II global references");
        assert!(caps.eq_for_record, "UC II EQ for Record");

        // UFX family: spec Pad = no and input rows carry no Pad or
        // Level switch evidence, so the input operation set offers
        // neither. 802 likewise carries no Level operation.
        for id in [
            ProfileId::Ufx,
            ProfileId::UfxIi,
            ProfileId::UfxIii,
            ProfileId::UfxIiiUsb2,
            ProfileId::UfxPlus,
            ProfileId::UfxPlusUsb2,
        ] {
            let p = profile(id);
            assert!(!p.input_ops.contains(Operation::Pad), "{id:?} pad op");
            assert!(!p.input_ops.contains(Operation::Level), "{id:?} level op");
        }
        let p802 = profile(ProfileId::Fireface802);
        assert!(!p802.input_ops.contains(Operation::Level), "802 level op");

        // Babyface Pro FX: descriptor head carries Pad.
        let bpfx = profile(ProfileId::BabyfaceProFx);
        assert!(bpfx.input_ops.contains(Operation::Pad), "BPFX pad op");
        assert!(bpfx.capabilities().input_pad, "BPFX pad");
    }

    #[test]
    fn missed_usb_products_carry_their_decoded_topologies() {
        // MADIface XT: two mic preamps under the version-gated
        // 60/75 dB range law, phantom and AutoSet on, no pad,
        // instrument or level switch.
        let xt = profile(ProfileId::MadifaceXt);
        assert_eq!(xt.input_count(), 196);
        assert_eq!(xt.output_pair_count(), 99);
        assert_eq!(xt.capabilities().input_phantom, true);
        assert_eq!(xt.capabilities().input_autoset, true);
        assert_eq!(xt.capabilities().input_pad, false);
        assert_eq!(xt.capabilities().input_level, false);
        let rows = xt.preamps_at(Some(0x30));
        assert_eq!(rows.len(), 2);
        assert_eq!(xt.preamps[0].gain_max_at(Some(0x30)), 60.0);
        assert_eq!(xt.preamps[0].gain_max_at(Some(0x35)), 75.0);
        assert_eq!(xt.preamps[0].gain_max_at(None), 75.0);
        assert!(rows.iter().all(|r| r.phantom && r.autoset && !r.pad && !r.instrument && !r.level));

        let avb = profile(ProfileId::DigifaceAvb);
        assert_eq!(avb.input_count(), 128);
        assert_eq!(avb.output_pair_count(), 65);
        assert_eq!(avb.channels.playback_pairs.len(), 64);
        assert_eq!(avb.main_display_pairs_at(48000), 65);
        assert_eq!(avb.main_display_pairs_at(192000), 33);

        let io = profile(ProfileId::RmeUsbIo);
        assert_eq!(io.input_count(), 128);
        assert_eq!(io.output_pair_count(), 64);
        assert_eq!(io.main_display_pairs_at(48000), 64);
        assert_eq!(io.main_display_pairs_at(96000), 32);
        assert_eq!(io.main_display_pairs_at(192000), 16);

        let madi = profile(ProfileId::UsbMadi);
        assert_eq!(madi.input_count(), 64);
        assert_eq!(madi.output_pair_count(), 32);
        assert_eq!(madi.main_display_pairs_at(48000), 32);
        assert_eq!(madi.main_display_pairs_at(96000), 16);
        assert_eq!(madi.main_display_pairs_at(192000), 8);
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
                UcPc | UcAp | UcxIf0 | UcxIf5 | Ufx | UfxIi | UfxIii | UfxIiiUsb2 | UcxIi => 2,
                BabyfaceClassic | BabyfacePro | BabyfaceProFx | UfxPlus | UfxPlusUsb2
                | Fireface802 | UcIi | MadifaceXt | MadifaceXtUsb2 => 1,
                MadifacePro | MadifaceUsb | DigifaceUsb | DigifaceAes | DigifaceDante
                | DigifaceRavenna | MultifaceIii | MultifaceDante | DigifaceAvb | RmeUsbIo
                | UsbMadi => 0,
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
            (ProfileId::DigifaceAvb, SettingsClass::Df),
            (ProfileId::RmeUsbIo, SettingsClass::Df),
            (ProfileId::MadifaceUsb, SettingsClass::Hm),
            (ProfileId::DigifaceUsb, SettingsClass::Hm),
            (ProfileId::MadifaceXt, SettingsClass::Hm),
            (ProfileId::UsbMadi, SettingsClass::Hm),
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
            (ProfileId::MadifaceXt, IoClass::MfxtUsb3),
            (ProfileId::DigifaceAvb, IoClass::MfxtUsb3),
            (ProfileId::RmeUsbIo, IoClass::MfxtUsb3),
            (ProfileId::UsbMadi, IoClass::MfxtUsb3),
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
