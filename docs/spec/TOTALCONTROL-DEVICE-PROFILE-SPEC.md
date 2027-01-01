# Device profiles

This specification defines how TotalControl selects one declarative device
profile per `(model, transport)`, and what that profile owns relative to the
driver, the protocol specifications and host state.

The semantic profile data the mixer model consumes — field applicability,
ranges, defaults, write capability, reset-table reference, evidence and hazard
— is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md).

Visible behaviour is in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md). TCS-state, autosave and
TCS settings are in [`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md).
Wire formats, registers, field laws and transport sequences are in the device
protocol specifications.

## 1. Terms

| Term | Meaning |
|---|---|
| Model | The compatibility name of the unit (`uc`, `ucx`, `babyface_classic`, `babyface_pro`, `babyface_pro_fx`, `ufx`, `ufx_ii`, `ufx_iii`, `ufx_plus`, `fireface_802`, `ucx_ii`, `uc_ii`, `madiface_pro`, `madiface_usb`, `digiface_usb`, `digiface_aes`, `digiface_dante`, `digiface_ravenna`, `multiface_iii`, `multiface_dante`, `madiface_xt`, `digiface_avb`, `rme_usb_io`, `usb_madi`). A scene is compatible by model. |
| Transport | The USB transport the driver reports for the connection: interrupt or isochronous. |
| Host connection | The link between the unit and the computer: USB, PCIe or network. |
| Channel interconnect | The audio format a channel carries inside the unit: analogue, MADI, AES, SPDIF, ADAT or Dante/Ravenna network audio. A channel interconnect is per channel. It is not the host connection. |
| Profile | The complete declarative description of one `(model, transport)` connection. |
| Profile id | The stable identifier of a profile. |
| Profile table | The closed, compiled-in table of supported profiles. It has one entry per supported `(model, transport)` and is the only source of profile selection. |
| Reported fact | A connection value the driver reports in `HwdepInfo`. |
| Requirement | A minimum or exact value a profile needs from a reported fact. |
| Profile data | A value supplied by the profile. |
| Settings class | `SettingsClass` | The settings class of the profile. The classes are tabled below. |
| Serving connection class | `IoClass` | The serving connection class that claims the profile's product. The classes are tabled below. |
| Remote forwarding | `RemoteForwarding` | Which remote controls the unit itself forwards to the host in its word stream. The classes are tabled below. |
| Startup capture | `StartupCapture` | How the unit reports its stored state before the first device write. |
| Word-dump spec | `WordDumpSpec` | The named request, completion sentinel and minimum word count of one word-dump class. |
| Host operation | An action TotalControl performs through the control interface. |
| Front-panel access | The operations and readouts available on the unit's own controls. The protocol specification documents it. |

Settings classes:

| Settings class | Products | Models |
|---|---|---|
| `UcBf` | `0x03`, `0x05`, `0x1b`, `0x1d` | Fireface UC, Babyface-classic, Babyface Pro, MADIface Pro |
| `UcxUfx` | `0x04`, `0x06`, `0x0a` | Fireface UFX, Fireface UCX, Fireface 802 |
| `UfxP` | `0x1c`, `0x1f`, `0x28` | Fireface UFX+, Fireface UFX II, Fireface UFX III |
| `UsbH19` | `0x22`, `0x23`, `0x24`, `0x25`, `0x26`, `0x2b` | Multiface III, Multiface Dante, Fireface UC II, Fireface UCX II, Digiface AES, Babyface Pro FX |
| `Df` | `0x1e`, `0x21`, `0x27`, `0x29` | Digiface AVB, Digiface Dante, Digiface Ravenna, RME USB.IO |
| `Hm` | `0x08`, `0x09`, `0x20`, `0x2c` | MADIface XT, MADIface USB, Digiface USB, USB.MADI |

Serving connection classes:

| Serving connection class | Products | Models |
|---|---|---|
| `Uc` | `0x03` | Fireface UC |
| `Ux` | `0x04` | Fireface UFX |
| `Bf` | `0x05`, `0x1b` | Babyface-classic, Babyface Pro |
| `Ucx` | `0x06`, `0x24`, `0x25`, `0x2b` | Fireface UCX, Fireface UC II, Fireface UCX II, Babyface Pro FX |
| `Ff802` | `0x0a` | Fireface 802 |
| `MfxtUsb3` | `0x08`, `0x09`, `0x1c`, `0x1d`, `0x1e`, `0x1f`, `0x20`, `0x21`, `0x22`, `0x23`, `0x26`, `0x27`, `0x28`, `0x29`, `0x2c` | MADIface XT, MADIface USB, Fireface UFX+, MADIface Pro, Digiface AVB, Fireface UFX II, Digiface USB, Digiface Dante, Multiface III, Multiface Dante, Digiface AES, Digiface Ravenna, Fireface UFX III, RME USB.IO, USB.MADI |
| `UfxPtb` | — | Fireface UFX+ over Thunderbolt. No profile carries this class. |

Remote forwarding:

The original ARC (mini-DIN REMOTE jack) and an ARC USB in the unit's own
USB socket reach the host through the unit.
The firmware forwards their key and encoder words in the unit's word stream.
The host executes the stored assignments through the shared executor.
The mini-DIN keys run the device bank (Prog, A to F).
The ARC USB keys run the PC bank (keys 1 to 15, footswitch).
Both paths share one command vocabulary.
An ARC USB on a host USB port is a USB MIDI device of the host.
It never enters the unit's word stream.
Generation selects between the forwarding laws inside one class.
The device protocol specifications own the words and branches.

| Settings class | Mini-DIN ARC forwarded | ARC USB forwarded by the unit |
|---|---|---|
| `UcBf` | no | no |
| `UcxUfx` | yes | only the Fireface 802, at generation `0x14` or above |
| `UfxP` | no | yes |
| `UsbH19` | no | yes |
| `Df` | no | no |
| `Hm` | yes, below generation `0x35` | yes |

## 2. Profile table

The profile table is compiled into the application binary and versioned with
the code. It contains one entry per supported profile.

| Profile id | Model | Transport | Host connection | Unit | MIDI ports | Support |
|---|---|---|---|---|---|---|
| `uc_pc` | `uc` | interrupt | USB | Fireface UC, PC | 2 | production |
| `uc_ap` | `uc` | isochronous | USB | Fireface UC, AP | 2 | production |
| `ucx_if0` | `ucx` | isochronous | USB | Fireface UCX | 2 | production |
| `ucx_if5` | `ucx` | interrupt | USB | Fireface UCX, IF5 | 2 | production |
| `babyface_classic` | isochronous | USB | Babyface-classic | 1 | experimental |
| `babyface_pro` | isochronous | USB | Babyface Pro | 1 | experimental |
| `babyface_pro_fx` | isochronous | USB | Babyface Pro FX | 1 | experimental |
| `ufx` | isochronous | USB | Fireface UFX | 2 | experimental |
| `ufx_ii` | isochronous | USB | Fireface UFX II | 2 | experimental |
| `ufx_iii` | isochronous | USB | Fireface UFX III | 2 | experimental |
| `ucx_ii` | isochronous | USB | Fireface UCX II | 2 | experimental |
| `digiface_usb` | isochronous | USB | Digiface USB | 0 | experimental |
| `ufx_plus` | isochronous | USB | Fireface UFX+ | 1 | experimental |
| `fireface_802` | isochronous | USB | Fireface 802 | 1 | experimental |
| `uc_ii` | isochronous | USB | Fireface UC II | 1 | experimental |
| `madiface_pro` | isochronous | USB | MADIface Pro | 0 | experimental |
| `madiface_usb` | isochronous | USB | MADIface USB | 0 | experimental |
| `digiface_aes` | isochronous | USB | Digiface AES | 0 | experimental |
| `digiface_dante` | isochronous | USB | Digiface Dante | 0 | experimental |
| `digiface_ravenna` | isochronous | USB | Digiface Ravenna | 0 | experimental |
| `multiface_iii` | isochronous | USB | Multiface III | 0 | experimental |
| `multiface_dante` | isochronous | USB | Multiface Dante | 0 | experimental |
| `madiface_xt` | isochronous | USB | MADIface XT | 1 | experimental |
| `madiface_xt_usb2` | isochronous | USB | MADIface XT (USB2) | 1 | experimental |
| `ufx_iii_usb2` | isochronous | USB | Fireface UFX III (USB2) | 2 | experimental |
| `ufx_plus_usb2` | isochronous | USB | Fireface UFX+ (USB2) | 1 | experimental |
| `digiface_avb` | isochronous | USB | Digiface AVB | 0 | experimental |
| `rme_usb_io` | isochronous | USB | RME USB.IO | 0 | experimental |
| `usb_madi` | isochronous | USB | USB.MADI | 0 | experimental |

The MIDI ports column is the count of logical MIDI ports, one DIN in/out
pair each; the device protocol specifications own the wire detail.

Babyface-classic support is experimental. Its profile covers the implemented
control surface; the application labels the device as experimental.

The Babyface Pro, Babyface Pro FX, UFX, UFX II, UFX III, UFX+, Fireface 802,
UCX II, UC II, MADIface Pro, MADIface USB, Digiface USB, Digiface AES,
Digiface Dante, Digiface Ravenna, Multiface III, Multiface Dante,
MADIface XT, Digiface AVB, RME USB.IO and USB.MADI
profiles are experimental. The kernel driver and the packed backend serve
the Babyface Pro FX, UFX, UFX II, Fireface 802, UCX II, Digiface AES,
Multiface III, Multiface Dante, MADIface USB, Digiface USB, Digiface AVB,
Digiface Dante, Digiface Ravenna and RME USB.IO models on hardware.
The kernel driver binds the Babyface Pro (USB product `0x3fc0`, ISO
interface 0 and interrupt interface 5) and the MADIface Pro (USB product
`0x3fc3`, MADI pitch transport). The Babyface Pro is served by the shared
UcBf backend (experimental); the MADIface Pro is served by the packed
backend on the queued cell law (experimental, send-only).
The UC II identity is a non-existent model and must never be bound;
its profile serves the mock simulation only.
The kernel driver binds the USB.MADI (USB product `0x3f8f`, MADI pitch
transport, queued words); the packed backend selects it on the queued
cell law (experimental).

The USB 2.0 personalities of the MADIface XT, Fireface UFX III and Fireface
UFX+ carry separate profiles (`madiface_xt_usb2`, `ufx_iii_usb2`,
`ufx_plus_usb2`).
Selection is by USB product id (`0x3fcb`, `0x3f84`, `0x3fc2`).
The 1x counts are 68 inputs and 70 outputs for the MADIface XT personality
and 30 inputs and 30 outputs for the two Fireface personalities.
The kernel driver binds the three USB 2.0 personalities on the MADI pitch
transport; hardware stream-open confirmation is pending.
The kernel driver also binds the three USB 3.0 personalities
(`0x3fca`, `0x3f83`, `0x3fc1`) on the MADI pitch transport at
alternate 2 (196 inputs on the MADIface XT, 94 on the two Fireface
units, at the 1x rate); hardware stream-open confirmation is pending.

The new-model profiles carry 1x channel counts.
Their factory channel names are the name-table names.
Their preamp gain ranges on the profiled rows follow the gain-range law.
The UCX II clock-source list is the clock table for USB product `0x3f82`:
Internal, Word Clock, SPDIF In, AES In, Optical In.
The Babyface Pro FX USB product ID is `0x3f87`.
Its alternate description is Babyface Pro II.
The `uc_ii` identity has no retail unit.
USB product `0x3f81` must not be bound.
The `uc_ii` profile serves the mock simulation only.
Every profile carries the meter layout of its protocol specification (§9).
The experimental profiles carry the `Unified` layout or a sibling layout.
Their operation sets remain provisional where this section states a caveat.
Per-channel capability masks are in the device protocol specifications.
Runtime resolver type words decide operation presence
on resolver channels.
The cell probe passes fields from 3 upward unconditionally.
The resolver type words are persisted AuxDevice settings.
No device upload writes them.
Preamp presence on those channels remains provisional.

The profile table covers devices controlled through the hwdep vendor interface.
Profile selection requires the hwdep node.

Every profile in the table has host connection USB.
Channel interconnects (MADI, AES, SPDIF, ADAT, Dante and Ravenna audio)
are per-channel types in §6.
They do not change the host connection.

Every profile carries two class assignments: a settings class and a serving connection class.
The settings class is derived from the profile product id by the product-to-class table.
The serving connection class is derived from the product id by the per-class claim lists.
Both assignments are accessors on the profile.
Both assignments are derived from the profile id in one place.
A gate keyed on a settings class is stated once for the class.

One profile exists per `(model, transport)`. USB product IDs that report the
same model and transport select the same profile. Transport behaviour that
belongs to a USB product ID is owned by the driver.

### Derivation

The core profile table is the only declaration of hardware facts.
Every consumer derives its view from the one entry for the unit's profile id.
No second table restates profile facts.

The server semantic profile is derived from the core entry at startup.
The link `DeviceIdentity.profile_id` carries the profile label to clients
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §3).
A client derives topology, display order and device kind from that label.

| Derived value | Derivation law |
|---|---|
| Channel kind | The core channel type of the channel. |
| Output pair kind | The `kind` of the output pair in the profile entry. |
| Port and lane identity | Analogue and SPDIF channel pairs form one port of two lanes. An ADAT, MADI or network run forms one port with continuing lane numbers. |
| Playback port | The port of the same-named output pair. |
| Monitor paths | Main always. Main B exists exactly when the Speaker B global is in the profile operation set. The Phones path count is the profile `phones_paths` value. Every product carries four Phones slots. |
| Matrix counts | The input, playback and output counts of the derived profile. |
| Matrix fader column | Present exactly when the profile routing mode is cell routing. |

An output pair declares its kind in the profile entry.
The default kind is line.
A Phones pair declares the phones kind.
The phones path count is profile data.
Every entry declares four paths.
Phones slots 1 to 4 are block-3 properties `0x0013` to `0x0016` on every product.
A zero value keeps the legacy derivation from Phones-kind output pairs for profiles that state no measured count.

Host capability flags are derived in core from the one profile entry.
The derivation reads the input, playback and output operation sets, the globals set, the preamp rows and the routing mode.
A flag is true exactly when its deriving profile element is present.
The `an12` flag derives from the `an12_link` global.
No profile sets the `an12_link` global.
The AN1/2 storage fields stay in the profile for scene and settings compatibility.
The `input_link` flag is false on every profile.
The per-pair stereo link is the separate link operation.
The `word_clock_termination` flag derives from the software termination global
on the UC, UCX, UCX II, UC II, UFX II, UFX III and UFX+ profiles only.
The UCX II and UC II position is register `0x17` bit 0.
The UFX II, UFX III and UFX+ position is register `0x10` bit 9.
The UFX, Fireface 802 and Babyface Pro FX profiles carry that global without a
decoded termination position, so the flag is false there.
The UC backend clears that flag below firmware 138 and refuses the
write there; firmware 138 and later is the later UC board, which
carries the software termination bit.
The `optical_out` flag derives from the optical-format global except on the
UFX II, UFX III and UFX+ profiles, which carry that global without a decoded
optical-out write position, so the flag is false there.
The `optical_out_fs` flag is false in every profile derivation. The
packed backend sets it, with `word_clock_termination`, on a served
Fireface 802 unit whose hardware revision (register `0x1c` high
word) is at least 200: that unit is an FS unit, carrying the
dual-optical selectors and the register `0x17` bit 2 termination
position (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC sections 6 and 8).
The `spdif_professional` flag derives from the SPDIF format global.
The `word_clock_single_speed` flag derives from the word-clock global
except on the Babyface-classic, Babyface Pro and Babyface Pro FX
profiles, where it is false: register `0x10` bit 6 carries EQ for
Record inverted there instead. The `eq_for_record` flag is true on
those three profiles, on the UCX profiles (which write it through
the word-pair backend), and on the UFX, Fireface 802, UCX II and
UC II profiles, where register `0x10` bit 8 carries it inverted
beside the single-speed field. No other profile carries the flag.
The `input_source` flag is true on the UFX and Fireface 802 profiles
only; the selector stands at register `0x10` bit 9 there
([FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) sections 3 and 5).
The `word_clock_output` flag is true on the UCX II and UC II profiles
only; the switch stands at register `0x17` bit 1 there
([FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) sections 3 and 6).
The `pitch` flag derives from the pitch global, which the
Babyface-classic and Babyface Pro profiles carry.
The Babyface-classic and Babyface Pro profiles carry the
optical-format, SPDIF-format and word-clock globals.
The `global_line_refs` flag is true on the UC and Babyface Pro FX profiles and
on the UFX, Fireface 802, UCX II and UC II profiles.
It is false on every other profile.
The `clock_writable` flag is true on the UC, UCX and Babyface classic and Pro profiles.
It is true on the packed UFX, Fireface 802, UCX II, UC II and Babyface Pro FX
profiles: the packed backend sends register `0x10` with the clock field and mask
`0x000f` ([FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5, §8).
It is true on the packed MADIface XT, MADIface USB, MADIface Pro, Digiface USB,
Digiface AES, Multiface III, UFX II, UFX III, UFX+, USB.MADI and RME USB.IO
profiles: the packed backend sends register `0x10` with the clock field and mask
`0x0007` (the per-device clock sections of the owning protocol specifications).
It is true on the packed Digiface AVB profile: the packed backend sends register
`0x10` with the network-driver clock form and mask `0x00f8`
([DIGIFACE-AVB-PROTOCOL-SPEC.md](DIGIFACE-AVB-PROTOCOL-SPEC.md) §7).
It is false on every other packed profile.
Those units report their clock source without offering a change.
The `phones_paths` flag carries the profile Phones path count.
The Babyface-classic backend returns the profile derivation unchanged.
The mock backend returns the stored profile derivation.
Consumers read the flags.
Consumers state no device identity to obtain a flag.

The derived values for the production profiles (`uc_pc`, `uc_ap`, `ucx_if0`,
`ucx_if5`, `babyface_classic`) are test-locked against the previous server tables.
The derived values for every experimental profile are provisional.
Verification of those values waits on the device decode named in the open
items of the owning protocol specification.

## 3. Selection

The driver reports the model and transport. TotalControl selects the profile id
from those two values. This function is the only profile selection.

| Connection state | Condition | Behaviour |
|---|---|---|
| `Vendor` | A hwdep node exists and the model and transport select a profile | The profile is active; the mixer, meters and scene writes are available. |
| `ClassCompliant` | The device reports a known model and transport in class-compliant mode | The application names the device and directs the user to vendor mode. The mixer surface is available in vendor mode. |
| `Unsupported` | The model and transport are outside the profile table | The application reports an unsupported device and offers the simulation. |

Class-compliant mode is a connection state. A known device is named, and the
application directs the user to vendor mode before mixing.

> **Note:** the UCX and Babyface-classic expose their mixer in class-compliant
> mode over MIDI SysEx on the USB MIDI port. The UC operates in vendor mode
> only. Profile selection in this specification covers the hwdep path.

## 4. Ownership

A fact has exactly one owner. The driver owns reported connection facts; the
profile owns interpretation.

| Category | Owner | Runtime rule |
|---|---|---|
| Reported fact | driver | Read from `HwdepInfo`. |
| Requirement | profile | Checked once at connect against the reported fact. A failed requirement blocks the connection and is reported as a profile/connection mismatch. |
| Profile data | profile | The only source. Includes names, order, maps, scales, ranges, operations, template selection and defaults. |
| TCS setting | TCS settings | Overrides a profile default where the setting is defined. |

The reported value is authoritative at runtime. The protocol specification is
authoritative for the meaning of that value. A requirement gates the
connection; the reported value remains authoritative.

A profile states requirements for structure it interprets: the channel counts
it names, the meter packet length its layout decodes, and the matrix shape it
addresses.

The ALSA card id used to locate the audio card is a system fact. The
application reads it from the card associated with the hwdep node.

### 4.1 Model state tables

The profile's `state` rows are the per-field source for these groups. The
model's protocol specification owns the read path and the evidence.

Every settings class declares one startup capture.
The table below states the transfer per class.

| Settings class | Products | Startup capture | State read path |
|---|---|---|
| `UcBf` | `0x03`, `0x05`, `0x1b`, `0x1d` | Device settings on `0x03`. None on `0x05`, `0x1b`, `0x1d`. | The UC and Babyface protocol specifications. |
| `UcxUfx` | `0x04`, `0x06`, `0x0a` | Word dump. | [`FIREFFACE-UCX-PROTOCOL-SPEC.md`](FIREFFACE-UCX-PROTOCOL-SPEC.md) Appendix A. |
| `UfxP` | `0x1c`, `0x1f`, `0x28` | Word dump. | [`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §9. |
| `UsbH19` | `0x22`, `0x23`, `0x24`, `0x25`, `0x26`, `0x2b` | Word dump. | [`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §9. |
| `Df` | `0x1e`, `0x21`, `0x27`, `0x29` | None. | The owning protocol specification, §6. |
| `Hm` | `0x08`, `0x09`, `0x20`, `0x2c` | Word dump on `0x08`. None on `0x09`, `0x20`, `0x2c`. | [`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §9. |

The per-field table below states the verified groups for the two
hardware-backed classes.
The `UcxUfx` column is the UCX (product `0x06`).
The `UcBf` column is the UC (product `0x03`).

| Group | UcxUfx | UcBf |
|---|---|---|
| Input preamp | Requested dump; stored; record enable at `0xNN03` | `0x17` for 48 V, PAD, Inst and references (stored in the unit, retained across a power cycle); gain is live-only; record enable is host-side |
| Input channel DSP | Requested dump; stored | Not readable; the mixer is host-written |
| Output channel | Requested dump; stored; loopback hidden | Output fader is live-only; the other mixer fields are hidden; references are read with `0x17` |
| Playback | Hidden | Hidden; EQ, dynamics and FX are absent |
| Matrix cells | Hidden | Hidden |
| Reverb/Echo | Requested dump; stored | Absent |
| Dim, Speaker B | Requested dump; stored | Host-side |
| Mono | Live monitor word | Host-side |
| Clock, optical, S/PDIF, word clock | `0x10`, `0x3dxx` | `0x10` |
| Rate | `0x11`, `0x3d21` | `0x11` |
| Pitch | Write-only; not stored | Write-only; not stored |
| Record arm, play channel, DURec | Absent on the first-generation UCX | Absent |

Each profile carries a `record_arm` capability stating whether the unit
accepts Record writes on any family. Without the feature, Record writes
in both directions are refused. The UCX profile carries
`record_arm: true`; the UC and Babyface Classic profiles carry `false`.
The UFX, UFX II, UFX III, UFX+ and UCX II profiles carry `true`. The Babyface Pro,
Babyface Pro FX, Fireface 802, UC II, MADIface Pro, MADIface USB, Digiface USB,
Digiface AES, Multiface III, Multiface Dante, MADIface XT, Digiface AVB,
RME USB.IO and USB.MADI profiles carry `false`.
The Digiface Dante and Digiface Ravenna record-arm values are unknown and
carry `false`. The new-model
values match the three record-enable gates. The gates are
the cap-word test, the field-support bit, and the flush register.
Record arm is distinct from DURec storage, which the UC and
first-generation UCX both lack.

A startup mismatch candidate requires an on-request read path. A live-only
field is reconciled when its event arrives; it is not a startup difference.

Every profile declares exactly one startup capture. The declaration is
derived from the product id in one place, following the per-class
startup transfers, in the same pattern as the settings class and
the serving connection class. Call sites read the declared words from this
store; no call site carries the literals.

A profile whose startup capture is `None` seeds no field from a
dump.
Its scene is the profile-construction scene.
Live reads fill its fields as their owning specifications state.
A TCS-state restore fills its fields as
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md) states.

A word dump is decoded through one generalized decoder per class
before the data model is populated.
The decoded dump keeps the raw stream, every unpacked word, its
classified record, and the version byte.
Every word-dump class labels its classified records through the
same mechanism.
A channel, settings or output-DSP record carries its field
label and scaled value where a descriptor row selects the word.
The label and factor come from the class descriptor table that
the dump's product and version byte select.
The first field in ascending order whose register equals the
word register wins.
The scaled value is the signed word divided by that field's
factor.
Field 0 stores its signed word verbatim.
Output registers 0 and 1 with no matching field carry the
volume and balance properties.
Input-mix records carry no field label.
Matrix words carry typed matrix records instead.
A matrix record carries destination, source, half, signed
value and scaled value.
A packed stream replays its matrix words in stream order.
The last matrix word for one destination, source and half wins.
A first-matched input field with descriptor flag bit 0 set
(fields 4, 5, 6, 13, 14 and 20) carries no label at or above
its class element threshold.
The thresholds are element 8 on UsbH19, element 12 on UfxP,
element 0 on Hm product 7 and element 2 on Hm product 8, and
element 8 on UcxUfx product 6 with element 12 on products 4
and `0x0a`.
Product `0x07` is the HDSPe MADI FX.
It is a PCI Express device with no USB product ID.
No profile names it, because every profiled device attaches
over USB.
The decoder still labels its words under the Hm laws above.
A packed-class stream labels each address under the descriptor
set active at its last stream occurrence.
Words before the first version word label under the first
version byte in the stream.
A stream without a version word labels under version 0.
The UcxUfx capture arrives as an unordered word map and labels
every word under the dump's final version byte.
One known omission remains: on UcxUfx product `0x0a` at
version `0x1c` and above, an input word that matches no input
field can select an output-DSP field in the receiver's
fallthrough scan.
TotalControl does not label that fallthrough.
The UCX class seeds the scene from its decoded words through
its comparison path.
The UCX class has no dump word for width, crossfeed, output
delay, RoomEQ, recall level, Main Mono or the Main Out
assignment.
Width is host-computed into the send matrix.
Main Mono and the Main Out assignment are host-owned monitor
state.
Live capture seeds them.
Recall is an action on the Main fader values.
Crossfeed, output delay and RoomEQ do not exist on the UCX
class.
A packed-class dump seeds the scene from its labeled records.
Seeding writes no difference list.
Input fields `0x00`, `0x02`, `0x05`, `0x06`, `0x07`, `0x08`, `0x0b`,
`0x0e` and `0x0f` seed the input link, mute, preamp gain (rounded
to whole decibels), AutoSet, phase, M/S processing, FX send,
instrument and record slots.
Input field `0x04` seeds the reference-level code slot.
Codes 0, 1 and 2 also seed the input level slot.
Input field `0x0d` seeds the 48 V slot.
Input field `0x14` seeds the pad slot.
Output fields `0x00`, `0x02`, `0x03`, `0x07` and `0x0f` seed the
output link, mute, FX return, phase and M/S processing slots.
Output field `0x04` seeds the output reference-level code slot.
The output volume property seeds the output volume slot in
linear units.
The output balance property seeds the output balance slot,
clamped to -100..100.
Settings fields `0x01`, `0x1a` and `0x1b` seed the output-mute
enable, Dim active and Main Dim amount slots.
Settings field `0x22` seeds the Main Mono slot.
Settings field `0x1f` seeds the recall listening level slot
in dB.
Settings field `0x11` seeds the Main Out assignment slot.
Its scaled value is the zero-based output channel.
The seeded slot holds the pair index, the scaled value
divided by 2.
A negative scaled value seeds no assignment.
The host cell holds the output channel index.
The pair index is the cell with its low bit cleared.
The wire payload is the sent selector times 0.5, rounded
half away from zero.
The assignment selector offers the output pairs.
A bus list carries a None item where its list includes one.
Input field `0x09` seeds the stereo width slot, clamped to
-1..1.
Input and output field `0x10` seed the play-channel slot.
The play-channel slot holds the scaled value as an integer.
Code 0 is Off.
In the single-channel family code n selects channel n.
In the pair family code n selects the channel pair n/n+1.
The selector limit is 60 by default.
Device classes `0x1c` and `0x28` raise the limit to 80.
Output field `0x34` seeds the crossfeed slot.
The crossfeed slot holds the scaled value as an integer.
Crossfeed code 0 is Off.
Crossfeed codes 1..5 are the five strengths.
Output field `0x05` seeds the channel-gain slot.
On a RoomEQ output the same slot is the RoomEQ volume
calibration in dB.
The calibration range is -24 to +3 dB in 0.1 dB steps.
Settings fields `0x2c`..`0x40` seed the Reverb and Echo slots in
block-3 units.
The Hm input FX-send word is suppressed at seeding when the new
and current values are both above -0.05 or both at or below
-65.0.
Input and output loop fields `0x15`..`0x2f` seed the EQ and
dynamics slots where the strip carries them.
Frequencies are in Hz.
Gains and thresholds are in dB.
Q factors and ratios are unitless.
Attack and release are in milliseconds.
AutoLevel rise time is in seconds.
The low-cut slope code selects 6, 12, 18 or 24 dB/octave.
Band type field `0x22` code 1 selects Low Shelf.
Band type field `0x23` code 1 selects High Shelf.
Band type field `0x23` code 2 selects Low Pass.
Every other band type code selects Bell.
A Bell type at 0 dB gain does not replace an Off band.
Matrix records seed the volume and pan slot of each source
channel for each destination pair.
A source index below the input count names a hardware input.
A source index at or above the input count names a playback
channel.
The even destination of the pair supplies the per-pair slot.
A split output pair additionally seeds the source channel's
odd-destination slots from the odd destination's records.
A linked output pair leaves the odd slots following the
per-pair slots.
Normalization clears the odd slots of a linked output pair.
A linked input source pair supplies the even source's halves
to both members.
Playback sources are never pair-collapsed.
A level at or below -65 dB seeds a volume of 0.
Any other level seeds the linear volume of its decibel value.
A pan seeds the pan slot scaled onto -100..100.
A half with no record leaves its slot unchanged.
The startup mixer comparison is separate from this seeding.
It adopts the seeded sends under the direct-store law of
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §12.7:
at every source on UfxP, and at unlinked input sources and playback
sources on UsbH19 and Hm.
A linked UsbH19 or Hm input pair adopts by the pair solve of that
section, compared once at its even member.
A unit capture cross-check of the solve is open in that
specification's §14.1.
Output-DSP records seed the RoomEQ slot of their output.
Field `0x35` seeds the enable.
Fields `0x37`..`0x51` seed the nine bands' frequencies, Q
factors and gains.
Fields `0x52`, `0x53` and `0x54` seed the type codes of bands
1, 8 and 9.
Field `0x36` seeds the output delay slot.
The delay slot holds the scaled value in milliseconds.
The delay range is 0 to 42.5 ms in 0.01 ms steps.
An output with no output-DSP record keeps no RoomEQ slot.
A playback strip carries no channel word in the packed-class
receive stream.
Playback volumes and pans seed from matrix records only.
Byte-pair records keep their stored form with no scene slot.
Recording records keep their stored form with no scene slot.
The decoded dump stores every word in its word map verbatim in
its records, including global and `Other` words.
A global word carries no field label.
The UsbH19 global-word transformations in
`FIREFFACE-UCX-II-PROTOCOL-SPEC.md` §9 apply when a model slot
consumes the word.
An `Other` word carries no label and no scene slot.
The static completeness check on a decoded dump is the stated
minimum word count met and the completion sentinel present.
Capture completeness additionally requires the two stable
drained batches stated below.

| Capture | Products | Transfer |
|---|---|---|
| Device settings | `0x03` | No dump and no mixer readback. The device-settings group is read from its register words before any write. Verified on the UC. |
| Word dump | `0x06` | The unit emits its stored state as a requested word dump. Request `(0x3f99, 0x0812)`, completion sentinel `0x3d46`, minimum 1500 words. Verified on the UCX (see `FIREFFACE-UCX-PROTOCOL-SPEC.md` Appendix A). |
| Word dump | `0x04`, `0x0a` | The same UcxUfx request and sentinel as `0x06` are stated; no minimum word count is stated. Measured on the UCX only. |
| Word dump | `0x22`, `0x23`, `0x24`, `0x25`, `0x26`, `0x2b` | Request `(0x3e04, 0x67cd)`, completion sentinel `0x3080`, no minimum word count stated. No unit has measured the dump yet. |
| Word dump | `0x1c`, `0x1f`, `0x28` | Request `(0x3e04, 0x67cd)`, completion sentinel `0x3200`, no minimum word count stated. No unit has measured the dump yet. |
| Word dump | `0x08` | Request `(0x3e04, 0x67cd)`, completion sentinel `0x3cb6`, no minimum word count stated. No unit has measured the dump yet. |
| None | `0x05`, `0x09`, `0x1b`, `0x1d`, `0x1e`, `0x20`, `0x21`, `0x27`, `0x29`, `0x2c` | No startup transfer exists. `0x05` is verified dump-less. |

Completion evidence is TotalControl's. Elapsed time proves nothing.

A backend begins a word-dump capture only when the profile declares a
word dump and the transport reports the word capability. A capture is
complete when its words satisfy the class spec — the sentinel is present
and the word count reaches the stated minimum — and two consecutive
drained batches add no new distinct address. No elapsed-time deadline
decides completion. Elapsed time only bounds the wait: the class states
its receive window in ticks (69 on UcxUfx, 169 on UsbH19, 179 on
UfxP and on Hm product `0x08`, one tick about 15.625 ms), and at 150% of that window the capture
ends incomplete with no retry. A transport error also ends the capture. The
state heartbeat cadence (100 ms) is the unit's session pacing, not
synchronization.

### 4.2 Reverb generation

The reverb algorithm generation is selected by product id and
DSP-software version word.
The threshold table is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §5.6.

The profile owns the product id interpretation for its model.
The UCX profile maps to product 6.
The UC profile maps to product 3.
The Babyface-classic profile maps to product 5.
The Babyface Pro profile maps to product 0x1b.
The Babyface Pro FX profile maps to product 0x2b.
The UFX profile maps to product 0x04.
The UFX II profile maps to product 0x1f.
The UFX III profile maps to product 0x28.
The UCX II profile maps to product 0x25.
The Digiface USB profile maps to product 0x20.
The UFX+ profile maps to product 0x1c.
The Fireface 802 profile maps to product 0x0a.
The UC II profile maps to product 0x24.
The MADIface Pro profile maps to product 0x1d.
The MADIface USB profile maps to product 0x09.
The Digiface AES profile maps to product 0x26.
The Digiface Dante profile maps to product 0x21.
The Digiface Ravenna profile maps to product 0x27.
The Multiface III profile maps to product 0x22.
The Multiface Dante profile maps to product 0x23.
The MADIface XT profile maps to product 0x08.
The Digiface AVB profile maps to product 0x1e.
The RME USB.IO profile maps to product 0x29.
The USB.MADI profile maps to product 0x2c.
The new-model mappings carry no version-word source yet.
The default-current rule applies to them.
An unmapped model name maps to product 0.
Product 0 takes the current generation on every version word.

The version word is a reported fact, not profile data.
The driver and device own the value.
The protocol specification owns its source.
The UcxUfx source is the high byte of dump word `0x3f00`.
The UsbH19 source is bits 8..15 of dump word `0x3080`.
The UfxP source is bits 8..15 of dump word `0x3200`.

The generation is derived at runtime from product id and version word.
The generation is never a static profile constant.
A profile whose device has no reverb block declares the generation moot.
The UC has no effect block.
The Babyface-classic reverb returns are host-side.

A new device profile must state three things.
It states its product id.
It states its version-word source, or that none exists.
It states its threshold evidence, or that the default-current rule applies.

No other picker list is generation-selected.
Echo, EQ band types, low-cut slopes, reference levels and
cue targets use fixed tables on every profile.
Sample rates are a profile-owned list.
Digiface AVB offers exactly 44100, 48000, 88200, 96000, 176400 and
192000 Hz.
Every other profile offers the nine device rates
32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400 and 192000 Hz.
Preset slot counts are protocol constants.
Room EQ presence is a profile capability.
Room EQ band type codes are band-relative.
Band 1 codes are Bell, Shelf, High Pass and Low Pass.
Band 8 and band 9 codes are Bell, Shelf, Low Pass and High Pass.
Room EQ type codes run 0..3.

## 5. Schema

| Field | Contents |
|---|---|
| `id` | Profile id |
| `model` | Compatibility model |
| `display_name` | Name shown for the unit |
| `channels` | Inputs, outputs, playback pairs and output display order |
| `mixer` | Matrix shape, fader range, pan law and mute/phase semantics |
| `operations` | Host operations for the input, playback and output rows |
| `globals` | Host-operable device-wide controls |
| `clock_sources` | Clock sources offered by the clock-source control, in order |
| `preamps` | Per-input type, gain range and step, switches, references and read policy. The gain maximum is fixed or version-gated (§8) |
| `meters` | Meter layout id and whether hardware and playback meters exist |
| `connection` | Host connection (`USB`, `PCIe` or `network`) |
| `settings_class` | Settings class, derived from the product id |
| `io_class` | Serving connection class, derived from the product id |
| `remote_forwarding` | Remote forwarding, derived from the product id |
| `layout` | Template id and control flags |
| `requires` | Preconditions on reported facts |

The profile contains device data. Geometry belongs to the layout document;
user state belongs to TCS-state or GUI config.

## 6. Accessible channels

`channels` defines the rows the host can address.

| Field | Contents |
|---|---|
| `inputs` | One entry per input: display name and input type |
| `outputs` | One entry per hardware output pair in device block order: left and right display name |
| `playback` | One entry per software playback pair in device order |
| `output_order` | The display position of each output pair |

Channel ids are the device ids: input `i`, playback `2p`/`2p+1`, output pair
`p`. The profile fixes the mapping; the GUI and the scene use it unchanged.

A profile lists every row the host can address. The device protocol
specification documents the unit's front panel.

User channel labels are TCS-state; the profile supplies the factory names.

## 7. Host operations

`operations` lists the host operations for each channel class.

| Field | Contents |
|---|---|
| `inputs` | Operations on hardware input rows |
| `playback` | Operations on software playback rows |
| `outputs` | Operations on hardware output rows |

Each operation declares whether the host can set it and how the host reads it.

| Field | Contents |
|---|---|
| `set` | The host can write the value |
| `read` | `device`, `host` or `none` |

| Read policy | Meaning |
|---|---|
| `device` | The host reads the current value from the unit |
| `host` | The host scene is authoritative; the unit has no readback |
| `none` | The operation is not available |

| Operation | Rows | Meaning |
|---|---|---|
| `send` | input, playback | Level into an output pair |
| `routing` | input, playback | Pair routing or individual matrix cells |
| `pan` | input, playback | Pan into an output pair |
| `mute` | all | Channel mute |
| `solo` | all | Channel solo |
| `phase` | input, output | Phase invert |
| `trim` | input, playback | Stored level offset |
| `name` | all | Host channel name |
| `link` | input, playback, output | Pair link and split |
| `eq` | input, output | Three-band EQ |
| `low_cut` | input, output | Low cut |
| `dynamics` | input, output | Compressor, expander and Auto Level |
| `fx_send` | input, playback | FX send level |
| `fx_return` | output | FX return level |
| `loopback` | output | Loopback tap |
| `width` | input, playback | Stereo width |
| `ms` | input, playback | M/S processing |
| `no_trim` | output | No Trim flag |
| `talkback_receive` | output | Talkback injection |
| `volume` | output | Output volume |
| `balance` | output | Output balance |
| `gain` | input | Preamp gain |
| `phantom` | input | 48 V |
| `pad` | input | PAD |
| `instrument` | input | Instrument mode |
| `level` | input | Input reference level |
| `autoset` | input | AutoSet |

`routing` is `pair` when the profile addresses whole output pairs, and `cell`
when it addresses individual matrix cells.

`globals` lists the host-operable device-wide controls:

`clock_source`, `sample_rate`, `optical_format`, `spdif_professional`,
`word_clock`, `eq_for_record`, `talkback`, `dim`, `speaker_b`, `mono`, `pitch`,
`an12_link`.

Each global has the same `set` and `read` policy as a channel operation.

A profile exposes the global controls its `globals` set lists. Physical controls that
only the unit itself uses are part of the device, not of the profile.

Front-panel access is a per-operation property of the unit, and the protocol
specification documents both directions: which operations the front panel can
set, which values it reads, and the step of each value. The protocol
specification states the front panel for its model. On the UC and UCX the
front panel reads and sets input gain on inputs 1-4 and output volume on the
outputs, each with its own step size. The host interface additionally sets
sends, preamp switches and the remaining channel operations. `set` and `read`
in this specification describe the host interface and do not inherit a
front-panel step.

## 8. Preamps

`preamps` describes each input the unit exposes.

| Field | Contents |
|---|---|
| `type` | Mic, line, instrument, S/PDIF, ADAT or loopback |
| `gain` | Minimum, maximum and step |
| `switches` | Phantom, PAD, instrument, level and AutoSet, where the input has them |
| `references` | Reference levels the input supports |
| `read` | `device`, `host` or `none` for each switch |

A switch with read policy `host` is host-written from the scene, and the GUI
shows it as host-held.

The gain maximum of a row is fixed or version-gated.
A version-gated maximum carries a threshold version, a below value and an
at-or-above value.
The resolved maximum is the below value under the threshold.
The resolved maximum is the at-or-above value from the threshold.
Resolution uses the reported version word (`HwdepInfo.firmware`).
No reported version resolves to the at-or-above value.
Both branches share the row's step and switches.
Row presence does not depend on the version.
Only the maximum depends on the version.

Reference levels for line inputs, line outputs and phones are profile data.
The group setting is TCS-state. The profile supplies the group membership,
codes and labels; the protocol supplies the read and write path.

### Level Range lists

The Level Range is the per-channel reference-level selector (field 4).
The offered list is per product and per channel.
Codes are the raw field values.
The picker and the setter read the one list.
A code outside the offered list is refused.
The model adopts a value only on a confirmed send.

Input lists, in selector order:

| Product | Channels | Offered (name, code) |
|---|---|---|
| UC II (`0x24`), UCX II (`0x25`) | inputs 3-8 | `+13dBu` (0), `+19dBu` (1) |
| Multiface III (`0x22`), Multiface Dante (`0x23`), UFX III (`0x28`) | inputs 1-8 | `+13dBu` (0), `+19dBu` (1) |
| Babyface Pro FX (`0x2b`) | inputs 3-4 | `+4dBu` (0), `+13dBu` (1) |
| Fireface 802 (`0x0a`), UFX II (`0x1f`), UFX+ (`0x1c`) | inputs 1-8, by pair control | first control `+4dBu` (0), `LoGain` (1); second control `-10dBV` (0), `+4dBu` (1) |
| Every other packed product, where field 4 stands | — | `-10dBV` (0), `+4dBu` (1), `LoGain` (2) |

The UCX word pair carries the template list on inputs 3 and 4.
The UC carries no software reference level.
The template list on the UCX is measured.
The product-specific packed lists are verified and not yet measured on
a unit.
The TotalControl input picker stands where the backend offers a list.
The UCX 5-8 group register stands only where no per-input list stands.

Output lists use the same selector with the governing bit per channel.
Where several bits stand, the four-item bit wins over the two-item bit,
and the two-item bit wins over the three-item bit.
The four-item list is `+4dBu`, `+13dBu`, `+19dBu`, `+24dBu` (codes 0-3)
on products `0x08` and `0x28`, and `-10dBV`, `+4dBu`, `HiGain`, `+24dBu`
(codes 0-3) elsewhere.
The two-item list is `Low`, `High` (codes 0-1).
The three-item list is `+4dBu`, `+13dBu`, `+19dBu` (codes 0-2) on
products `0x22`-`0x26` and `0x28`, and `-10dBV`, `+4dBu`, `HiGain`
(codes 0-2) elsewhere.

| Product | Channels and governing list |
|---|---|
| `0x04` | channels 1-2 four-item template; channels 3-8 three-item template; channels 9-12 two-item |
| `0x0a` | channels 1-8 three-item template; channels 9 and 11 two-item |
| `0x22` | channels 1-8 three-item `+4/+13/+19`; channel 25 two-item |
| `0x23` | channels 1-40 three-item `+4/+13/+19`; channel 41 two-item |
| `0x24`, `0x25` | three-item `+4/+13/+19`; channel 7 two-item |
| `0x26` | channels 5-6 three-item `+4/+13/+19`; channel 7 two-item |
| `0x28` | channels 1-2 four-item `+4/+13/+19/+24`; channels 3-8 three-item `+4/+13/+19`; channels 9 and 11 two-item |
| `0x1c`, `0x1f` | channels 1-2 four-item template; channels 3-8 three-item template; channels 9 and 11 two-item |
| `0x2b` | every output two-item |
| `0x08` | channels 1-2 four-item `+4/+13/+19/+24` at firmware `0x35` and above; channel 5 two-item |
| `0x06` | channels 1-7 three-item template |

TotalControl serves no per-output Level Range surface yet.
The output reference dropdown in the GUI is the global line-out and
phones reference groups, a different control.
The output table above is the recorded law for a future surface.

## 9. Meters

`meters` selects a layout by id. A protocol layout variant is an alternative
encoding of the same meter data, such as two page formats of the UC meter
packet. The protocol specification is the single definition of the packet, the
record order, the scales, the page discriminator and the variant identification
for that id.

| Field | Contents |
|---|---|
| `layout` | Protocol meter layout id, or none |
| `hardware` | The unit publishes its own Peak/RMS meters |
| `playback` | The unit publishes software playback meters |

Release and peak hold are GUI behaviour; the device publishes raw Peak/RMS
values. When `layout` is none, the host audio tap supplies the levels.

The meter layout ids are `UcClass1`, `UcxIf1`, `BabyfaceClassic`,
`BabyfaceProExpanded`, `UfxVerbatim`, `UcxIiRing` and `Unified`, or none.
`Unified` is the unified meter reader format.
Each protocol specification that carries `Unified` defines its branch of that format.
Each protocol specification defines its layout id.

`requires.meter_len` is the expected meter URB packet size in bytes.
The kernel meter path requires an exact match.
A profile states the value only from a stated page geometry or a kernel table.
A Windows driver minimum-transfer check is not a packet size.
A profile with no stated geometry carries no value.

## 10. Layout

`layout` selects the channel template and the control flags a unit uses.

`device_layout` is the device-reported layout value when characterised.
The value comes from the connection-class status word.
The layout kind is `clamp(layout / 3, 0, 3)`.
Kind 0 is the 1x presence row.
Kind 1 is the 2x presence row.
Kind 2 is the 4x presence row.
Kind 3 is unreachable from the status mappings.

A rate band is single, double or quad.
Single is rates under 88200 Hz.
Double is 88200 Hz to under 176400 Hz.
Quad is 176400 Hz and above.
Present counts are stated per band.
Present output pairs follow the presence table.
Present inputs drop the ADAT pairs the band makes inactive under S/MUX.
The active ADAT-pair limit is two pairs at double rate and one pair at quad rate.
ADAT pairs are counted in input order over ADAT-typed inputs.
Present playback pairs equal the present output-pair count.
`main_display_pairs` carries the present output-pair count per band, indexed
single, double, quad.
A profile without a characterised value scans every output pair at every rate.
Presence is a per-product table.
The Digiface Dante and Digiface Ravenna profiles carry no characterised value.
Their presence is arithmetic, and the Ravenna form depends on device-reported flags.
The Ravenna flag origin is characterised in the Ravenna protocol specification.
The count table and the presence table diverge on the UfxP products at 2x and 4x.
The profile states the presence count.
Which pairs are present inside the count is property of the protocol specification.

The GUI layout document defines geometry, tokens and colours. The profile
selects which template and which controls are present. The profile's host operations
are authoritative: a layout override selects among the controls the profile
supports.

## 11. Scene and unit-state compatibility

The scene schema is single and model-independent. The profile supplies the
host operations that gate its field groups.

| Rule | Behaviour |
|---|---|
| Unit-state compatibility | Canonical model |
| Unit selection | Serial when available |
| State load | The canonical model must match; a different model refuses the load |
| Scene apply | Fields gated off by the active profile are skipped and counted |
| Reporting | The GUI reports the number of skipped settings |
| Transport switch | PC/AP or IF0/IF5 on the same unit reuses the same TCS-state |
| Profile selection | Uses the unit's existing TCS-state |

A profile switch preserves the saved state of the other transport mode.
Settings outside the active profile's host operations are skipped and reported;
the rest is applied.

## 12. Contract tests

The implementation is checked by hardware-free tests:

| Test | Assertion |
|---|---|
| Profile table completeness | Every reported `(model, transport)` selects one profile, and every profile id is unique |
| Requirement check | A synthetic `HwdepInfo` satisfies or fails a profile requirement as intended |
| Operation consistency | Every scene field group has a gate, and every gate names a host operation |
| Layout reference | Every meter layout and template id resolves |
| Transport equivalence | Profiles that share a model differ only in the fields the specification classifies as transport-specific |
| Capability snapshot | Production-profile capability rows (`uc_pc`, `uc_ap`, `ucx_if0`, `ucx_if5`, `babyface_classic`) equal the verified support-matrix values on every flag |
| Capability evidence | Experimental-profile flags equal the descriptor and mask evidence stated in the owning protocol specification |

The equivalence test covers `uc_pc` against `uc_ap`, and `ucx_if0` against
`ucx_if5`. A new field must be classified as transport-specific before it may
differ between the two.

## 13. Open items

| Item | Missing |
|---|---|
| Measured startup dumps for the UsbH19, UfxP and Hm (`0x08`) classes | A measured unit dump for each class when a backend exists. Until then only `0x06` carries a minimum word count. |
| Pair-side assignment of the asymmetric input Level Range lists on `0x0a`, `0x1c` and `0x1f` | A unit capture showing which pair control drives the even channel of inputs 1-8. |

