//! Device discovery: the USB MIDI ports a controller can live on.
//! See `TOTALCONTROL-CONTROLLER-SPEC.md` §5.

use std::path::{Path, PathBuf};

/// One rawmidi device of a card. The card number is resolved at open time
/// and never stored; the persistence key is [`persistence_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiDevice {
    pub card_id: String,
    pub card: u32,
    pub midi: u32,
    pub description: String,
    pub is_usb: bool,
}

impl MidiDevice {
    /// The display string of §5.1, `Card Name — MIDI 1`.
    pub fn display(&self) -> String {
        let name = self
            .description
            .rsplit(" - ")
            .next()
            .unwrap_or(&self.description);
        format!("{name} — MIDI {}", self.midi + 1)
    }

    /// Whether this device is the RME ARC USB: card id `ARC`, the port match
    /// of the shipped RME_ARC_USB_MIDI definition. The ARC USB runs through
    /// the ARC surface configuration, never through the generic controller
    /// list.
    pub fn is_arc_usb(&self) -> bool {
        self.card_id == "ARC"
    }

    pub fn port(&self) -> crate::controllers::mackie::MidiPort {
        crate::controllers::mackie::MidiPort { card: self.card, device: self.midi }
    }
}

/// The persistence key of one device in a discovered list
/// (CONTROLLER-SPEC §10 counting law): `device:<i>` for the unit card,
/// `<card_id>:<i>` for any other card. Each `<i>` is the device's ordinal
/// among its own card's ports in the list, in rawmidi order. A USB card
/// never shifts a unit port's key, and a gap in rawmidi numbering never
/// shifts a later port's key on the same card.
pub fn persistence_key(devices: &[MidiDevice], device: &MidiDevice, unit_card_id: &str) -> String {
    let ordinal = devices
        .iter()
        .filter(|d| d.card_id == device.card_id && d.midi < device.midi)
        .count();
    if device.card_id == unit_card_id {
        format!("device:{ordinal}")
    } else {
        format!("{}:{ordinal}", device.card_id)
    }
}

/// Whether a resolved sysfs path sits under a USB bus: one component is
/// a root hub's `usb<N>` directory. The raw `/sys/class/sound/card<N>/device`
/// symlink text is relative (`../../../1-7:1.0`) and names no bus.
fn path_is_usb(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.len() > 3
            && s.starts_with("usb")
            && s[3..].chars().all(|ch| ch.is_ascii_digit())
    })
}

/// Whether ALSA card `card` sits on a USB bus: canonicalise its sysfs
/// device symlink, then apply [`path_is_usb`].
pub fn card_is_usb(card: u32) -> bool {
    std::fs::canonicalize(format!("/sys/class/sound/card{card}/device"))
        .map(|p| path_is_usb(&p))
        .unwrap_or(false)
}

/// Every rawmidi device of every card, USB cards flagged. Reads
/// `/proc/asound/cards` and the per-card midi nodes; a card is USB when its
/// device path resolves under a USB bus.
pub fn all_devices() -> Vec<MidiDevice> {
    let Ok(cards) = std::fs::read_to_string("/proc/asound/cards") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in cards.lines() {
        // " 2 [FirefaceUC     ]: FirefaceUSB - Fireface UC"
        let Some(open) = line.find('[') else { continue };
        let Some(close) = line.find(']') else { continue };
        let card_id = line[open + 1..close].trim().to_string();
        let Ok(card) = line[..open].trim().parse::<u32>() else {
            continue;
        };
        let description = line[close + 1..]
            .trim_start_matches(':')
            .trim()
            .to_string();
        let is_usb = card_is_usb(card);
        for midi in 0..8u32 {
            let node = PathBuf::from(format!("/proc/asound/card{card}/midi{midi}"));
            if !node.exists() {
                break;
            }
            out.push(MidiDevice {
                card_id: card_id.clone(),
                card,
                midi,
                description: description.clone(),
                is_usb,
            });
        }
    }
    out
}

