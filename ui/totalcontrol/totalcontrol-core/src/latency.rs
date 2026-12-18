//! The measured device latency span and its output/input split.
//!
//! The device span D is measured by the output-5 to input-5 loopback after the
//! live host queue is removed. The output half A is the playback bus delivery
//! plus the output converter; the input half B is the remainder. The live host
//! `snd_pcm_delay` is added by the caller, so every buffer is counted once.
//!
//! Only D is measured. The converter half is vendor data and the digital
//! remainder is the model. A rate without a D measurement has no B; the output
//! side falls back to the horizon A.

/// The transport/personality whose measured span applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Personality {
    /// UCX isochronous interface 0, four-packet URB default.
    UcxIf0,
    /// UCX interrupt interface 5, short URB.
    UcxIf5,
    /// UC PC interrupt transport.
    UcPc,
    /// UC AP isochronous transport.
    UcAp,
}

impl Personality {
    /// Resolve a personality from the device's short personality label
    /// (`IF0`, `IF5`, `PC`, `AP`).
    pub fn from_label(label: Option<&str>) -> Option<Self> {
        match label {
            Some("IF0") => Some(Personality::UcxIf0),
            Some("IF5") => Some(Personality::UcxIf5),
            Some("PC") => Some(Personality::UcPc),
            Some("AP") => Some(Personality::UcAp),
            _ => None,
        }
    }

    /// Resolve from the model and transport when the short label is absent.
    /// The UCX interrupt transport is IF5 and its isochronous transport is
    /// IF0. The UC needs its PC/AP label: the model alone cannot decide.
    pub fn from_model(model: &str, label: Option<&str>, iso: bool) -> Option<Self> {
        if let Some(personality) = Self::from_label(label) {
            return Some(personality);
        }
        if model.contains("UCX") {
            Some(if iso {
                Personality::UcxIf0
            } else {
                Personality::UcxIf5
            })
        } else {
            None
        }
    }
}

/// The device output half A at `rate`, in frames. `None` when the rate has no
/// measured span.
pub fn device_out(personality: Personality, rate: u32) -> Option<u32> {
    split(personality, rate).map(|(out, _)| out)
}

/// The device input half B at `rate`, in frames. `None` when the rate has no
/// measured span.
pub fn device_in(personality: Personality, rate: u32) -> Option<u32> {
    split(personality, rate).map(|(_, input)| input)
}

/// The measured device span D at `rate`, in frames.
pub fn span(personality: Personality, rate: u32) -> Option<u32> {
    use Personality::*;
    match (personality, rate) {
        (UcxIf0, 32_000) => Some(66),
        (UcxIf0, 44_100) => Some(73),
        (UcxIf0, 48_000) => Some(76),
        (UcxIf0, 64_000) => Some(96),
        (UcxIf0, 88_200) => Some(111),
        (UcxIf0, 96_000) => Some(116),
        (UcxIf0, 128_000) => Some(159),
        (UcxIf0, 176_400) => Some(171),
        (UcxIf0, 192_000) => Some(199),
        (UcPc, 32_000 | 44_100 | 48_000) => Some(119),
        (UcPc, 64_000 | 88_200 | 96_000) => Some(159),
        (UcPc, 128_000 | 176_400 | 192_000) => Some(233),
        (UcAp, 32_000) => Some(111),
        (UcAp, 44_100) => Some(118),
        (UcAp, 48_000) => Some(121),
        (UcAp, 88_200) => Some(157),
        (UcAp, 96_000) => Some(163),
        (UcAp, 176_400) => Some(223),
        (UcAp, 192_000) => Some(241),
        (UcxIf5, 32_000 | 44_100 | 48_000) => Some(74),
        (UcxIf5, 64_000 | 88_200 | 96_000) => Some(112),
        (UcxIf5, 128_000 | 176_400 | 192_000) => Some(192),
        _ => None,
    }
}

/// Split the device span with the vendor converter delays. The UCX uses DA 7
/// and AD 14 at 1x/2x, 11 at 4x. The UC uses DA 28 and AD 43.2 at 1x/2x, 38.2
/// at 4x. The digital remainder is symmetric; the odd frame goes to the input
/// half.
pub fn split(personality: Personality, rate: u32) -> Option<(u32, u32)> {
    let d = span(personality, rate)?;
    match personality {
        Personality::UcxIf0 | Personality::UcxIf5 => {
            let ad = if rate > 96_000 { 11 } else { 14 };
            let da = 7;
            let digital = d.saturating_sub(ad + da);
            let out = da + digital / 2;
            Some((out, d - out))
        }
        Personality::UcPc | Personality::UcAp => {
            let ad = if rate > 96_000 { 38.2 } else { 43.2 };
            let da = 28.0;
            let digital = d as f32 - (ad + da);
            let out = (da + digital / 2.0).round() as u32;
            Some((out, d - out))
        }
    }
}

/// The device output half A for display: the measured split when the rate
/// has one, else the horizon A for a known personality. A device with no
/// measured personality has no device term at all and returns `None`; the
/// caller then shows no latency value instead of an invented one.
pub fn device_out_or_horizon(personality: Option<Personality>, rate: u32) -> Option<u32> {
    personality
        .and_then(|p| device_out(p, rate))
        .or_else(|| personality.map(|_| horizon_out(rate)))
}

/// The playback horizon A used when a rate has no measured span: 12.5
/// microframes of bus delivery plus the converter half.
pub fn horizon_out(rate: u32) -> u32 {
    let bus = ((25u64 * rate as u64) + 8_000) / 16_000;
    bus as u32 + converter_frames(rate)
}

