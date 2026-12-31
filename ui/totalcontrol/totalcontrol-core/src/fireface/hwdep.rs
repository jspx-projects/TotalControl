//! Minimal safe wrapper around the driver's `snd-hwdep` node.
//!
//! The `alsa` crate has no hwdep wrapper, so this module uses `libc` for
//! `ioctl(2)`, `poll(2)` and `read(2)` directly.  It is deliberately small:
//! all device semantics are in the protocol/device modules.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::mem::{size_of, MaybeUninit};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::time::Duration;

use super::abi::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Out,
    In,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub kind: u32,
    pub seq: u32,
    pub flags: u32,
    pub data: Vec<u8>,
}

pub struct Hwdep {
    file: File,
    path: PathBuf,
    card: i32,
}

impl Hwdep {
    /// Open `/dev/snd/hwC{card}D0` and verify the driver serves our ABI.
    pub fn open(card: i32) -> io::Result<Self> {
        let hwdep = Self::open_unchecked(card)?;
        let info = hwdep.info()?;
        // The kernel module is rebuilt per kernel release; a NEWER driver is
        // forward-compatible, an OLDER one cannot serve this build and is
        // *incompatible* (present but unusable, surfaced not hidden). The INFO
        // ioctl encodes the struct size, so a successful read already implies
        // a matching layout.
        if info.abi < ABI_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{}: incompatible driver (hwdep ABI {} < {})",
                    hwdep.path.display(),
                    info.abi,
                    ABI_VERSION
                ),
            ));
        }
        if info.abi != ABI_VERSION {
            // Once per card path: the reconnect probe reopens frequently,
            // and the compatibility fact does not change between opens.
            use std::collections::HashSet;
            use std::sync::{Mutex, OnceLock};
            static WARNED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
            let seen = WARNED.get_or_init(|| Mutex::new(HashSet::new()));
            if seen.lock().unwrap().insert(hwdep.path.clone()) {
                log::warn!(
                    "{}: hwdep ABI {} newer than built {}; compatible, continuing",
                    hwdep.path.display(),
                    info.abi,
                    ABI_VERSION
                );
            }
        }
        Ok(hwdep)
    }

    /// Open without the ABI gate, to enumerate/identify units whose driver
    /// may be incompatible so the selector can list them with a warning.
    pub fn open_unchecked(card: i32) -> io::Result<Self> {
        let path = PathBuf::from(format!("/dev/snd/hwC{card}D0"));
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        Ok(Self { file, path, card })
    }

    pub fn card(&self) -> i32 {
        self.card
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn info(&self) -> io::Result<HwdepInfo> {
        let mut info = MaybeUninit::<HwdepInfo>::zeroed();
        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_INFO as libc::c_ulong,
                info.as_mut_ptr(),
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { info.assume_init() })
    }

    /// The achievable rate/quantum envelope the driver accepts (ABI 5).
    /// Static for a module load; the driver computes it with the same
    /// functions that refine `hw_params`.
    pub fn envelope(&self) -> io::Result<HwdepEnvelope> {
        let mut env = MaybeUninit::<HwdepEnvelope>::zeroed();
        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_ENVELOPE as libc::c_ulong,
                env.as_mut_ptr(),
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { env.assume_init() })
    }

    /// Set the device clock rate while the engine is idle (no PCM owner).
    /// The driver adopts, commits and confirms the rate from the state-word
    /// readback, returning the confirmed rate. Idle-only: an owner holding
    /// the PCM yields `EBUSY`. The server-free idle device-rate setting of
    /// the JACK / direct-ALSA path (ABI 8).
    pub fn set_rate_idle(&self, rate: u32) -> io::Result<u32> {
        let mut r = HwdepSetRate { rate, flags: 0, confirmed: 0, reserved: [0; 5] };
        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_SET_RATE as libc::c_ulong,
                &mut r,
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(r.confirmed)
    }

    /// One EP0 vendor request.  For [`Direction::In`] the returned vector is
    /// the payload the device sent; for [`Direction::Out`] it is empty.
    pub fn vendor(
        &self,
        request: u8,
        direction: Direction,
        value: u16,
        index: u16,
        data: &[u8],
    ) -> io::Result<Vec<u8>> {
        if data.len() > HWDEP_MAX_DATA {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "vendor request payload too large",
            ));
        }
        let mut v: HwdepVendor = unsafe { MaybeUninit::zeroed().assume_init() };
        v.request = request;
        v.direction = match direction {
            Direction::Out => 0,
            Direction::In => 1,
        };
        v.value = value;
        v.index = index;
        v.length = data.len() as u16;
        v.data[..data.len()].copy_from_slice(data);

        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_VENDOR as libc::c_ulong,
                &mut v,
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(match direction {
            Direction::Out => Vec::new(),
            Direction::In => v.data[..v.length as usize].to_vec(),
        })
    }

    /// Send one or more IF1 register words.  The kernel adds the odd parity
    /// bit and splits the burst into device-sized transfers.
    pub fn write_words(&self, words: &[(u16, u16)]) -> io::Result<()> {
        for chunk in words.chunks(HWDEP_MAX_WORDS) {
            let mut w: HwdepWords = unsafe { MaybeUninit::zeroed().assume_init() };
            w.count = chunk.len() as u32;
            for (i, &(addr, value)) in chunk.iter().enumerate() {
                w.words[i] = HwdepWord { addr, value };
            }
            let ret = unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    IOCTL_WRITE_WORDS as libc::c_ulong,
                    &w,
                )
            };
            if ret < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Accumulated diagnostics and watermarks (ABI 9).
    pub fn diagnostics(&self) -> io::Result<HwdepDiagnostics> {
        let mut c = MaybeUninit::<HwdepDiagnostics>::zeroed();
        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_DIAGNOSTICS as libc::c_ulong,
                c.as_mut_ptr(),
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { c.assume_init() })
    }

    /// Historical name for the diagnostics record.
    pub fn counters(&self) -> io::Result<HwdepCounters> {
        self.diagnostics()
    }

    /// One atomic sample of both PCM directions and the device clock.
    pub fn snapshot(&self) -> io::Result<HwdepSnapshot> {
        let mut s = HwdepSnapshot {
            size: size_of::<HwdepSnapshot>() as u32,
            ..Default::default()
        };
        let ret = unsafe {
            libc::ioctl(
                self.file.as_raw_fd(),
                IOCTL_SNAPSHOT as libc::c_ulong,
                &mut s,
            )
        };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(s)
    }

    /// Wait until at least one event is ready.  Returns `false` on timeout.
    pub fn wait(&self, timeout: Duration) -> io::Result<bool> {
        let mut pfd = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let ret = unsafe { libc::poll(&mut pfd, 1, ms) };
        if ret < 0 {
            return Err(io::Error::last_os_error());
        }
        if ret == 0 {
            return Ok(false);
        }
        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "hwdep poll reported an error/hangup",
            ));
        }
        Ok(true)
    }

    /// Read exactly one event record.  Call [`Self::wait`] first (or accept
    /// blocking).
    pub fn read_event(&self) -> io::Result<Event> {
        let mut buf = [0u8; size_of::<HwdepEventHdr>() + EVENT_MAX];
        let mut file = &self.file;
        let n = file.read(&mut buf)?;
        if n < size_of::<HwdepEventHdr>() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short hwdep event",
            ));
        }
        let hdr = HwdepEventHdr {
            kind: u32::from_ne_bytes(buf[0..4].try_into().unwrap()),
            size: u32::from_ne_bytes(buf[4..8].try_into().unwrap()),
            seq: u32::from_ne_bytes(buf[8..12].try_into().unwrap()),
            flags: u32::from_ne_bytes(buf[12..16].try_into().unwrap()),
        };
        let size = hdr.size as usize;
        if size > EVENT_MAX || n < size_of::<HwdepEventHdr>() + size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "bad hwdep event length",
            ));
        }
        Ok(Event {
            kind: hdr.kind,
            seq: hdr.seq,
            flags: hdr.flags,
            data: buf[size_of::<HwdepEventHdr>()..size_of::<HwdepEventHdr>() + size]
                .to_vec(),
        })
    }

    /// True if the card still exists and the driver still answers INFO.
    pub fn is_connected(&self) -> bool {
        if self.info().is_err() {
            return false;
        }
        use std::os::unix::fs::MetadataExt;
        match (self.file.metadata(), std::fs::metadata(&self.path)) {
            (Ok(open), Ok(live)) => open.dev() == live.dev() && open.ino() == live.ino(),
            _ => false,
        }
    }
}

