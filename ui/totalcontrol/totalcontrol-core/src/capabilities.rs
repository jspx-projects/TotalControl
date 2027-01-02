//! Capability flags shared by device backends and the GUI.
//!
//! These describe what the *connection* can actually drive, not what the
//! model's hardware could do.  A backend that has not implemented a feature
//! must report it as unavailable; this is the single place the UI should
//! consult instead of inferring behaviour from a model enum.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DeviceCapabilities {
    /// RME vendor-mode DSP features: EQ, dynamics, trim and the related
    /// settings surface.
    pub protocol_features: bool,
    pub eq: bool,
    /// The backend can toggle the low cut independently of the main EQ.
    pub low_cut: bool,
    pub loopback: bool,
    /// The backend stores the per-output No Trim flag.  Host-side: it
    /// excludes the destination from Trim Gain changes and writes no register.
    pub no_trim: bool,
    /// RecordEnable (record-arm) writes are accepted on every strip
    /// family.  False on units whose feature word lacks record arm.
    pub record_arm: bool,
    /// The backend can inject the Talkback source into receiving outputs.
    pub talkback: bool,
    /// The profile carries the per-output Talkback receive operation
    /// (host-owned talkback injection select).  Independent of the
    /// global `talkback` switch: a unit can offer receive without a
    /// talkback microphone source of its own.
    pub talkback_receive: bool,
    /// The backend can apply the Control Room Dim action.
    pub dim: bool,
    /// The backend can switch the Control Room Speaker B pair.
    pub speaker_b: bool,
    /// The backend can cue an output submix to the Cue/PFL target.
    pub cue: bool,
    /// The connection has a Control Room surface (Dim, Speaker B,
    /// Talkback, Mono, External Input or Cue/PFL target controls).
    pub control_room: bool,
    pub phase: bool,
    /// Input phase works without an EQ section (the UC stores it in the
    /// matrix sign; the UCX has a channel register).
    pub phase_without_eq: bool,
    /// The output pair has its own phase registers (`base + 0x07` /
    /// `base + 0x107`); false when only the input phase path is mapped.
    pub output_phase: bool,
    pub output_balance: bool,
    /// Output balance has no register on this backend: it is derived
    /// from the two channel volumes of the linked pair. True only
    /// meaningful with `output_balance`. Backends supply this from
    /// their profile; generic laws must not ask which model it is.
    pub output_balance_derived: bool,
    pub stereo_split: bool,
    /// Per-cell routing can be edited on the 36 x 18 matrix.
    pub matrix_cells: bool,
    pub class_compliant: bool,
    /// The backend can drive the 48 V switch.  A false value must hide the
    /// control even when the channel type is a microphone.
    pub input_phantom: bool,
    pub input_pad: bool,
    /// The backend can drive the three-value UCX input Level.
    pub input_level: bool,
    /// The backend can drive AutoSet (UCX inputs 1/2).
    pub input_autoset: bool,
    /// Inputs 5-8 share one grouped reference register (the UCX
    /// word pair's `0x0407`-`0x0707`) instead of per-input lists.
    /// Independent of `input_level`, which only says some preamp
    /// carries a level switch.
    pub line_in_ref_group58: bool,
    /// Logical USB-MIDI ports the interface carries (0 = none), from
    /// the backend's profile row in the profile spec table. Backends
    /// without a profile report 0.
    pub midi_ports: u8,
    /// The backend can drive per-channel dynamics / Auto Level.
    pub dynamics: bool,
    /// The backend can drive the global Reverb/Echo block and FX Return.
    pub fx: bool,
    /// Global DSP controls; false means the backend only stores the value
    /// and cannot make the device do anything with it.
    pub pitch: bool,
    pub width: bool,
    /// Per-channel stereo width (the pair's 2x2 send matrix).  The UCX
    /// backend implements it; the global `width` flag stays for the units
    /// that have one device-wide control.
    pub channel_width: bool,
    pub ms_proc: bool,
    pub an12: bool,
    pub input_link: bool,
    pub eq_for_record: bool,
    pub optical_out: bool,
    /// The served unit is a Fireface 802 FS: it carries the two
    /// optical-output selectors (Optical 1 binary, Optical 2
    /// three-way) and the word-clock termination stands on register
    /// `0x17` bit 2. Derived per unit, not per profile: the packed
    /// backend sets it when the unit's hardware revision (register
    /// `0x1c` high word) is at least 200.
    pub optical_out_fs: bool,
    /// The backend can write the S/PDIF Consumer/Professional format.
    pub spdif_professional: bool,
    /// The backend can write the single-speed word-clock (Div Wclk)
    /// option.
    pub word_clock_single_speed: bool,
    /// The backend can write the global line-in, line-out and phones
    /// reference levels (register `0x17` fields).
    pub global_line_refs: bool,
    /// The backend can write the clock source to the unit. False hides
    /// the editable picker: the packed backends accept the profile's
    /// clock names but their clock-write encoding is not decoded yet,
    /// so offering a choice would promise a write that never lands.
    pub clock_writable: bool,
    /// The profile's Phones path count. The Control Room assignment
    /// lists derive their Phones entries from this count.
    pub phones_paths: u8,
    /// The backend can switch the word-clock input termination in software.
    /// False hides the control: the earlier UC (Hw Rev 3) sets termination
    /// with a rear mechanical switch, and the unit has no software control.
    pub word_clock_termination: bool,
    /// The backend can write the standalone-MIDI gate word: the unit
    /// firmware then executes a Mackie surface on DIN itself. True
    /// only where the gate word is decoded (UCX and Fireface 802).
    pub standalone_midi: bool,
    /// The backend can write the digital input-source selector
    /// (register `0x10` bit 9 on the UFX and Fireface 802).
    pub input_source: bool,
    /// The backend can write the word-clock output switch (register
    /// `0x17` bit 1 on the UCX II and UC II).
    pub word_clock_output: bool,
}