/// The converter round trip's host half used by the horizon fallback: 13
/// frames at 44.1/48/96 kHz, 12 at 192 kHz.
fn converter_frames(rate: u32) -> u32 {
    if rate > 96_000 {
        12
    } else {
        13
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_personality_label_wins_and_the_model_is_the_fallback() {
        assert_eq!(
            Personality::from_model("Fireface UCX", Some("IF5"), false),
            Some(Personality::UcxIf5)
        );
        assert_eq!(
            Personality::from_model("Fireface UCX", Some("IF0"), true),
            Some(Personality::UcxIf0)
        );
        assert_eq!(
            Personality::from_model("Fireface UCX", None, false),
            Some(Personality::UcxIf5)
        );
        assert_eq!(
            Personality::from_model("Fireface UCX", None, true),
            Some(Personality::UcxIf0)
        );
        assert_eq!(
            Personality::from_model("Fireface UC", Some("PC"), false),
            Some(Personality::UcPc)
        );
        assert_eq!(
            Personality::from_model("Fireface UC", None, false),
            None
        );
        assert_eq!(Personality::from_model("Fireface UCX", Some("?"), false), Some(Personality::UcxIf5));
    }

    #[test]
    fn the_ucx_if0_span_splits_with_the_vendor_converters() {
        assert_eq!(span(Personality::UcxIf0, 44_100), Some(73));
        assert_eq!(split(Personality::UcxIf0, 44_100), Some((33, 40)));
        assert_eq!(split(Personality::UcxIf0, 48_000), Some((34, 42)));
        assert_eq!(split(Personality::UcxIf0, 64_000), Some((44, 52)));
        assert_eq!(split(Personality::UcxIf0, 88_200), Some((52, 59)));
        assert_eq!(split(Personality::UcxIf0, 96_000), Some((54, 62)));
        assert_eq!(split(Personality::UcxIf0, 128_000), Some((77, 82)));
        assert_eq!(split(Personality::UcxIf0, 176_400), Some((83, 88)));
        assert_eq!(split(Personality::UcxIf0, 192_000), Some((97, 102)));
        assert_eq!(span(Personality::UcxIf0, 64_000), Some(96));
        assert_eq!(span(Personality::UcxIf0, 22_050), None);
        assert_eq!(device_out(Personality::UcxIf0, 48_000), Some(34));
        assert_eq!(device_in(Personality::UcxIf0, 48_000), Some(42));
    }

    #[test]
    fn the_ucx_if5_span_is_the_unit_alone() {
        assert_eq!(span(Personality::UcxIf5, 48_000), Some(74));
        assert_eq!(span(Personality::UcxIf5, 96_000), Some(112));
        assert_eq!(span(Personality::UcxIf5, 176_400), Some(192));
        assert_eq!(split(Personality::UcxIf5, 48_000), Some((33, 41)));
        assert_eq!(split(Personality::UcxIf5, 96_000), Some((52, 60)));
        assert_eq!(split(Personality::UcxIf5, 192_000), Some((94, 98)));
        assert_eq!(device_out(Personality::UcxIf5, 48_000), Some(33));
        assert_eq!(device_in(Personality::UcxIf5, 48_000), Some(41));
    }

    #[test]
    fn the_uc_spans_use_the_uc_converters() {
        assert_eq!(span(Personality::UcPc, 44_100), Some(119));
        assert_eq!(split(Personality::UcPc, 48_000), Some((52, 67)));
        assert_eq!(split(Personality::UcPc, 64_000), Some((72, 87)));
        assert_eq!(split(Personality::UcPc, 88_200), Some((72, 87)));
        assert_eq!(split(Personality::UcPc, 96_000), Some((72, 87)));
        assert_eq!(split(Personality::UcPc, 128_000), Some((111, 122)));
        assert_eq!(split(Personality::UcPc, 176_400), Some((111, 122)));
        assert_eq!(split(Personality::UcPc, 192_000), Some((111, 122)));
        assert_eq!(span(Personality::UcAp, 44_100), Some(118));
        assert_eq!(split(Personality::UcAp, 32_000), Some((48, 63)));
        assert_eq!(split(Personality::UcAp, 44_100), Some((51, 67)));
        assert_eq!(split(Personality::UcAp, 48_000), Some((53, 68)));
        assert_eq!(split(Personality::UcAp, 88_200), Some((71, 86)));
        assert_eq!(split(Personality::UcAp, 96_000), Some((74, 89)));
        assert_eq!(split(Personality::UcAp, 176_400), Some((106, 117)));
        assert_eq!(split(Personality::UcAp, 192_000), Some((115, 126)));
        assert_eq!(span(Personality::UcAp, 192_000), Some(241));
    }

    #[test]
    fn the_horizon_fallback_covers_an_unmeasured_rate() {
        assert_eq!(horizon_out(32_000), 63);
        assert_eq!(horizon_out(44_100), 82);
        assert_eq!(horizon_out(48_000), 88);
        assert_eq!(horizon_out(88_200), 151);
        assert_eq!(horizon_out(96_000), 163);
        assert_eq!(horizon_out(176_400), 288);
        assert_eq!(horizon_out(192_000), 312);
    }

    #[test]
    fn no_personality_means_no_device_term() {
        // The Babyface-classic has no measured personality. It must not
        // inherit the horizon formula invented for measured devices.
        assert_eq!(device_out_or_horizon(None, 48_000), None);
        assert_eq!(device_out_or_horizon(None, 192_000), None);
        // A known personality keeps the horizon at an unmeasured rate.
        assert_eq!(
            device_out_or_horizon(Some(Personality::UcxIf0), 22_050),
            Some(horizon_out(22_050))
        );
        // A measured rate returns the measured split.
        assert_eq!(
            device_out_or_horizon(Some(Personality::UcxIf0), 48_000),
            device_out(Personality::UcxIf0, 48_000)
        );
    }
}