/// One Fireface control card discovered through the hwdep ABI.  Unlike an
/// ALSA card-name lookup this stays valid for several units and tells the
/// caller which model/transport it found.
#[derive(Clone, Debug)]
pub struct Discovered {
    pub card: i32,
    pub info: HwdepInfo,
}

pub fn enumerate() -> Vec<Discovered> {
    enumerate_with(false)
}

/// Like [`enumerate`] but includes units whose driver is ABI-incompatible,
/// so the selector can list them with an "incompatible driver" warning.
pub fn enumerate_all() -> Vec<Discovered> {
    enumerate_with(true)
}

fn enumerate_with(include_incompatible: bool) -> Vec<Discovered> {
    let mut out = Vec::new();
    for card in candidate_cards() {
        let opened = if include_incompatible {
            Hwdep::open_unchecked(card)
        } else {
            Hwdep::open(card)
        };
        let Ok(hw) = opened else {
            continue;
        };
        match hw.info() {
            Ok(info) if is_uc(info.product) || is_ucx(info.product) => {
                out.push(Discovered { card, info });
            }
            Ok(_) => {}
            // The hwdep node exists but does not answer the current INFO
            // layout: an older driver.  The unit is still present, so list
            // it from its sysfs identity instead of hiding it.
            Err(_) if include_incompatible => {
                if let Some(info) = sysfs_info(card) {
                    out.push(Discovered { card, info });
                }
            }
            Err(_) => {}
        }
    }
    out
}