/// The devices the controller listbox shows: every USB MIDI port plus the
/// open unit's own ports.
pub fn controller_devices(unit_card_id: &str) -> Vec<MidiDevice> {
    all_devices()
        .into_iter()
        .filter(|d| (d.is_usb || d.card_id == unit_card_id) && !d.is_arc_usb())
        .collect()
}

/// Protocol preselection (§5.3), rules 2 and 3: file name equals the card
/// id, then a `match` fragment of the description.
pub fn preselect<'a>(
    device: &MidiDevice,
    protocols: &'a [super::load::LoadedProtocol],
) -> Option<&'a str> {
    let normalize = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let card_norm = normalize(&device.card_id);
    for p in protocols {
        let Some(map) = &p.map else { continue };
        let file_norm = normalize(&p.file_name.trim_end_matches(".json"));
        if !card_norm.is_empty() && file_norm == card_norm {
            return Some(&map.id);
        }
    }
    // The definition's own port match.
    for p in protocols {
        let Some(map) = &p.map else { continue };
        let Some(pm) = &map.port.match_ else { continue };
        if pm.card_id.as_deref() == Some(device.card_id.as_str()) {
            return Some(&map.id);
        }
        if pm
            .description
            .as_deref()
            .map(|d| device.description.contains(d))
            .unwrap_or(false)
        {
            return Some(&map.id);
        }
    }
    for p in protocols {
        let Some(map) = &p.map else { continue };
        if map
            .match_fragments
            .iter()
            .any(|frag| device.description.contains(frag.as_str()))
        {
            return Some(&map.id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_key() {
        let d = MidiDevice {
            card_id: "ARC".into(),
            card: 3,
            midi: 0,
            description: "ARC - ARC USB".into(),
            is_usb: true,
        };
        assert!(d.is_arc_usb());
        assert_eq!(d.display(), "ARC USB — MIDI 1");
        assert_eq!(persistence_key(&[d.clone()], &d, "FirefaceUCX"), "ARC:0");
    }

    #[test]
    fn persistence_keys_count_each_card_separately() {
        let dev = |card_id: &str, card: u32, midi: u32| MidiDevice {
            card_id: card_id.into(),
            card,
            midi,
            description: "x".into(),
            is_usb: true,
        };
        // A USB card enumerated before the unit, and a gap in the unit's
        // rawmidi numbering (no midi 2): the unit's third port is still
        // `device:2`, and the USB port keeps its own card's key.
        let devices = vec![
            dev("OtherCard", 5, 0),
            dev("FirefaceUCX", 2, 0),
            dev("FirefaceUCX", 2, 1),
            dev("FirefaceUCX", 2, 3),
        ];
        assert_eq!(persistence_key(&devices, &devices[0], "FirefaceUCX"), "OtherCard:0");
        assert_eq!(persistence_key(&devices, &devices[1], "FirefaceUCX"), "device:0");
        assert_eq!(persistence_key(&devices, &devices[3], "FirefaceUCX"), "device:2");
    }

    #[test]
    fn usb_path_detection_reads_the_resolved_bus() {
        // The Fireface UC on this class of host: the class symlink is
        // relative and bus-less, its canonical target is not.
        assert!(path_is_usb(Path::new(
            "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-7/1-7:1.0"
        )));
        assert!(path_is_usb(Path::new(
            "/sys/devices/pci0000:00/0000:00:14.0/usb2/2-1/2-1:1.0"
        )));
        // An HDA card: PCI path, no usb<N> component.
        assert!(!path_is_usb(Path::new(
            "/sys/devices/pci0000:00/0000:00:1f.3/sound/card2"
        )));
        // The unresolved relative link text the old test read.
        assert!(!path_is_usb(Path::new("../../../1-7:1.0")));
    }

    #[test]
    fn enumeration_survives_a_missing_proc() {
        // On a host without /proc/asound the list is empty, never a panic.
        let _ = all_devices();
    }
}