/// Identity of a present card, read from sysfs rather than the hwdep INFO
/// ioctl.  Used when an older driver does not answer the current INFO layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SysfsIdentity {
    pub vendor: u32,
    pub product: u32,
    pub serial: String,
}

/// Read the USB vendor and product ids plus the serial for a sound card from
/// sysfs.
///
/// `/sys/class/sound/cardN/device` is the USB interface; its parent is the
/// USB device that carries the serial.  `uevent` carries `PRODUCT=idVendor/
/// idProduct/bcdDevice` in hex.
pub fn sysfs_identity(card: i32) -> Option<SysfsIdentity> {
    let base = PathBuf::from(format!("/sys/class/sound/card{card}"));
    let uevent = std::fs::read_to_string(base.join("device/uevent")).ok()?;
    let product_line = uevent
        .lines()
        .find_map(|line| line.strip_prefix("PRODUCT="))?;
    let mut parts = product_line.split('/');
    let vendor = u32::from_str_radix(parts.next()?, 16).ok()?;
    let product = u32::from_str_radix(parts.next()?, 16).ok()?;
    let serial = std::fs::read_to_string(base.join("device/../serial"))
        .map(|serial| serial.trim().to_string())
        .unwrap_or_default();
    Some(SysfsIdentity {
        vendor,
        product,
        serial,
    })
}

/// Synthesize the INFO record for a card identified through sysfs.  The ABI
/// is unknown, so it is reported as zero: present but not served by this
/// build, which is exactly the warning the selector shows.
fn sysfs_info(card: i32) -> Option<HwdepInfo> {
    let identity = sysfs_identity(card)?;
    if !is_uc(identity.product) && !is_ucx(identity.product) {
        return None;
    }
    let mut serial = [0u8; 32];
    let bytes = identity.serial.as_bytes();
    let len = bytes.len().min(serial.len() - 1);
    serial[..len].copy_from_slice(&bytes[..len]);
    Some(HwdepInfo {
        abi: 0,
        transport: XPORT_INTERRUPT,
        vendor: identity.vendor,
        product: identity.product,
        serial,
        card: card as u32,
        ..HwdepInfo::default()
    })
}

/// Cards listed as RME/Fireface in `/proc/asound/cards`, with a fallback to
/// scanning the first 32 card slots on systems without procfs.
fn candidate_cards() -> Vec<i32> {
    let mut cards = Vec::new();
    if let Ok(text) = std::fs::read_to_string("/proc/asound/cards") {
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let Some((num, rest)) = line.split_once(':') else {
                continue;
            };
            let haystack = format!("{rest}\n{}", lines.peek().copied().unwrap_or(""));
            if !(haystack.contains("Fireface") || haystack.contains("RME")) {
                continue;
            }
            if let Ok(n) = num
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_start_matches('[')
                .parse::<i32>()
            {
                cards.push(n);
            }
        }
    }
    if cards.is_empty() {
        cards.extend(0..32);
    }
    cards
}

/// A Fireface that is present in Class Compliant (UAC2) mode and therefore
/// has no RME hwdep node.  TotalControl cannot control its mixer; the card must be
/// used through stock ALSA/PipeWire.  This type exists so the UI can say so
/// instead of silently reporting "no device".
#[derive(Clone, Debug)]
pub struct ClassCompliantCard {
    pub card: i32,
    pub name: String,
}

/// Scan `/proc/asound/cards` for Fireface UC/UCX cards that are *not* our
/// vendor-mode hwdep device.  In class-compliant mode the stock
/// `snd-usb-audio` driver owns the card; the RME mixer is unavailable.
pub fn class_compliant_cards() -> Vec<ClassCompliantCard> {
    let Ok(text) = std::fs::read_to_string("/proc/asound/cards") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((num, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(card) = parse_card_number(num) else {
            continue;
        };
        let lower = rest.to_lowercase();
        if !(lower.contains("fireface") && (lower.contains("ucx") || lower.contains("uc"))) {
            continue;
        }
        if !lower.contains("usb-audio") {
            continue;
        }
        if let Ok(hw) = Hwdep::open(card) {
            if let Ok(info) = hw.info() {
                if is_uc(info.product) || is_ucx(info.product) {
                    continue; // proprietary mode, not CC
                }
            }
        }
        out.push(ClassCompliantCard {
            card,
            name: rest.trim().to_string(),
        });
    }
    out
}

fn parse_card_number(s: &str) -> Option<i32> {
    s.trim()
        .split_whitespace()
        .next()?
        .trim_start_matches('[')
        .parse()
        .ok()
}

/// One supported rate and the driver's achievable geometry at it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RateEnv {
    pub rate: u32,
    pub period_floor: u32,
    pub buffer_min: u32,
    pub capture_channels: u32,
    pub playback_channels: u32,
}

/// The driver-reported achievable envelope for the loaded module and device.
/// Static for a module load; re-query on reattach. The driver is the single
/// owner — userspace presents exactly this, never a recomputed copy.
#[derive(Clone, Debug)]
pub struct RateEnvelope {
    pub urb_frames: u32,
    pub nurbs: u32,
    pub iso: bool,
    /// ISO packets in one URB. The pitch ceiling is one microframe capacity,
    /// so the per-URB period floor is divided by this count.
    pub iso_packets: u32,
    pub rates: Vec<RateEnv>,
}

impl RateEnvelope {
    /// The supported rates, in the driver's order.
    pub fn rate_list(&self) -> Vec<u32> {
        self.rates.iter().map(|r| r.rate).collect()
    }

    /// The period floor (minimum graph quantum) at `rate`, if supported.
    pub fn period_floor(&self, rate: u32) -> Option<u32> {
        self.rates.iter().find(|r| r.rate == rate).map(|r| r.period_floor)
    }
}

/// Query the envelope from the driver's hwdep node for `card`. `None` when the
/// node is absent or the driver predates the envelope ioctl. A read-only
/// query; the hwdep node refcounts opens, so it coexists with the service.
pub fn query_rate_envelope(card: i32) -> Option<RateEnvelope> {
    let hw = Hwdep::open_unchecked(card).ok()?;
    let env = hw.envelope().ok()?;
    let n = (env.count as usize).min(HWDEP_MAX_RATES);
    Some(RateEnvelope {
        urb_frames: env.urb_frames,
        nurbs: env.nurbs,
        iso: env.iso != 0,
        iso_packets: env.iso_packets,
        rates: env.rates[..n]
            .iter()
            .map(|r| RateEnv {
                rate: r.rate,
                period_floor: r.period_floor,
                buffer_min: r.buffer_min,
                capture_channels: r.capture_channels,
                playback_channels: r.playback_channels,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_maps_to_the_abi() {
        assert_eq!(Direction::Out as u8, 0);
        assert_eq!(Direction::In as u8, 1);
    }

    #[test]
    fn envelope_exposes_rates_and_per_rate_floor() {
        let env = RateEnvelope {
            urb_frames: 48,
            nurbs: 2,
            iso: true,
            iso_packets: 8,
            rates: vec![
                RateEnv { rate: 48_000, period_floor: 48, buffer_min: 336, capture_channels: 18, playback_channels: 18 },
                RateEnv { rate: 96_000, period_floor: 96, buffer_min: 576, capture_channels: 14, playback_channels: 14 },
            ],
        };
        assert_eq!(env.rate_list(), vec![48_000, 96_000]);
        assert_eq!(env.period_floor(96_000), Some(96));
        assert_eq!(env.period_floor(44_100), None);
    }
}
