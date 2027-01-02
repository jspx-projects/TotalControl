# TotalControl Manual

TotalControl is the suite for RME Fireface interfaces on Linux. It replaces
the vendor's mix application on Linux: routing, gains, EQ, dynamics, FX and
snapshots, driven through the kernel driver.

The suite has two parts. **TCS** (TotalControl) owns the device, the
current mix, the saved state, the startup policy and the Remote listeners.
**TotalControl** is the native mixer GUI. TCS works with no GUI attached, and
TotalMix Remote can use the same state. The full ownership model is in
[`spec/TOTALCONTROL-STATE-SPEC.md`](spec/TOTALCONTROL-STATE-SPEC.md).

This manual is written for the end user. It describes installation, setup
and use. The developer specifications are in [`spec/`](spec/README.md); the
runtime architecture is in
[`TOTALCONTROL-ARCHITECTURE.md`](TOTALCONTROL-ARCHITECTURE.md).

Only the kernel driver plus hwdep path is supported for users. The legacy
ALSA backends, direct USB and capture/probe tools are development tools; see
[`DEVELOPMENT-TOOLS.md`](DEVELOPMENT-TOOLS.md).

Panels and controls appear only where the connected unit has them. Examples
in this manual assume a Fireface UCX, which has the full set: EQ, Dynamics,
FX and the Control Room. On a Fireface UC the same layout applies with the
reduced control set.

## Contents

- [Setup](#setup)
- [1. The mixer window](#1-the-mixer-window)
- [2. Views](#2-views)
- [3. Channel strips](#3-channel-strips)
- [4. How the mixer works: submixes](#4-how-the-mixer-works-submixes)
- [5. Working in stereo](#5-working-in-stereo)
- [6. The slideout panels](#6-the-slideout-panels)
- [7. Equalizer](#7-equalizer)
- [8. Dynamics](#8-dynamics)
- [9. FX: sends, reverb and echo](#9-fx-sends-reverb-and-echo)
- [10. Control Room](#10-control-room)
- [11. Gestures](#11-gestures)
- [12. Scene and Options menus](#12-scene-and-options-menus)
- [13. Scenes, snapshots, layouts, undo and redo](#13-scenes-snapshots-layouts-undo-and-redo)
- [14. Latency](#14-latency)
- [15. Where TCS and TotalControl keep their data](#15-where-tcs-and-totalcontrol-keep-their-data)
- [16. Running in the background](#16-running-in-the-background)
- [17. Device settings at startup](#17-device-settings-at-startup)
- [18. The UCX front knob](#18-the-ucx-front-knob)
- [Appendix A — Device modes](#appendix-a--device-modes)
- [Appendix B — PipeWire](#appendix-b--pipewire)
- [Appendix C — MIDI and OSC setup](#appendix-c--midi-and-osc-setup)
- [Appendix D — Command-line options](#appendix-d--command-line-options)

## Setup

### Requirements

- A Linux system with ALSA and PipeWire.
- A supported Fireface in normal vendor mode.
- A kernel with matching headers and DKMS for the driver.
- Rust and the build dependencies for the source or RPM build.

The supported devices are the Fireface UC and Fireface UCX. Babyface-classic
support is experimental: it uses the same kernel driver and covers the controls
described in its protocol specification. The kernel binds the Babyface-classic
on its interrupt interface by default; the `ucx_if5=0` module parameter binds
the isochronous interface instead. TCS serves the Babyface-classic as
well, loading its saved state at startup without a comparison (the unit has
no state readback); on a first run it writes the default state. The packed-class
profiles (Fireface UCX II, Fireface UC II, Babyface Pro FX, Multiface III,
Multiface Dante, Digiface AES, Fireface UFX II, Fireface UFX III, Fireface UFX+
and MADIface XT) are served by TCS through its packed backend when the kernel
driver binds the unit; the unit is selected by its USB product id.
The Babyface Pro is experimental: TCS serves it through the shared
UcBf backend, loading its saved state at startup without a comparison
(the unit has no state readback). The MADIface Pro is experimental:
TCS serves it through the packed backend on the queued cell law,
send-only. Its preamp gains send; its phantom, pad, instrument and
clock switches send.
The kernel driver binds the Fireface 802,
the Fireface UFX and the Fireface UCX II: all are served by TCS through its packed backend.
The kernel driver also binds the Multiface III, Multiface Dante, Digiface AES and Fireface UFX II for audio, meters and mixer words.
The MADIface XT, Fireface UFX III and Fireface UFX+ carry separate profiles for their USB 2.0 personalities (68 input channels on the MADIface XT, 30 on the two Fireface units, at the 1x rate).
The kernel driver binds those USB 2.0 personalities for audio, meters and mixer words.
The kernel driver also binds the USB 3.0 personalities of the three units for audio, meters and mixer words.
Output DSP (RoomEQ) on the Fireface 802 is not sent yet.
The Fireface UFX states the same packed send laws in userspace and is
discovered on real hardware through the kernel binding.
The MADIface USB, Digiface USB, USB.MADI, Digiface Dante, Digiface Ravenna,
Digiface AVB and RME USB.IO are served by the userspace packed backend
through the queued cell law: they report no stored state at connect, so
changes made after start send through the queue, and the Digiface Dante
and Digiface Ravenna also take one startup register write. The kernel
driver binds the USB 2.0 personalities of the MADIface USB, Digiface USB,
Digiface AVB, Digiface Dante, Digiface Ravenna and RME USB.IO for audio,
meters and mixer words. The kernel driver also binds the USB.MADI.

For a device whose audio already works in the standard kernel driver,
TCS uses that driver for the audio and adds a small second driver for the
control and meters. The two work together and appear as one device. The
Digiface USB will work this way (in development).

The source and RPM paths below are alternatives.  Use the source path to work
from a checkout; use the RPM path when you want packages that can be installed
and removed with `dnf`.

### Build and run from source

Install the build dependencies.  On Fedora:

```sh
sudo dnf install git cargo rust gcc gcc-c++ make pkgconf-pkg-config \
    alsa-lib-devel mesa-libGL-devel libX11-devel libxkbcommon-devel \
    wayland-devel systemd-devel fontconfig-devel freetype-devel \
    openssl-devel dkms kernel-devel
```

On another distribution, install the equivalent C/C++ toolchain, pkg-config,
Rust, ALSA, X11 and Wayland, fontconfig, FreeType, OpenSSL and udev
development packages, plus DKMS and the headers for the running kernel.

Clone the repository and build the GUI and TUI:

```sh
git clone https://github.com/jspx-projects/TotalControl.git
cd TotalControl
cargo build --release --locked \
    --manifest-path ui/totalcontrol/Cargo.toml \
    -p totalcontrol-gui -p totalcontrol-tui
```

Install the kernel driver from the same checkout:

```sh
./scripts/install-dkms.sh
```

The installer registers `snd-fireface-uc` with DKMS, builds it for the running
kernel and enables the load service. Keep the kernel headers installed so the
module is rebuilt after a kernel update. The installer also verifies that the
built and installed module report the same hwdep ABI as the checkout, so an
older module cannot be left in place by accident.

Check the installation:

```sh
dkms status
modinfo -k "$(uname -r)" snd-fireface-uc
modinfo -F hwdep_abi snd_fireface_uc
```

If the module is missing after a kernel update:

```sh
sudo dnf install kernel-devel-"$(uname -r)"
sudo dkms autoinstall -k "$(uname -r)"
sudo modprobe snd-fireface-uc
```

The GUI and TUI binaries are ready in `ui/totalcontrol/target/release/`; see
[Start TotalControl](#start-totalcontrol) below.

### Create RPM packages

Prebuilt Fedora packages are published on the repository's
[GitHub releases](https://github.com/jspx-projects/TotalControl/releases) page
when a release is available for your Fedora version.  Download and install the
two RPMs to try TotalControl without building them; use the instructions below
when no package exists for your Fedora release.

The repository contains two Fedora spec files and a build helper in
[`packaging/fedora/`](../packaging/fedora/README.md).  They produce the
`totalcontrol` application package and the separate `totalcontrol-kmod` DKMS
package.  The kernel module is separate because it has to be rebuilt for each
kernel.

Build the RPMs on the Fedora release where you will install them.  Install the
extra packaging tools:

```sh
sudo dnf install rpm-build desktop-file-utils
```

From the repository root:

```sh
./packaging/fedora/build-rpms.sh
```

The script uses the current commit as its source archive and writes the RPMs
to `packaging/fedora/out/`.  The main packages are the application RPM and
`totalcontrol-kmod`; the build also produces debuginfo and debugsource
sidecars.  The helper requires the build dependencies from the source section.

Install the kernel module first, then the application:

```sh
sudo dnf install ./packaging/fedora/out/totalcontrol-kmod-*.rpm
sudo dnf install ./packaging/fedora/out/totalcontrol-[0-9]*.rpm
```

The application package requires `snd-fireface-uc-abi >= 9`, which the
matching `totalcontrol-kmod` package provides. Installing the application
therefore selects a module package that speaks the same hwdep ABI; keep the
two packages from the same release.

The `totalcontrol-kmod` package builds the module for the running kernel
during installation.  If it cannot build, install the matching headers and
retry:

```sh
sudo dnf install kernel-devel-"$(uname -r)"
sudo dkms autoinstall -k "$(uname -r)"
```

The source installer and `totalcontrol-kmod` both register the same DKMS
module.  Use one of the two driver paths on a machine.  If the source
installer was used earlier, remove its DKMS entry before installing the RPM:

```sh
sudo dkms remove -m snd-fireface-uc -v 0.1 --all
sudo rm -f /etc/systemd/system/snd-fireface-uc-load.service
sudo systemctl daemon-reload
```

These are convenience packages, not an official Fedora repository: they are
not signed, are not updated by `dnf`, and should be rebuilt after a Fedora
release upgrade.  With UEFI Secure Boot enabled, sign the DKMS module and
enrol the signing key in MOK before the kernel will load it.

### Start TotalControl

From the source build:

```sh
./ui/totalcontrol/target/release/TotalControl-GUI
```

After installing the RPMs, start the application from the desktop menu or
from a terminal:

```sh
totalcontrol
```

The window opens on the Mixer view. Quick and Matrix are in the top bar.

TCS runs the device and the saved state. Start it from its tray entry, or let
the session autostart start it. The TotalControl window is a TC client: TCS
pushes the current mix to it when it connects, and the TC client never opens
the device itself. Its device picker lists the devices TCS reports as
present, plus a mock device. Selecting an entry asks TCS to serve that unit
instead. Every client reconnects on the new unit.

### Desktop menu entry

The `totalcontrol` RPM installs the desktop entry and icons into the system
paths.  If you are running a source build instead, install the entry for the
current user after building:

```sh
cd <checkout>
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol.desktop \
  ~/.local/share/applications/totalcontrol.desktop
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol.svg \
  ~/.local/share/icons/hicolor/scalable/apps/totalcontrol.svg
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol-256.png \
  ~/.local/share/icons/hicolor/256x256/apps/totalcontrol.png
```

The entry runs `totalcontrol` from `PATH`. If your binary is somewhere else,
edit the `Exec=` line to its full path, for example:

```sh
sed -i "s|^Exec=totalcontrol|Exec=$HOME/.local/bin/totalcontrol|" \
  ~/.local/share/applications/totalcontrol.desktop
```

Refresh the desktop caches:

```sh
update-desktop-database ~/.local/share/applications
kbuildsycoca6                 # KDE
gtk-update-icon-cache -f -t ~/.local/share/icons/hicolor   # GNOME/GTK
```

The menu entry appears in the KDE application launcher and the GNOME
Activities overview. The tray icon is separate from the menu entry: KDE
shows it through StatusNotifierItem, while GNOME needs a StatusNotifierItem
or AppIndicator extension.

### TCS tray and settings

TotalControl is one app with three parts working together. You only ever
see two of them: the tray icon in the panel, and the mixer window. The
third part is the engine (TCS) running in the background between them. It
owns the device, the current mix and the Remote listeners, and it has no
window of its own.

The tray is the app you start. At login it appears in the panel and starts the
engine behind it. From then on the engine stays in charge: it waits when no
unit is present, and as soon as a unit is served it starts the mixer as its own
child process and opens its window. The mixer process then runs for as long as
the engine runs on this computer: closing the mixer window hides it, and the
engine restarts it if it ends. Tick the mixer's checkbox in the tray popup to
show or hide the window. Remote, OSC and MIDI control keep working while the
mixer window is hidden.

Quitting the tray stops everything: the engine shuts down cleanly and the
mixer window closes with it. Killing the engine by hand also closes the
mixer, and the engine stays stopped until you select a unit in the tray or
restart it. The engine refuses to run without the tray at all, so what you
see in the panel is always the whole app: no tray, no engine, no mixer.

On a desktop without tray icons — for example GNOME without the AppIndicator
extension, or sway under Wayland — a small TotalControl window stays open in
place of the tray icon. It shows the same state, the same connected Remote
clients and the same mixer checkbox, and quitting from it stops everything
in the same way. On GNOME, installing the AppIndicator extension gives you
the tray icon instead.

Left click opens the TCS popup. The header's first line is **Connected**,
**Disconnected** or **Startup mismatch**. Under **Connected** the second line
names the served unit and its serial; under **Disconnected** it gives the
reason: starting, no device detected, a pending startup mismatch, or the
failure. A post-write difference still reported by TCS appears as a third
line. The device list holds every present supported unit. With none it says
**No device detected**. Each row names the unit and its serial, as
`Fireface UCX (serial)`. Up to three units are shown inline; four or more sit
in a bordered, scrollable list. A unit whose driver does not match the
installed build is listed with a warning and cannot be selected. The Remote
line shows the endpoint TotalMix Remote connects to and the addresses of the
connected clients, with a copy action. The mixer line is a **Show TotalControl
GUI** checkbox holding your saved choice (on by default): checking it saves the
choice and opens the mixer or shows its window; unchecking it saves the choice
and hides the window. The choice governs the window only. When a unit becomes
connected on this computer, the engine starts the mixer automatically — on every
new connection, like plugging the unit in raises TotalMix — shown or hidden
according to the choice. Closing the mixer window hides it; the mixer process
keeps running until the engine stops. Stopping the engine closes the
automatically started mixer with it. A GUI you open yourself while no server
runs stays open across a TotalControl restart and reconnects. If the mixer
process fails to start or ends unexpectedly, the tray popup reports it and the
engine restarts it.

The settings icon toggles the tabbed settings window: a first click opens it,
a second click closes it. The pin keeps the popup open, and the hamburger
holds **Autostart minimized**, **About** and **Quit**. **Autostart minimized**
starts the tray minimized at login. **About** shows **TotalControl**,
the distributed revision (for example `0.1`) and the repository link. An
unpinned popup closes when it loses focus or on Escape. A click outside an
open menu or the About dialog closes it. Escape closes the menu first, then
About, then the popup. Only one of the menu and About is open at a time. The
popup opens against the tray icon: on KDE Wayland it runs through XWayland so
the icon coordinates are honoured; a Wayland-only session places the window
itself.

The popup and the menu share one state. A unit that is plugged in or removed,
or a server that restarts, appears without a manual rescan. A second launch of
the tray brings the existing popup forward instead of starting a second tray
icon.

The menu lists every present Fireface under **Devices**, with the served unit
checked. The unit connected last is remembered and is connected automatically
when it is present. Selecting another unit switches the running server to it
without stopping the server. One unit is served at a time. TotalMix Remote
reloads the state and reconnects to the new unit.

When TCS starts on a unit it compares the unit's stored mix with its own
current mix. If they differ it shows the startup mismatch card before it
advertises the unit. The tray presents the card; TotalMix Remote is never
asked to display it. The same comparison runs when a unit is reconnected
after a USB removal. Control Room monitor state — the Main and Speaker B
assignments, Speaker B and Dim — is not a startup difference; it
comes from TCS-state. After the chosen state is written TCS checks the
unit again. If that check cannot verify the unit, the tray shows a
synchronization warning and TCS does not save the new state yet. A saved
cell level outside the fader range is clamped into range when the state
loads, so a damaged state file cannot leave a fader pinned at maximum.
On units whose startup dump carries the whole send matrix, the
comparison covers input and playback sends too.
Choosing the unit's values adopts the compared sends into the saved
state.
A linked stereo input pair's sends are solved from the unit's matrix
and adopted as one pair.

Several TotalMix Remote clients can connect at once. They share the current
mix: a change from one client reaches the others, while each client keeps its
own meter stream. If TCS stops or restarts, TotalMix Remote shows `(offline)`
briefly and reconnects by itself; it registers a new session when TCS answers.
A normal stop closes the Remote sessions before TCS exits. TCS holds a fixed
number of simultaneous state sessions; a client that asks for a new full state
while all sessions are busy waits for one to be released.

If the served unit is unplugged, TCS saves the current mix before it releases
the unit, keeps running and shows **Disconnected** with **No device detected**.
It stops serving the
old unit, closes the Remote sessions and waits for a supported unit. TotalMix
Remote shows `(offline)`. When a supported unit is connected, TCS serves it
and TotalMix Remote reconnects by itself.

TotalMix Remote shows its own connection state in the client title: the
sample rate while live, `(disconnected)` when the host reports no device, and
`(offline)` when no Remote data has arrived for about 1.5 seconds. The sample
rate in that title is the host device rate carried by a Remote state record;
changing the device rate in TCS's Audio Config updates the Remote title. The
`@2` suffix is the last octet of the host IPv4 address (host `127.0.0.2`);
host `192.168.56.101` shows `@101`. It is not a TCS or device value. The
`disconnected` in the TotalMix FX window title is the host audio device, not
the Remote link. The clock source is not part of the Remote state.

The Settings entry opens the tray's own settings window, separate from the
mixer GUI's settings window. It has five tabs: **Audio Config**,
**OSC**, **MIDI**, **TotalControl** and **Remote**. The selected tab shares the
page colour and joins the page below it; the other tabs are darker. Every
change is stored immediately and the Close action closes the window.

Every tab uses one label column and one control column. A value you can change
is shown in the bright text colour; a report is shown in the dim colour.

The tray menu's **All Settings** entry opens the tabbed window. The page
entries open one page in its own window, with the page name in the window title
and a Close action. The page body does not repeat the name.

- **Audio Config** has two columns. The left column holds **DEVICE SETTINGS**
  and the live **AUDIO ENGINE** group: clock source, sample rate, current rate,
  optical and S/PDIF format, word clock, pitch, and the engine in use with its
  graph rate, quantum, latency out and latency in, card stream, playing source
  and source rate. The UC and the UFX, Fireface 802, UCX II, UC II and
  Babyface Pro FX add the Line In,
  Line Out and Phones reference pickers. The UCX exposes those references on
  its channel panels instead: inputs 3/4 individually, inputs 5-8 as one
  shared group, outputs 1-6 as one shared group and Phones separately. The right column starts with **DEVICE INFO** (model,
  serial, firmware, hardware revision when the unit reports one, and
  digital-input lock) and continues with **DIAGNOSTICS**
  (card state, format, channels, delay and ring fill, plus the driver transport
  counters: underrun/overrun, max stall, USB, bad packets, feedback, recoveries,
  gaps, rate mismatch, pointer and dropped events). Reset restarts the counts
  from the current reading. The clock source is read-only while audio runs.
  The UC offers LTC (SMPTE linear timecode) as a clock source; the UCX offers
  Internal, S/PDIF, Optical and Word clock. The sample rate is an editable
  picker when no host stream sets it and a gray report otherwise. The pitch
  slider is white on the internal clock and a gray 0 % report under an external
  clock. Changes are written to the unit immediately.
- **OSC** configures the OSC surface: enable, protocol, ports and the remote
  controller address. The protocol chooses the banked OSC 1.96 address space
  or the Global OSC address space. If the receive port cannot be bound, TCS
  retries about every ten seconds; a dead OSC worker is restarted the same way.
- **MIDI** selects the controller port, its input and output, the protocol
  definition and the assignments.
- **TotalControl** holds startup sync and audio performance. Both are TCS settings
  and take effect at the next connect or engine start. The OVR full-scale
  sample count is also a TCS setting because every client must observe the same
  OVR rule. Virtual surround is part of the current mix and is edited in the
  mixer GUI. The VU release is a GUI preference and is not a TCS setting.
- **Remote** shows the endpoint TotalMix Remote connects to, the port and the
  number of connected clients. It is report-only. Edit the port and the users
  in the mixer GUI's settings window, on the **Remote** tab (**Options > Remote**). The next TCS
  start binds the chosen port.

The settings process is one instance. A second launch brings the requested
window forward instead of starting another process. Opening a settings window
never starts the mixer GUI. The MIDI and OSC changes are stored in TCS settings
and apply when the surface next starts. The Audio page writes the unit
immediately. The mixer GUI keeps its own GUI config and its own presentation
settings.

### TotalMix remote

TotalMix Remote is RME's separate mixer GUI. TCS is the host: it keeps the
current mix and owns the server options that a mixer GUI normally manages,
including the device, clock, Control Room, groups, snapshots, layouts and the
startup policy. TotalMix Remote is a GUI binding to that state. A change in
the Remote is applied by TCS to the device; the Remote does not keep a second
mixer.

The TM client runs in two places:

- **On this machine.** TotalMix Remote runs on the same Linux machine as TCS. It
  uses the loopback path and gives the vendor Remote UI on the desktop.
- **On another machine.** TotalMix Remote runs on another machine on the network. TCS
  serves the mixer over the network and the Remote shows it there.

Use TotalMix Remote 2.0 with TCS.

The Remote's Preferences page holds the client-side options: Follow Submix of
Host, channel-layout sync, MADI channel grouping and the local MIDI page. The
remote's own window and local preferences are its GUI config. Server options
stay with TCS. The Remote's Settings pages that are host-only are configured
through TCS settings.

#### Connect from another machine

1. Quit the tray if it is running. TCS reads the listen variables when the
   tray starts it.
2. Set `TOTALCONTROL_HOST_IP` to the address clients use and keep
   `TOTALCONTROL_PORT` at `7010`, then start the tray:

   ```sh
   TOTALCONTROL_HOST_IP=0.0.0.0 TOTALCONTROL_PORT=7010 TotalControl-tray
   ```

   For a source build the supplied script takes the same variables:

   ```sh
   TOTALCONTROL_HOST_IP=0.0.0.0 TOTALCONTROL_PORT=7010 \
     scripts/run-totalcontrol-daemon.sh
   ```

   `0.0.0.0` listens on every interface.  A specific address listens on that
   interface only.  Set the variables before the tray or the script starts.
3. Select the unit to serve from the tray menu.
4. Allow both TCP and UDP on the same port in the host firewall.  For
   firewalld:

   ```sh
   sudo firewall-cmd --permanent --add-port=7010/tcp
   sudo firewall-cmd --permanent --add-port=7010/udp
   sudo firewall-cmd --reload
   ```

5. In TotalMix Remote open **Host Connection Settings**.  Set **Host Name**
   to the TCS machine's address, set **Port** to `7010`, enable the
   host and connect.
6. The client title shows the served unit and its sample rate.

The Remote uses one port for both sockets: it sends to the host on that port
and binds the same port locally.  Use the same number for the server and the
client.

#### Connect on the same machine

Run the server on `127.0.0.2` and the client on `127.0.0.1`, with both on
port `7010`.  The client's Host Name is `127.0.0.2`.  The supplied
`scripts/tm-remote-client.sh` sets the client side up, including the local
bind and the host-name lookup.  Do not run the server on `0.0.0.0` and the
client on the same machine: both would try to bind the same port.

#### Run the Remote under Wine on this machine

TotalMix Remote is a Windows program. On Linux it runs under Wine.

1. Install Wine from your distribution.
2. Create a 64-bit Wine prefix:

   ```sh
   WINEARCH=win64 WINEPREFIX=$HOME/.wine wineboot
   ```

3. Install TotalMix Remote 2.0 on Windows and copy `TotalMixRemote.exe`
   into the prefix at `drive_c/Program Files/RME/TotalMixRemote/`.
   The client file comes from your own RME installation.  TotalControl
   does not redistribute it.
4. Use Wine's own DirectX 12 stack for this client.  Do not install DXVK
   or vkd3d-proton for it: with DXVK's `dxgi.dll` the client stops with
   the adapter-not-suitable DirectX 12 warning, and with the native
   vkd3d-proton `d3d12` it crashes as soon as the host answers.
5. On Fedora, Wine's builtin `dxgi.dll` resolves through
   `/etc/alternatives`, and the DXVK provider wins by default when the
   `wine-dxvk-dxgi` package is installed.  Select Wine's own provider:

   ```sh
   sudo alternatives --set 'wine-dxgi(x86-64)' /usr/lib64/wine-wow64/wine/x86_64-windows/wine-dxgi.dll
   readlink -f /usr/lib64/wine-wow64/wine/x86_64-windows/dxgi.dll
   ```

   The `readlink` output must end with `wine-dxgi.dll`.  Other
   distributions default to Wine's own dxgi and need no change.
6. Start the server on `127.0.0.2:7010` as described above.
7. Launch the client through the supplied script.  It sets the local
   bind, the host-name lookup and the builtin `d3d12` choice:

   ```sh
   TOTALMIX_WINEPREFIX=$HOME/.wine \
   TOTALMIX_APP="$HOME/.wine/drive_c/Program Files/RME/TotalMixRemote/TotalMixRemote.exe" \
   scripts/tm-remote-client.sh
   ```

   Set **Host Name** to `127.0.0.2` and **Port** to `7010` in the
   client's Host Connection Settings, enable the host and connect.
8. If the client still shows the adapter warning, check step 5 again.
   If it crashes when the host answers, a prefix native `d3d12` is in
   play: launch through the script, or remove the native `d3d12.dll`
   and `d3d12core.dll` files and their `DllOverrides` entries from the
   prefix.

#### Use the Remote

The Remote shows the same mixer, metering and Control Room state as the host
mixer.  Several Remote clients can connect at once.  They share the live
mixer state: a change from one client reaches the others, while each client
keeps its own meter stream.

The `groups` card on the Remote displays and uses the host groups, but it
does not add or remove members. Groups are stored on the host, in TotalMix FX
or the TotalControl groups card; the Remote colours the member faders from the
served state and gangs their fader moves. On a TotalMix FX host the
synchronisation stops at the card: enable flags and fader masks reach the
Remote, and fader moves arrive as ordinary level records. The Remote's
strip buttons show individual mute and solo only. Group membership does
not light them. A group-muted channel still looks unmuted on its Remote
strip. The circled group mark exists only in the host's own window.  **Follow Submix of Host** shows the
submix selected by the last output-fader click.  A click in a Remote selects
that client's own submix view and does not move the host or another client.

#### If the Remote does not connect

- The title `(offline)` means no Remote data has arrived for about 1.5
  seconds.  Check the address, the port and both TCP and UDP on the host
  firewall.
- The title `(disconnected)` reports the host's audio device, not the Remote
  link.
- A Remote that asks for a new full state while all state sessions are busy
  waits for one to be released.
- Selecting another unit in the TCS tray switches the served unit. The
  Remote reloads the state and reconnects.

#### Remote users

Open **Options > Remote** in the mixer GUI.  That page holds the server and
user-management switches, the port and the user list.  One configuration
serves TotalMix Remote and the TotalControl GUI link.

User management is on by default.  On a fresh installation no Remote can
connect until you add the first user.  Type a name and a password, then save.
Enter the same name and password in the Remote client.  Each Remote client
carries one user.  Rights are **All**, **View** or **Submix**.  A submix user
reaches one submix only.  Click a user in the table to load it into the edit
fields, password included.  Leave the password field empty on save to keep
the existing password.

Turn user management off to accept every Remote client with full rights.  Do
that only on a trusted local network.  Never expose the Remote port to the
internet.

### Check the device

1. Open the device card in the sidebar.
2. Confirm the model and sample rate.
3. Confirm that the input meters move when a source is connected.

From a terminal, `aplay -l` lists the card and
`ls -l /dev/snd/hwC*D*` lists the hwdep nodes. Each MIDI port appears as one
ALSA rawmidi device; `amidi -l` lists them. The Fireface UC and UCX expose
two MIDI ports.

If no device appears, check that the unit is in normal vendor mode, that the
kernel module is loaded, and that another application is not holding the
device.

The **Device** selector at the top lists every detected unit (by model and
serial); with several units connected, choose the one to control. Each unit
keeps its own TCS-state and GUI config. If the active unit is unplugged or
claimed by another system, TCS saves TCS-state and switches to the next
available unit, or to a simulation if none is usable; the unit returns
automatically when it reappears. The next connect compares TCS-state with the
unit and shows the startup mismatch dialogs if they differ. A unit whose driver is too old for
this TCS build is shown with a red "!" — hover for "incompatible
driver". TCS then falls back to the next unit or a simulation;
installing the module from the same checkout or release restores the unit.
`scripts/install-dkms.sh` and the matching `totalcontrol-kmod` package verify
the module ABI, so a stale driver is refused instead of being loaded. This is
why the mixer may occasionally show a simulation instead of your hardware.

### Low-latency host tuning

TCS can hold the latency constraint for you: enable `Keep the audio
CPUs awake while streaming` in the settings window's **Audio Config** tab under
**AUDIO ENGINE**, and choose the `Max
sleep time`: `0 µs` forbids every sleep state (the strongest protection, the
highest idle power), `10 µs` allows the shallowest sleep states (most of the
protection, less power). The setting is off by default, takes effect while the
card streams, and costs idle power only during a session. The installed package grants the logged-in user access to
`/dev/cpu_dma_latency` the same way it grants the sound devices; for sessions
without a seat (remote or headless) the `audio` group is the fallback. The
manual commands below do the same without the application.

At the smallest quanta the host's power management decides how quickly the
audio thread wakes. A CPU that enters a deep idle state pays the exit on every
wake. On our desk, limiting the idle states dropped the audio thread's
runnable-wait from about 43 to about 15 ms/s. Options, in order of effect:

- Limit the idle states of the audio CPUs, persistently:
  `sudo cpupower idle-set -D 1`, or add the kernel arguments
  `intel_idle.max_cstate=1 processor.max_cstate=1`.
- For a critical session, run the performance governor:
  `sudo cpupower frequency-set -g performance`.
- Without root (group `realtime`): hold a small latency constraint by writing
  the value in microseconds to `/dev/cpu_dma_latency` and keeping the file
  open, for example with a script that opens it, writes `50`, and stays
  running while you record. This forbids only the deepest states; it helps
  less than the first two options.

Keep virtual machines, heavy disk IO and file indexers away from the audio
CPU. The audio thread runs at real-time priority, so ordinary CPU load does
not displace it; interrupts, deep idle exits and memory-system pressure do.
These measures are tolerances, not guarantees: at 48 frames and 48 kHz the
buffer margin is only a few milliseconds. In our measurement, keeping the
audio CPUs out of deep idle turned a 48 frames/48 kHz session with
occasional dropouts into fifteen minutes with none. Pinning the audio thread
to one CPU on its own made no difference; the idle-state limit is the
effective measure.

## 1. The mixer window

The mixer shows three rows of channel strips:

1. **Hardware Inputs** — the physical inputs of your interface.
2. **Software Playback** — the channels your applications play into.
3. **Hardware Outputs** — the physical outputs.

Every row carries an uppercase header. A **Control Room** section closes the
Hardware Outputs row; it holds your monitoring destinations (see
[section 10](#10-control-room)).

The right sidebar holds the device card (rate), Undo/Redo, global
mute and solo, the Show FX button with the DSP load percentage beside it,
group and snapshot controls and
layout. Its face matches an unfocused output strip, and its M/S/F
masters are normal strip buttons. It
stays visible as the window narrows and can be collapsed. In Matrix view
it shows the device card, Undo/Redo, the global masters, Mono Mode,
snapshots and groups instead. Each of the four sidebar cards folds
and unfolds from its header, animated like the channel strips fold.

The **Options** card in the sidebar carries the view choices `rows` (`3`/`2`),
`names` (`user`/`orig.`), `routing` (`submix`/`free`) and the `meters`
row, and below them two
mode toggles: `excl. solo` and `live`. `live` switches on Live Mode, where PFL
replaces Solo on the input and playback strips; `excl. solo` switches on
Exclusive Solo/PFL, keeping one Solo or PFL active at a time. Both are the same
settings as the Control Room's Solo/PFL Mode section (see
[section 10](#10-control-room)) and are shared with every client: a press here
changes the mode for all connected GUIs and remotes, and a change made anywhere
else lights the toggle here. Each toggle lights its own cell in the shared
segment track while its mode is on, like the card's other option rows.
The `meters` row
carries two independent toggles. `rms` chooses what the numeric level
readout under each fader shows: off (the standard) the peak level, on the
RMS level as the meter bar draws it. The meter bars always follow RMS.
Where the unit carries separate meter taps, `post fx` switches every bar
and readout between the meters before the effects (the standard position)
and the meters after the effects. Playback meters are the same under
either position. The two toggles do not exclude each other, and both
choices are this GUI's own and do not change other clients.

When a row's channels do not all fit, that row scrolls sideways on its own;
each row carries its own scrollbar beneath it.

The device card in the sidebar reads `Internal, <sample rate>` and
opens the settings window on the **Audio Config** tab, which carries clock
source, sample rate, pitch, the digital input formats, the word clock options
and firmware and serial information. The device card's border and gear light
orange while the settings window shows that tab; a click then closes the
window. From any
other tab, a click brings the Audio Config page up, raises the window to
the front and leaves it open.

`Word clock in 75 Ohm termination` switches the internal 75 Ohm resistor that
terminates the word-clock input. The option appears only on devices that
support software termination. If it is not shown, your unit sets termination
with a switch on the back panel. The UC exists in two hardware revisions: the
earlier has a recessed mechanical switch (with a 75 Ω LED) and no software
control; the later revision supports the software setting. On the UCX,
termination is always software-controlled. On the UCX II, UC II, UFX II,
UFX III and UFX+ the termination row also appears. On the UFX, Fireface 802
and Babyface Pro FX it does not appear. TCS reads the setting from
the unit when it connects.

The panel separates what the device owns from what the host engine drives. In
the device group, `Clock source` picks one of the unit's own clock options
(Internal, SPDIF coax., Optical, Word clock). Change the clock source only
while audio is stopped; while a stream runs, the row is a read-only report of
the actual source. On units whose clock write is not decoded yet, the row
stays a read-only report at all times and says so. The UFX, Fireface 802,
UCX II, UC II and Babyface Pro FX clock rows are writable while audio is
stopped, as are the clock rows on the MADIface XT, MADIface USB, MADIface
Pro, Digiface USB, Digiface AES, Digiface AVB, Multiface III, UFX II,
UFX III, UFX+, USB.MADI and RME USB.IO. On the first five units the panel also carries the
`Optical` picker (ADAT or SPDIF), the `SPDIF` picker (Consumer or
Professional), the `Single speed word clock` checkbox, and the `Line In`,
`Line Out` and `Phones` reference pickers. The UFX, Fireface 802,
UCX II and UC II also carry the `EQ + D for record` checkbox beside
the single-speed checkbox; the Babyface Pro FX carries
the `EQ + D for record` checkbox instead of the single-speed checkbox.
On the UFX the panel also
carries an `Input source` picker (AES or ADAT2); on the Fireface 802
it carries the same picker (XLR or Optical 2). A Fireface 802 FS
unit instead carries an `Optical 1` picker (ADAT or SPDIF) and an
`Optical 2` picker (AES, ADAT or SPDIF) in place of the single
`Optical` picker, and a word-clock termination checkbox. On the UCX II and UC II
it carries a `Word clock output` checkbox. On the Babyface-classic and
Babyface Pro the panel carries the `Optical`, `SPDIF`,
`EQ + D for record` and `Pitch` rows; no single-speed checkbox,
reference pickers or termination row stand there. On the UFX II, UFX III and UFX+
the panel carries the `SPDIF` and `Single speed word clock` rows and the
termination row, and no `Optical` picker. `Sample rate` is the nominal-rate picker.
The list is the served unit's list: nine rates on most units, and on
Digiface AVB the six rates 44.1, 48, 88.2, 96, 176.4 and 192 kHz. While nothing is
playing you can set the rate, and the device keeps it. PipeWire holds the
device open on its own while idle; that alone does not gray the picker, so
you can still set the rate and the graph's default buffer with nothing playing.
When a client forces the rate — a PipeWire conductor, `jackd`, or a DAW opening the
device directly — the picker stays visible but grayed: it shows the rate the
device is actually running, you cannot change it there, and its tooltip names
the owner (`Controlled by <owner>`). On an external clock the rate is not yours
to set and the row keeps its place as a blank placeholder. The host stream is
the rate authority on every path, and the device keeps the last rate after the
stream stops; TCS does not restore an older value.
Directly below it,
`Current rate` is a read-only readout of the rate the device is actually
clocking, shown in hertz (for example `47,952 Hz`). When pitch is active it is
the nominal rate with your pitch applied; otherwise it is the rate the unit
reports. The picker always shows the nominal rate in use, and `Current rate`
always shows the truth, so a pitched clock is displayed correctly.

`Input status` lists the digital inputs that carry a signal, in the order of
your unit's own input rows. Each row shows `Lock` or `No lock` and the
detected rate. The rate is an em dash when the input is not locked. The section
is absent when no digital input carries a signal. A row appears when a source
becomes active, so the panel below it moves down; the row disappears when the
signal goes away.

TCS has one playback policy: interrupt scheduling with a period-aligned
safety cushion. There is no scheduling mode to choose. The quantum sets the
host cycle and the latency.

The host stream is the rate authority on every path: a PipeWire client, a JACK
client or a direct-ALSA DAW sets the rate, and the quantum where it supports it.
TCS follows it and names the source. When the stream stops, the device
keeps the last rate and quantum; the next start uses the last value. While
nothing is playing you can set the rate and quantum; those values are the
defaults a later non-conducting stream uses.

A client that sets its rate through the JACK API or PipeWire's node force/lock
properties is the conductor. A client that only follows the graph runs at the
graph's current rate; a second stream at another rate is resampled, because the
device has one clock.

**Following the source rate.** Some players request a rate for each track.
DeaDBeeF re-links its stream on a track change and requests the file rate.
PipeWire applies that request when the track's stream starts while the graph
is idle. While the graph is already playing, PipeWire keeps its rate and
resamples the new track; another playing stream is not the deciding factor.
Tick **Force graph to
source rate** under the **Source** row to follow the playing source. TCS reads
the active source's rate and writes it as the graph default. If the running
card stays at another rate for 300 ms and no client forces or locks the rate,
TCS applies a fallback force and confirms the card reached the rate. It releases
that force on the next track change, when the source stops, when you clear the
checkbox, or when a client forces the rate itself. A client that sets a force or
lock is the authority and the checkbox has no effect, even while it stays
checked. If several sources play at once, TCS follows the most recently started
one. The force is applied only when a track or stream starts, never in the
middle of a playing track: a force in the middle renegotiates the format
under the flowing stream. A player that changes rate mid-track without
restarting its stream stays resampled to the graph rate until the next
track. The checkbox is off by default. It is intended for a player that selects
the bitrate per track on an RME unit whose rate follows the host (auto bitrate
select). Leave it off when the source is a DAW: a DAW conducts its own
graph and must win.

The quantum is separate. The picker offers only values that work at the rate
and leave one graph cycle of slack for pitch; a rate change raises the stored
value to the new pitch-safe minimum. A player that sets its own quantum keeps
that value; TCS does not override it.

**Choosing the quantum.** A larger quantum raises the period, the period-aligned
cushion and the queued audio. It gives more margin against scheduling jitter and
host stalls at the cost of latency. For listening or video where uninterrupted
playback matters more than latency, choose a larger value — for example 256 or
512 at 48 kHz. For DAW monitoring the picker's lowest value is already the
pitch-safe minimum; below it, pitch would stutter. For the lowest latency use
JACK, which opens the device directly and does not use the PipeWire scheduling
or cushion (see [Latency](#14-latency)). A host stream that sets the quantum
wins; the `Buffer` picker then reports that value and stores your choice as the
pending default for the next graph.

The device has one clock, so the graph has one rate. While a stream is already
playing, a new stream at a different rate is resampled to the graph rate — two
applications cannot play at different native rates at the same time. A player
that recreates its stream on each track requests the new rate. PipeWire
applies that request when the new stream starts while the graph is idle.
While the graph keeps playing, the new track is resampled until the graph
stops or restarts. With the
source-rate lock on, TCS writes the track rate as the graph default and, if the
running card stays elsewhere for 300 ms after a track start, applies a
fallback force until the next track change. The interface publishes its supported rates to PipeWire, so
a DAW's device rate list shows the rates the interface runs.

The **host stream is the hub**. It sets the device rate, and the graph rate and
the available quantum both derive from it:

```text
source rate (lock on) or host stream -> device rate -> graph rate + quantum
```

The device clock and the stream run at the same nominal rate. While no stream
runs, the pickers set the graph defaults and the device keeps the last value
after a stream stops. The `Buffer` picker offers values from the 1 ms stability minimum upward:
48 frames at 48 kHz, 96 at 96 kHz and 192 at 192 kHz. With nothing stored
the default is 512 frames at every rate. Two milliseconds (96, 192 and 384
frames) is the pitch-safe value: it leaves one graph cycle of slack for the
pitch slider. On the UC PC and UCX IF5
interrupt transports the value must also be a whole multiple of the period
floor; the picker omits the values that are not. A rate change that TCS
follows automatically raises a stored value below the new pitch-safe minimum
to that minimum, so following a source never leaves playback on a 1 ms
buffer. With **Force graph to source rate** on, the picker likewise starts
at the pitch-safe value; with it off, your own choice may go down to the
1 ms minimum. While a stream runs the picker is a report of the running
buffer; changes apply at the next stream start, where the graph re-prepares
with the new period and the driver prefill gate covers the transient. A
DAW or client that sets its own quantum (a PipeWire node force or lock, or
its own stream quantum) overrules this setting while it runs. Under a JACK
or direct-ALSA owner the picker is a grayed report of the owner's period. The panel shows
"Pitch needs N+ samples at this rate; raise the buffer." only when a value
stored before the rule is still below the minimum while pitch is active.

The `Rate` row is the desired/default rate. It is editable while no client
forces the rate, including while PipeWire's own driver stream holds the
device open with nothing playing; it is a grayed report while a forcing
conductor or an external owner sets the rate. `Actual rate` is the rate the unit
is actually clocking: the open PCM rate while a stream runs, else the device
readback. `Graph rate` is the graph rate; while a stream plays it is the same
as the running PCM rate. The `Period` and `Ring buffer` rows show the ALSA
geometry PipeWire opened the card with. The unit's converters follow that
rate.

The AUDIO ENGINE group also shows `Latency out` and `Latency in`, sized by
the **Dialog text size** like the neighbouring rows. `Latency out`
is the queued playback audio plus the device output path; while idle the graph
quantum is the host term. `Latency in` is the capture queue plus the device
input path; it shows `—` when nothing captures. Section [Latency](#14-latency)
has the full model and the per-rate tables.

While a stream plays, TCS does not interrupt playback for a rate or quantum
change. A rate change adopts the running rate as the default for the next
start; with the source-rate lock on, the fallback force applies as described
above. A quantum change is stored only; the picker keeps reporting the
running buffer and the stored value applies at the next stream start.
When nothing is
playing, TCS writes the graph defaults; the suspended device keeps its last rate
until the next stream opens, and that stream uses the default or its own
request. On the internal clock with no sound server, the rate change is written
to the device directly. Until a change takes effect, the affected value is
orange, and a toast at the bottom of the window announces the change when it is
requested. The `Rate` row confirms the desired/default value; `Actual
rate` confirms the unit's readback; the `Graph rate` row confirms against the
running stream; the buffer listbox's selected value is orange until the graph
runs at the requested buffer and then returns to its normal colour. There is
no separate "applying" message to wait on. A request of 128 is confirmed when
the card runs 128-frame periods (one period per graph cycle) or 64-frame
periods (two periods per graph cycle).

When the device is slaved to an external clock, the rate is determined by the
device and the rate picker is a grayed report. TCS writes the rate the
unit reports at the selected clock input as the preferred graph default, never
as a force, so a DAW and every application start at the external rate. If a host
runs another rate, a persistent warning names both rates; set the host's rate to
the external rate in that host.

When another process owns the device — `jackd` (JACK) or a DAW opening the card
directly (ALSA) — TCS detects the owner from the kernel and steps
aside: the engine heading names the owner (`JACK` or `ALSA`), and the rate and
buffer belong to the owner. The `Rate` and `Buffer` pickers stay visible but
grayed, showing the rate and period the owner is actually running; their
tooltips name the owner. TCS writes nothing to the clock while
the owner runs. The mixer and meters keep working, and the mixer scene is
reapplied when the owner's stream starts or changes rate.

The owner's rate is honored: when a DAW opens the card at its project rate, the
device moves to that rate and TCS reports it (the device follows the
DAW, so nothing is resampled). This is why you set the rate in your DAW for
direct-ALSA work, and in `jackd` for JACK work.

**Setting the rate while idle.** With no playback stream and no client
conducting the rate, the `Rate` picker is active. With PipeWire running
it writes the graph default; with no sound server it writes the device clock
directly. Use it to preset the rate before you start `jackd` or the DAW. The
device confirms the rate from its own clock readback.

**The JACK / direct-ALSA workflow.**

1. Free the device from PipeWire: set the card's profile to Off, or stop
   PipeWire. A DAW that opens the card directly does not reserve it, so PipeWire
   must release it first. Only one process can hold the device at a time; a
   second opener is refused by the kernel.
2. (Optional) Set the rate in TCS while the device is idle.
3. Start `jackd` with a rate and period that match your session, then start the
   DAW (which follows `jackd`):

   ```text
   jackd -d alsa -d hw:<card> -r <rate> -p <quantum> -n 3
   ```

   For example `jackd -d alsa -d hw:UCX -r 48000 -p 128 -n 3`. A small `-n`
   (number of periods) keeps latency low; the default couples the buffer fill to
   the capacity and adds latency.
4. For direct ALSA, open the card as `hw:` in the DAW (not `plughw:`, which can
   resample above the driver) and set the project rate, period size and period
   count there.

**Period and buffer limits.** The driver accepts a period at or
above the rate's period floor — one USB transfer. On the UC PC and UCX IF5
interrupt transports the transfer is 16/32/64 frames at 32–48/64–96/128–192
kHz, and the period must be a whole multiple of it. On ISO the transfer is
24/48/96 frames at the same bands by default, and any period at or above it is
accepted. The ISO URB is the driver parameter `iso_packets` (1..8, default 4 =
0.5 ms); a lower value lowers the period floor and the buffer minimum, and the
picker reports the result. A buffer (period × period count) must cover the
transfers in flight plus margin. A
period below the floor, a non-multiple on the interrupt transport, or a buffer
below the minimum is refused when the DAW opens the device. REAPER's defaults
(512-frame period, 3 periods, 32-bit) are valid at every device rate. Use 32-bit
output: the driver accepts 32-bit float and 32-bit integer; a 16/24-bit request
fails to open.

JACK uses the same limits for `-p` (period) and `-n` (periods): on the
interrupt transport `-p` must be a whole multiple of the 16/32/64-frame URB,
and `-p × -n` must be at least the buffer minimum (64/128/256 frames). On ISO
`-p` may be any value at or above the floor.

| Rate | Valid `-p` | `-p × -n` at least |
|---|---|---|
| 32–48 kHz | 16, 32, 48, 64, … | 64 |
| 64–96 kHz | 32, 64, 96, 128, … | 128 |
| 128–192 kHz | 64, 128, 192, … | 256 |

Thus `-p 128 -n 3` is valid at every rate. The low-latency choices are
`-p 32 -n 3` at 48 kHz, `-p 32 -n 4` at 96 kHz and `-p 64 -n 4` at 192 kHz.
A non-multiple `-p`, or a buffer below the minimum, is refused when `jackd`
opens the device. The JACK server owns the period; TCS reports the running
value and does not change it.

To change the rate or quantum of a running `jackd`, restart it — the JACK API
fixes both at server start. TCS reports the owner's values while it
runs and guides the matching command here; it does not restart the server for
you.

**External clock (SPDIF / ADAT / Word clock).** When the device clock source is
set to an external input, the device is slaved to that source and its actual
rate is the source's rate; TCS reports it and the rate is read-only.
`jackd` fixes its rate at startup and the JACK API cannot change it, so start
jackd with `-r` equal to the external source's rate:

```text
jackd -d alsa -d hw:<card> -r <external rate> -p 128 -n 3
```

REAPER, as a JACK client, follows `jackd`, not the device directly — the session
is rate-matched only when jackd's `-r` matches the external rate. If they
differ, the device runs at the external rate while jackd streams at its own
rate; the driver counts a sustained `rate mismatch` (Diagnostics → Session) and
the audio is not clean. If the external source changes rate mid-session, restart
jackd at the new rate. Pitch is held at 0 % under an external clock.

The `Graph` line always shows the rate the card is running at, in every state.
A rate change while no stream runs is a runtime change, so it does not add an
undo step or mark TCS-state dirty. The quantum is a TCS setting and is
restored when no stream or conducting node owns the graph.

The `Pitch` slider changes the speed and pitch of the whole interface from
-5.0 % to +5.0 %. Drag or scroll in 0.1 % steps. Double-click the slider to
return to 0.0 %. Pitch is written to the device
as soon as it changes. Right after a rate or quantum change, the clock write
waits until the IRQ policy has applied. The positive end depends on the
sample rate: the interface's USB transport carries the pitched clock only up
to a per-rate ceiling, and at 192 kHz the slider ends at +4.1 % (the ceiling
is +4.17 %). Every other rate offers the full +5.0 %. A pitch saved at a lower
rate clamps to the ceiling when you switch to 192 kHz.

Pitch is a device-clock control on the internal clock, so it behaves the same
on every audio path. The slider is shown when `Clock source` is Internal. Under
an external clock source (SPDIF, Optical/ADAT, Word Clock) the interface is
slaved to that clock: the slider is shown disabled at 0 % with a tooltip, pitch
is held at 0 %, and the externally applied rate is respected. A conducting
PipeWire client sets the nominal rate; the device clock carries the pitch, and
TCS re-applies it after a client rate change, clamped to the new
rate's ceiling. TCS re-applies the current pitch after a stream
restart.

Pitch is restored from TCS-state or the startup scene when the clock and
scheduling preconditions allow it. Changing the clock source or the
rate-follow mode resets it to 0 %. Set it again from the slider after such a
change. The device loses the DDS word at power-off, so TCS keeps the value in
TCS-state rather than reading it back.

### About dialog

Click the TotalControl mark and wordmark in the top bar to open About. It
names the version and the build identifier, the device TotalControl is
driving and that device's state, links to the repository and lists the
gestures and keys the window answers to.

The build identifier looks like `921a5ec-20261112T150445Z`: the git commit the
build came from, an optional `dirty` marker for a build with uncommitted
changes, and the UTC time of the build. Quote it when you report a problem,
and run `TotalControl-GUI --build-id` to print the identifier of the installed
binary without opening the window.

### Graphics and window size

TotalControl draws the mixer window on the GPU. A redraw updates the whole
window, so the window's size sets the cost of a frame rather than the part
that changed.

The VU meters animate at 15 frames per second while a level moves; the
window redraws at twice that rate while you drag a control or a panel is
animating, so interaction stays smooth.  A held peak still appears. Channel strips,
faders, knobs and meters are drawn with crisp edges rather than multisampling,
which keeps the window's share of the GPU small enough for the desktop
compositor to keep its frame rate on a shared or integrated GPU. Text is
unaffected.

On a small integrated GPU driving a 4K display, a window that covers most of
the screen leaves the least headroom. If the desktop stutters while
TotalControl is open, make the window smaller first; closing it to the tray
stops the drawing entirely (see
[16. Running in the background](#16-running-in-the-background)).

When unzoomed, the mixer fills the window height.
Dragging a window edge rescales the strips live, up and down, in both
the two-row and three-row layouts.
Ctrl+wheel over the mixer zooms the content in steps.
Ctrl+wheel over the settings window changes that window's text size.
Ctrl+wheel over a debug log window changes that log's text size.
Ctrl+wheel over the top bar changes the top bar's and the menus' text size.
No other window's text changes, and the mixer size stays unchanged.
Zoomed content keeps its size when the window is resized smaller; the
page scrolls instead.
Growing the window until it fits the zoomed content absorbs the zoom:
from then on the content follows the window size again.
Zooming out stops at the fit size of the current window.
There is no separate zoom control.
Ctrl+wheel over the right sidebar zooms the sidebar alone, in finer
steps.
The sidebar width is fixed and cannot be dragged wider or narrower.
Hiding and showing the sidebar slides it.
At very small window heights the lowest rows scroll instead of
shrinking further. A vertical channel stands at the right edge of the left
window, and each mixer row has its own horizontal scrollbar beneath it. A
channel is always visible as a dark strip; a lighter thumb appears only while
that direction overflows, and brightens while you hover or drag it. Content
that fits to within a pixel of layout rounding counts as fitting, so the
thumb stays hidden. The wheel
scrolls the page vertically; Shift+wheel scrolls the row under the pointer
sideways.

## 2. Views

TotalControl offers three views:

- **Quick**: one source into one destination — the fastest way to build a
  basic mix. A linked input pair appears once with its pair name; a split
  pair appears as its two mono channels. The destination list follows the
  output link state the same way, and a split output selects the chosen
  side. The two strips render and behave like their Mixer counterparts.
- **Mixer**: all strips on three rows, like the host application.
- **Matrix**: the complete routing grid; drag or scroll a cell to change its
  value, and double-click it to toggle between off and unity. The `Outputs`
  row edits each hardware output channel's own master volume. Mono Mode in
  the sidebar makes each action apply to its one channel; without it,
  actions apply to the stereo pair. The Matrix view shows no FX column and
  no Control Room.

These are also the tabs in the top bar, next to the `OPTIONS` menu.

## 3. Channel strips

A channel strip shows, left to right:

- the **channel name** (click to select the channel, double-click to rename);
- a **submix label box** on inputs and playback channels; it selects the bus
  being written (see [section 4](#4-how-the-mixer-works-submixes));
- **mute** and **solo** (outputs use mute and **cue**);
- two **strength readouts** showing the current left and right channel level;
- a **level fader** with a meter beside it;
- a column of small buttons: `T` (trim), the settings gear, `EQ` and `D`
  (dynamics), when the unit provides them;
- a **thin FX fader** at the top of that column, when the unit has an FX bus.

![Channel strip widths](channel-strip-widths.svg)

The strip is 90 units wide at zoom 1. The content box inside it is 78 wide.
The two buttons and their gap fill the content box exactly: 38 + 2 + 38.
Neighbouring strips stand 5 units apart (`strip_gap`).

The pan knob, the dB readout and the fader track are centred on the
content box. The right-hand column is different. The `T`, gear, `EQ` and
`D` buttons use faces that reach the right edge of the strip, and each
glyph is centred in its face. The thin FX fader above them is centred on
the same face axis. The collapse button works the same way, centred in
its own face at the right edge of the dB readout row.

The `T`, gear, `EQ` and `D` tabs show only their glyphs at rest. Hovering
gives them a slightly darker face; an open slideout keeps a dark face behind
its tab.

The strength readouts refresh four times a second; the meter bars keep moving
smoothly. A readout shows one decimal place, except for levels of magnitude
100 dB or more, which are printed without a fraction (`100`, `120`, `-150`).
Silence — and anything below the unit's -150.5 dBFS floor — reads `-∞`.

Mute silences a channel without moving its fader; unmuting restores
the same level. Solo silences the other inputs and software playbacks while
the soloed channel keeps its fader; releasing the last solo restores the
others. The Cue button on a hardware output copies that output's submix into
the selected `Cue/PFL to` target, so you can listen to any hardware output
through the monitor output. Cue is exclusive; releasing it restores the target
mix. An engaged Mute button is outlined blue, Solo yellow and Cue green; the
button face stays dark.

### The masters

The sidebar's `M`, `S`/`F` and `F` buttons are the three masters, each drawn
in the colour of the channel control it stands for: mute blue, solo yellow and
the fader group's own colour. They are the same size as the sidebar's other
buttons. A master that is switched off takes a muted version of its colour.

The mute and solo groups build themselves. You do not have to set anything
up. Every muted channel is in the `M` master's set, and every soloed channel
is in the `S` master's set. This holds whichever client or control muted or
soloed the channel: a mute made on the device itself joins the set when
TotalControl adopts it. All you need to remember is the button.

One rule decides every channel's state. A channel is muted when a
switched-on named mute group contains it, or when the `M` master is on and
the channel is selected. The same rule with the solo group and the `S`
master decides every solo. A channel in a switched-on named group shows
the group's mark when the channel is not selected, while its group is
being edited, or when the group is on but the master is off. A selected
channel that is not muted by either rule shows the pause mark while the
master is off. Solo follows the same three cases.

`M` is on when TotalControl starts. While no channel is muted its outline is
dimmed in its blue; while at least one channel is muted its outline and
label are bright in its blue, with no fill. Press
it and the whole mute group switches off for the moment: the master and
every selected channel show the pause mark before the `M`, and the channels
become audible again. The selections stay in place. Press `M` again and the
same channels are muted together. The mute master works on every routing,
not only the submix you are looking at. A named mute group is per submix:
a member is muted only on the routings where it belongs to that group.

The pause mark means the selections are kept, not cleared. Clicking a
channel that is already in the group takes it out of the group; a linked
stereo pair goes with it, and the rest of the group is unaffected. While
the group is off, a mute click selects a channel without audibly muting
it; it joins the group and mutes when you press `M` again. A master that
is off with no selection shows the plain dimmed face, without the pause
mark.

A named mute group that is switched on keeps its members muted on their
group routings even while the `M` master is paused. On a submix where a
channel belongs to the group, the channel shows the circled `M`, lit, not
the pause mark: the group holds it, not the master. Switch to another
submix and the same channel shows no group membership there unless it also
belongs to the group on that routing. The `M` master pauses only the
channels you muted individually. A channel you muted individually and that
also belongs to a switched-on mute group stays muted while the master is
paused, and shows the circled `M` lit where it is a member.

`S` works the same way for solos over the current submix, with the same
bright and dimmed faces. A switched-on solo group likewise keeps its
members soloed while the `S` master is paused; those members show the
circled `S` lit. In PFL mode the same button becomes the PFL
master: it shows `F` while an input or playback strip is listening, and
pressing it cancels the active PFL rather than restoring it.

The mute and solo masters are shared between TotalControl and any connected
TM Remote or OSC controller. Pressing a master in one client shows the same
state in every other client. The server keeps the selections on the
channels and the master enables, so both survive a restart.

`F` is different: it gangs faders, but has no pause face and stores
nothing. Shift+click a strip to add it to the global fader group; the first
member turns `F` on with a bright outline in its colour, and gives the member's fader cap
the group colour. Keep
Shift+clicking to add or remove channels. A plain click moves the focused
strip and leaves the group alone, so you can work on a channel in the middle
of a group without breaking it. Press `F` off and the group is deleted: the
members lose the colour and the membership. Shift+click again to rebuild
it. Only level is ganged, never pan.

The group is really three groups in one: input faders gang with input faders,
software playback faders with software playback faders, and hardware output
faders with hardware output faders. One group can span all three rows, and each
row moves on its own. An empty group leaves `F` off. `F` never mutes or solos
anything, and it does not affect the stored fader groups `1`–`4` in the
`groups` card. The pause mark is two short, thick bars at seven tenths of
the label height, centred on the letter's middle: before the `M`, and
after the `S`. The masters and the channel M/S buttons draw the same mark
at the same proportion of their letter.

Every strip has the same height. A collapse button in the readout row under
the fader folds a strip so only its channel name and meter remain. The
collapsed strip's rows line up with the full strip's rows: the `M`
button sits at the same height and size as on a full strip, the `S`
(or `CUE`) button sits directly under it where the numeric readout
would be, and the meter starts at the same height and has the same
height as a full strip's meter. Both meters therefore share one
scale, and a collapsed meter can be compared with a full one at a
glance. The collapsed meter reuses a full strip's stereo VU
meter exactly, centred in the strip. Level stripes run outward
from both sides of the meter bars, the same length on a mono
channel and on a linked pair, starting a little way out from
the bars. If a slideout is open on that channel, it closes first; the
strip narrows after the panel has slid away. Collapsing and expanding
are animated: the strip width tweens, showing the full strip clipped
or revealed at the moving edge. The collapsed meter
keeps the normal VU well colour: a linked pair shows two bars, a mono
channel shows one centred bar covering the level text. A dark display face spans the bottom, so
the `+` button sits at the same height as the full strip's collapse button;
the face is reserved for future information.

The fader range is -65 to +6 dB. The lowest cap position is -64.5 dB; the
position below it is -65 dB and reads as inf. The narrow dark channel under
the cap is the **fader slot**. The channel fader and the thin FX fader use
the same slot width; the slot is slightly lighter than the page black. The
fill below the cap is only a little lighter than the channel surface, so it
shows the level without a bright white rail; the cap stays light. Its value
is shown in a dB readout
under the fader, without a unit suffix. Double-clicking that readout opens a
numeric entry field.

Output strips also carry a **balance** knob that pans the output pair
between its two channels; it appears only while the pair is linked.

Each meter has two indicators, following the host application:

- the **RMS bar** has a deliberately slow time constant so it shows average
  loudness, sine-normalised as in the host application (see "True RMS
  versus the bar's RMS" below). It is green below -3 dB, yellow from -3 dB
  to 0 dB and red above 0 dB;
- the **peak line** has zero attack so a single full-scale sample is
  visible; it is held for two seconds by default and then decays. Its colour
  follows the same green/yellow/red bands;
- **overload is the red OVR block** at the top of the meter channel. It
  lights after three consecutive full-scale samples (the global default).

Peak hold applies only to the peak line. The RMS bar is not held and keeps
following the RMS signal. The default fall rates follow the host application's own
meters for the device:

| Device | RMS bar release | Peak hold | Peak line release |
|---|---|---|---|
| UC | 25 dB/s | 2 s | 15 dB/s |
| UCX (and devices not yet measured) | 10 dB/s | 2 s | 10 dB/s |

You can change the RMS bar release in **TotalControl settings ▸ VU
METERS**: pick 10, 15, 20, 25, 30 or 40 dB/s. The **Default** button
selects the unit's own measured rate in the list, so you can see what it
is: 25 dB/s on the UC, 10 dB/s on the UCX (and on devices not yet
measured). A slower release holds the bar up longer (a steadier readout); a
faster one follows the music more closely. This affects only the RMS bar —
the peak line keeps its own hold and release. The **VU METERS** section
also has the **Peak hold time** field (seconds, 0 to 20; two seconds by
default) and the **RMS +3dB** switch. RMS +3dB on (the default) shows the
sine-normalised RMS on the bar and the RMS numeric readout, so a
full-scale sine reads 0 dB. Off shows the true RMS level. These choices
are saved in the GUI config.

The meter scale runs from -65 dB at the bottom to +6 dB at the top. The
whole area above 0 dB is red. The ruler has an unlabelled green tick at
-3 dB and a red tick beside the +3 dB
label. The green and red ticks are half the length of the other
graduations. Each tick extends a little under the fader cap; the cap covers
the line at its current level. The 0 dB tick is slightly brighter and is
repeated just to the right of the fader slot. The cap's centre line aligns
with the ticks; the two outer cap ridges are inset and lighter than the
centre line. A level below -65 dB reads as silence and does not draw a peak
line.
If the device disconnects, the meters fall to silence instead of freezing.

Input and playback meters are pre-fader and post-trim: they show the signal
after the channel trim but before its send fader, so moving a send or
changing the selected submix does not change them. Hardware output meters
are post-fader and show the finished bus.

On the Fireface UC the device publishes RMS for all eighteen hardware
outputs: AN1..AN4 from the flag-page bank and AN5/6 through ADAT7/8 from
the data-page header. The device words are measured before the row fader;
TotalControl applies the row's output fader and mute so the displayed
output meter is post-fader. The peak line and the OVR block use the
device's output record for every output row.

On the same unit every input row takes the device input RMS word for the
bar and the input peak record for the peak line; the input RMS and peak
banks cover all eighteen inputs. The device input words are taken after
the channel gain, so TotalControl uses them directly and does not add the
gain again. When the device RMS word is zero for a very low signal, the
bar uses the peak word's sine equivalent (peak / √2). The input OVR block
follows the device's input over word.

The RMS bar follows the host application's sine-normalised RMS. The
peak line follows the true peak. The numeric readout above a strip
follows the peak, not the bar, so near full scale the number can sit
below the top of the bar.

**True RMS versus the bar's RMS.** The device measures the true RMS of
the signal. The RMS of a sine wave is its peak divided by √2, which is
3.01 dB below the peak. A full-scale sine therefore has a true RMS of
-3.01 dBFS. With **RMS +3dB** on (the default), the bar adds 3.01 dB to
every true RMS reading. This is
sine normalisation, and it is the host application's convention. The
same full-scale sine then reads 0 dB on the bar, level with its peak.
Loud programme whose true RMS is within about 3 dB of full scale reads
above 0 dB on the bar and enters the red section. A full-scale square
wave reads +3.01 dB on the bar, because a square wave's true RMS equals
its peak at 0 dBFS. For example, a signal with a true RMS of -1.6 dBFS
shows at +1.4 dB on the bar.

Normalisation changes only the zero point. It adds the same 3.01 dB to
every reading, so relative levels and crest factor are unchanged. In
amplitude the displayed level is the true RMS multiplied by √2. The
peak line is not normalised. A full-scale peak sits exactly on the
0 dB line of the scale, and the line is held for two seconds after the
peak. The OVR block lights when a peak comes within 0.1 dB of full
scale.

The meters use a two-second peak hold by default; **TotalControl
settings ▸ VU METERS ▸ Peak hold time** changes it. The OVR block lights on the
device's own over feed where it carries one, and on any peak within
0.1 dB of full scale. The device over trigger is a TCS setting: a count
of consecutive full-scale samples, three by default.

The meters show the level as it arrives at the interface. If the host
(PipeWire) volume is below 0 dB, a full-scale recording reaches the
interface that much lower and the playback meter reads correspondingly
low. The Audio tab shows the host volume and has a `0 dB`
button; set it
to unity and use the interface's own faders for monitoring. A linked pair
shows one meter bar per channel; each bar shows that channel's own signal,
so linking controls does not copy a signal from one channel to the other.

The meters are read from the interface's own hardware meter pages
independently of the rest of the window. Moving a fader, opening a panel or scrolling does not interrupt or
freeze them. A short transient lights the peak line even when it falls
between two screen frames. When every meter has been quiet for a moment they
stop redrawing, so an idle mixer stays still; the next signal wakes them
immediately and the held peak still catches a transient shorter than a frame.

## 4. How the mixer works: submixes

The mixer is a set of buses, one per hardware output. Selecting an output
strip makes it the *current submix*. After that, every input and playback
fader edits the **send of that channel into the selected output**, and the
output's own fader is the master level of that bus.

This is the same model as the host application:

- The fader of an input or playback strip never changes what the channel
  sends to your recording or other outputs; it changes how loud that
  channel plays into the currently selected output.
- To send a channel to another output, select that output's strip and set
  the fader again. Every output remembers its own mix independently.
- The meter on an input or playback strip shows the channel after its trim
  and before the sends; the meter on an output shows the finished bus.

Selecting an output is done on that output's strip, from the routing field
at its foot. The field shows the selected output and opens a menu
above it listing every output; the current output is marked in the
menu. Its Main entry selects the Main display instead of a
hardware output. Input and playback strips then show the loudest routed
send, and moving a fader shifts every routed send of that channel together.
The Control Room's Main Out is a hardware output like any other: selecting
it edits sends into that pair only.

A routing exists only while its send level is above −∞. Drag a channel fader
all the way down and that channel's route into the current output is removed;
raise it again and the route comes back. Dragging a Matrix cell to −∞ does the
same for that crosspoint. There is no separate delete action.

## 5. Working in stereo

Input and playback pairs can be linked. When linked:

- the fader shows the louder channel of the pair and moving it shifts both
  channels together, preserving their level difference;
- the pair's balance is visible and adjustable from one knob, and keeps its
  setting at any fader level;
- the gain knob shows both values, and its position and orange arc follow the
  higher gain;
- the knob moves both preamps by the same step while the higher gain has
  range left; the wheel over the top or bottom value moves only that preamp;
- mute, solo, FX send, EQ, low cut and dynamics settings are shared from the
  left channel;
- panel buttons split into a **linked pair**: a phase pair shows `Ø L` and
  `R Ø`, for example.

Splitting a pair sets the two channels hard left and right for panning into
a submix and gives each channel its own fader. Re-linking folds the two sides
back into one pair; the balance starts at centre. The pair level is the
geometric mean of the two side levels.

When the current submix is one channel of a split output pair, a linked
pair's balance works on that mono output alone. The two outputs start hard
left and hard right, each carrying its own side of the source; turn the
balance towards the centre on one of them to send both sides there, and the
other keeps its own setting.

Linking the output pair again returns each source to its natural side and
sets every linked balance back to centre. The pair level is the geometric
mean of the two split levels. Splitting again starts the mono outputs hard
left and hard right.

When the input and the selected submix are both mono, there is no left/right
position to set: the pan/balance knob disappears and `MONO` is shown in the
same place, so the strip layout does not move. A mono input into a stereo
submix keeps a pan knob, and a linked stereo pair into a mono submix keeps a
balance knob.  The knob reads `C` at centre and `L01`…`L100` or
`R01`…`R100` elsewhere.

Output pairs carry a balance knob that exists only while linked. On the
UCX, splitting keeps both mono faders at the linked level and copies the
linked balance to both mono channels; the balance is not converted into
unequal channel levels. On the UC and the Babyface-classic, the balance is
the difference between the two channel levels, so the split reveals the two
levels that carry it.
Linking the pair again takes the left mono channel's volume and balance as
the pair values and discards the right channel's split values. A split
output's own strip shows `MONO` instead of the balance knob, whatever the
input and playback link states are. A pair assigned to the Control Room is
always stereo and never splits.

An unlinked input fader is mono and writes only that input's channel. A
linked input pair is stereo and its fader writes both channels. The UC's
front-panel volume events follow the device's own per-pair link state. The
device sets and stores that state; the mixer does not control it.

### Why the stereo laws work this way

A linked pair is one musical signal on two channels. The fader is the level of
that signal; the balance is the relative level of the two channels, like the
balance control on a hi-fi. The two channels are not summed, so the stereo
image survives.

A mono source is different. It has no left/right image of its own, so the pan
control distributes it across the two sides. TotalMix uses an equal-power pan:
at centre each side receives about −3 dB, so the source keeps the same
loudness as it moves. The older Hammerfall TotalMix used a 6 dB law (each side
−6 dB at centre); the current device uses the −3 dB law.

When a linked pair feeds a split mono destination, each side is a separate
mono bus. The left source goes to the left side and the right source goes to
the right side. The two channels are not summed into one side, because that
would collapse the image and change the level.

The split side displays the pair level, but the DSP send is 6.02 dB lower.
This is the coherent-sum correction. If both channels carry the same signal, a
mono bus that sums them would be +6 dB louder. Halving each send keeps the
summed mono level at the same strength as one channel. The display adds the
6.02 dB back so you see the familiar pair fader value.

Re-linking cannot recover a stereo image from two independently processed
mono sides. TotalMix folds by level. A linked pair returns with the geometric
mean of the two side gains and its balance at centre. A mono source returns
with the energy sum of the two sides and the equal-power pan implied by them.
The balance you had before the split is not restored; it was lost at the
split.

A split destination's cell pan is not a continuous control. The side is the
pan. A pan value may be stored for the cell, but it does not move the device
pan. The output strip's balance is the control that moves the two split
sides.

### The source fader is a display

The fader in the Main column is not another stored send. It shows the loudest
routed send of that source, and the average pan of the sends that carry a pan.
A send that is switched off does not raise it. The first send of an unrouted
source, or a send to the first output pair, sets the fader directly to that
send. Moving a send updates the display. Moving the source fader itself is
different: it shifts every routed send by the same amount.

The display is derived from the sends and the matrix, so two different send
settings can produce the same source fader value. It is not a separate level
you can store and restore on its own; the sends and the matrix are.

Width is a linear crossfade of the side component: `1` keeps the sides, `0`
sends the half-sum to both sides, `-1` swaps them. Only the side signal is
scaled; the mid (centre) content stays at the same level. That is why width
is linear rather than equal-power. MS proc applies the same crossfade after
encoding mid/side.

The device DSP has mono crosspoints. Linked and split are host groupings of
those mono channels. The laws above keep the musical result consistent when a
stereo pair is folded into a mono bus or a mono source is spread across a
stereo bus.

## 6. The slideout panels

Pressing a symbol button on a strip opens that channel's panel beside it.
The panel opens to the right of the strip and closes when you press the
same button again. There is no extra close button; the tabs never move.

### 6.1 Settings

The gear opens the Settings panel. Its rows follow the channel type, so
every channel of one type shows the same panel shape:

- Inputs 1/2: `stereo`, `48V`, `autoset`, `gain`, `width`, `send FX`,
  monitor processing (`MS proc`) and phase.
- Inputs 3/4: the front instrument inputs. They have their own gain preamp
  and the `inst` switch. The UC adds PAD; the UCX adds the three-level
  reference. They are not the line inputs 5–8.
- Inputs 5–8: `stereo`, the reference dropdown, `width`, `send FX`,
  `MS proc` and phase.
- Inputs from channel 9 on: `stereo`, `width`, `send FX`, `MS proc` and
  phase.
- Software playback: `stereo`, `width`, `send FX`, `MS proc` and
  phase (`Ø L` / `Ø R`, each side independently) — the top inputs
  without microphone features.
- Hardware outputs: `stereo`, the reference dropdown, `return FX`, phase,
  `no trim`, `talkback` receive and `loopback`.

Notes:

- **Gain** is the preamp gain of the four front inputs. At connect it is
  written from the saved mix. It follows the stereo link and follows the
  unit's physical encoder when one is turned on the hardware. The mic
  inputs have a dead zone at the bottom of the range: values between 0 dB
  and the first usable step (+10 dB on the UC, UCX and UFX, +9 dB on the
  Babyface classic and MADIface XT, +8 dB on the UFX II family) snap back
  to 0 dB, so the lowest nonzero mic gain is that first step. On the
  instrument-capable mic inputs the gain cannot go below +8 dB while the
  instrument input is engaged.
- **Width** narrows or widens the pair: `1.00` full stereo, `0.00` mono,
  `-1.00` swapped channels. It is hidden on a mono input pair and on a split
  software-playback pair.
- **MS proc** encodes or decodes the pair as mid/side. It is hidden on a
  mono input pair and on a split software-playback pair.
- **Phase** is the `Ø` button; engaged phase shows green.
- The `ref.` label appears only with the reference dropdown below it. The UC
  has no per-channel reference control, so its channel panels show no `ref.`
  label.
- The **send FX** knob and the strip's thin FX fader are the same control;
  the **return FX** knob on outputs is the return level of the FX bus.
- The **reference dropdown** sets the input or output reference level. On
  an input it offers the served unit's Level Range list for that channel:
  −10 dBV, +4 dBu or Lo Gain on UCX inputs 3/4, and +13 dBu or +19 dBu on
  UCX II and UC II inputs 3–8. Each such channel keeps its own level
  unless linked. On the UCX, inputs 5–8 move together. The
  three line-output pairs (AN 1/2, AN 3/4 and AN 5/6) share one output
  reference, so changing any one changes all six channels. The Phones pair
  has its own reference.
- `loopback` makes this output's signal available on its input channel, so
  recording software can capture what the output plays. The input meter keeps
  showing the physical input; the loopback signal is only in the record path.
  `no trim` and `talkback` receive are host-side settings. Both buttons
  stand at the bottom of the output panel, just under a separator
  line. A second separator line stands
  under the top button row of every channel settings panel.

On/off controls sit at the left of their row. Engaged switches light orange
(`48V`, `stereo`, `autoset`, `inst`, and others) or green (phase).

### 6.2 EQ and Dynamics

The `EQ` and `D` buttons open the equalizer and the dynamics panel. See
[sections 7](#7-equalizer) and [8](#8-dynamics).

### 6.3 Trim

`T` on an input or playback strip is the pre-fader trim of the channel: it
attenuates the channel before all of its sends, whatever output it plays
into. The tab lights while trim is active, and its tooltip shows the value.

At its bottom position the trim makes the routing currently shown reach −∞:
that routing is removed, while the channel's other routings keep their
levels. This is the same rule as moving the send fader itself to the bottom,
and the strip's fader shows the effective level.

## 7. Equalizer

EQ is available on every hardware input and hardware output. The panel shows
the response plot with three coloured segments — red low, green mid, blue
high — built from the three band frequencies. The panel's EQ button is
orange while EQ is enabled.

Three bands, each with gain, frequency and width:

| Parameter | Range |
|---|---|
| Gain | ±20 dB |
| Frequency | 20 Hz – 20 kHz |
| Width (Q) | 0.7–5.0 (0.4–9.9 on units whose generation admits the wide range) |

- Band 1 and band 3 can be a bell or a shelf; band 2 is always a bell; band
  3 can instead be a low pass.
- The knobs of each band carry the colour of its segment.
- Every band keeps its frequency even when the band is off, so the plot
  never jumps.

Pressing a band's type button does not change the filter straight away. It
opens a list of the band's other types over the knobs below — the type the
button already shows is not listed again — and the change happens when you
pick one. Band 2 is always a bell, so its button opens no list.

While EQ is bypassed, all the band colours in the panel — plot, handles,
knobs and type buttons — are muted. They are bright while EQ is enabled.
Where the response runs past the top or bottom of the plot it is cut
off at the edge rather than flattened along it.

The menu button at the top right of the panel opens the preset menu.
The menu floats above the mixer: opening it moves no strip, and
near the right edge it flips to open to the left instead of running
off the window. Hovering **Recall**, **Save** or **Factory** opens its list beside the
menu: the sixteen EQ preset slots for Recall and Save, the factory
presets for Factory. The preset you last applied to a channel stays
highlighted when you reopen the list, in every connected TotalControl
and after a restart. **Reset** clears the highlight, flattens the
gains and bypasses EQ.
**Export** saves the channel's EQ settings to an EQ preset file
(`.tceq`), and **Import** loads one back. Clicking elsewhere closes
the menu. **Rename** lists the sixteen preset names; picking one
opens a small dialog where you can type a new name for that slot
(an empty field restores the default `EQ Preset N` name). The new
name is kept on the server, so every connected TotalControl sees it.

The low-cut row holds the low-cut on/off button, its frequency knob and the
slope buttons (6/12/18/24 dB per octave), standing on a lighter band
across the panel so the row reads as its own section. The low cut is orange:
its button lights with an orange outline and orange label, like the
stereo button, while enabled, and while it is on the part of the
plotted response below its frequency is orange. While it is off, no
orange segment is drawn. There is no dotted line at the low-cut
frequency: drag at the bottom edge of the plot, or use the
frequency knob, to move the cutoff. Low cut is independent of the
main EQ; you can edit it while it is off, and it is only heard when
enabled.

Double-clicking an EQ handle on the plot resets that handle. The response
line stays visible through the handle circles while you drag one. No value
readout appears inside the plot while you drag; the band knobs below the
plot show the values.

## 8. Dynamics

`D` opens the dynamics panel, on hardware inputs and hardware outputs. The
graph is an input-to-output level curve: green below the expander
threshold, where the expander pushes quieter signals further down; blue
in the neutral range between the thresholds; red above the compressor
threshold, where the compressor limits. While the panel is closed, the
`D` tab itself stays lit whenever any part of the panel is active —
Dynamics on or Auto Level on.

The panel has:

- a `DYN` switch at the top left and a menu button at the top right;
- shared **gain**, **attack** (0–200 ms) and **release** (100–999 ms) used
  by both compressor and expander, on a lighter band across the top of
  the panel — these three knobs carry their unit (`dB`, `ms`, `ms`) just
  inside the bottom of the knob's circle, and their name labels sit at
  the bottom of the knobs;
- a **compressor** column: threshold −60…0 dB, ratio 1:1…10:1 (red);
- an **expander** column: threshold −99…−20 dB, ratio 1:1…10:1 (green),
  the two columns on the panel's standard surface between the bands;
- an **auto level** row: an `auto`/`level` button, maximum gain 0–18 dB,
  headroom 3–12 dB and rise time 0.1–9.9 s, standing on a lighter band
  across the panel so the row reads as its own section. The band runs
  to the bottom of the panel, level with the strip's submix selector.

The `DYN` button is orange while dynamics is on. While dynamics is off,
the plot and the shared, compressor and expander knobs are muted. Auto
Level is separate: its button and knobs follow the `auto`/`level` switch
alone, whatever `DYN` is set to. A change to any knob updates the whole
dynamics block of that channel.

The menu button at the top right opens the preset menu, like the EQ
panel's: **Recall** and **Save** use the sixteen Dynamics preset slots,
**Factory** lists the factory presets, **Reset** restores the factory
dynamics settings and clears the highlighted preset, **Export** saves
the channel's dynamics to a Dynamics
preset file (`.tcdyn`), **Import** loads one back, and **Rename** renames
a preset slot for every connected TotalControl.

## 9. FX: sends, reverb and echo

The `FX` knob in the right sidebar opens the FX column, when the unit has an
FX bus. It lights while the column is out. Beside the button, the sidebar
shows the DSP load percentage: the share of the unit's processing that the
enabled EQ, dynamics, Auto Level, low cut and FX currently use. Every input and playback strip can
send to it:

- the thin fader at the top of the strip (or `send FX` in the Settings
  panel) is the send level; its fader slot fills orange when raised;
- an output strip's thin fader (or `return FX`) is how loud the FX return
  plays on that output; its fader slot fills green when raised.

The column holds **Reverb** and **Echo**, each with an on/off switch and a
type menu. Both carry predelay, room
scale, cutoffs, width and volume for reverb; delay time with a BPM readout,
feedback, high cut and width for echo. The delay and BPM readouts are two
views of one value. The echo block also shows the FX bus level meters,
drawn like a collapsed channel's meter and at the same height, so all
meters share one scale.

## 10. Control Room

On the UCX and UC the Control Room section sits at the right of the Hardware
Outputs row. The Babyface-classic omits it until its host-side Control Room
writes are mapped. It turns ordinary hardware outputs into
monitoring destinations with fixed names: `Main`, `Speaker B` and `Phones 1–4`. Every hardware output is either
assigned in the Control Room or remains an ordinary output in the Hardware
Outputs row; there are no empty slots.

### Control Room behaviour

The Control Room assigns ordinary hardware outputs to monitoring roles. It
does not create a new mixer bus.

| Term | Meaning |
|---|---|
| Main Out | The primary engineer monitor output. |
| Speaker B | The alternative engineer monitor output. |
| Phones 1–4 | Performer headphone outputs. |
| Monitor output | Main Out while Speaker B is off; Speaker B while it is on. |
| Monitor action | Dim, Recall, Mono, Talkback, External Input or Mute FX. |
| Talkback receiver | A hardware output whose Talkback receive switch is on. |

The monitor actions apply as follows:

| Action | Main Out | Speaker B | Phones 1–4 |
|---|---|---|---|
| Dim | Yes | Linked to Main only | No |
| Recall | Yes | Linked to Main only | No |
| Speaker B | Switches to Speaker B | Switches to Main | No |
| Mono | Active monitor output | Active monitor output | No |
| Talkback | Listenback path | Talkback receiver only | Talkback path |
| External Input | Yes | Yes (monitor path) | No |
| Mute FX | Yes | Yes (monitor path) | No |
| Cue/PFL | Target only | Target only | Target only |

Speaker B is a second monitor path. Exactly one of the two monitor outputs
is audible at a time: with Speaker B off, Main Out is audible and Speaker B
is muted; with Speaker B on, Speaker B is audible and Main Out is muted. The
inactive monitor output is silent — it is monitor-muted, so audio routed to
it is not heard. This holds while the scene is applied and re-applied (at
startup, playback start and rate changes), not only after a separate mute
step: a monitor controller must not leak audio through the inactive output.

The Speaker B strip's LINK button gangs its fader to Main: moving either
fader moves the other by the same amount and keeps the relative offset
between them. Dim and Recall move both by the same amount. With the link
off, Speaker B keeps its own level and Dim and Recall act on Main Out only.

Speaker B needs an assigned Main and an assigned Speaker B output. Until both
are assigned, the `speaker B` button stays visible but does nothing, and the
Speaker B entry in the Assign menu stays visible but grayed out. Assign a Main
first, then Speaker B. Assigning Main B copies the Main submix and the Main
FX-return levels to the Speaker B output, so the new monitor path starts
with the Main mix. Clearing either assignment also clears Speaker B.

Phones 1–4 are not monitor outputs. Dim, Recall, Mono, External Input and
Mute FX do not affect them. Talkback uses its own Phones Dim amount.

Every Control Room output is a stereo pair. An assigned pair is linked and
cannot be unlinked; assigning a split pair links it. The Settings panel's
`STEREO` control stays engaged for Control Room pairs, and `Set all channels
mono` does not split them. This stereo pair link is separate from the Speaker
B LINK button, which gangs the Speaker B fader to Main.

### What the destinations mean

- **Main** is normally the engineer’s monitor output: the speakers in the
  control room.
- **Phones 1–4** are normally the performers’ headphone outputs. They are
  not the engineer’s headphones unless you assign one of them that way.
- **Speaker B** is an alternative monitor output, for a second pair of
  speakers or a second listening position.
- **Cue/PFL to** chooses where the engineer’s cue or PFL signal is heard.

So the usual studio picture is: the engineer listens on Main, the performers
listen on Phones, and the Control Room decides which physical outputs play
those roles. Assigning a pair moves it out of the ordinary Hardware Outputs
row and gives it the fixed Control Room name.

### The button stack

The buttons are one channel wide, in the host application's order:

- **dim**, **recall**, **speaker B**;
- **mono**, **talkback**, **ext. input**, **mute FX**;
- **settings**, immediately above **assign**.

| Button | Kind | Outputs affected | In the current mix |
|---|---|---|---|
| `dim` | Latching | Main Out; Speaker B if linked | Yes, snapshot and scene |
| `recall` | Momentary | Main Out; Speaker B if linked | No, momentary |
| `speaker B` | Latching | Switches monitoring between Main and Speaker B | Yes, snapshot and scene |
| `mono` | Latching | Active monitor output | Yes |
| `talkback` | Toggle | Every Talkback receiver, plus Phones and Main for Listenback | No, momentary; receive flags are in the current mix |
| `ext. input` | Latching | Main Out | Yes, snapshot and scene |
| `mute FX` | Latching | Reverb and Echo returns on Main Out | Yes |
| `settings` | Toggles the dialog | — | No |
| `assign` | Opens the menu | The monitoring assignments | No, preferences |

### Dim

Dim needs an assigned Main Out. Without one it leaves the mix unchanged and
never acts on a Phones output.

**Dim** is a latching button. Engaging it saves the current Main Out level,
lowers Main Out by the configured Dim amount and engages the device Dim
state. Turning Dim off restores the saved level. Moving the Main fader while
Dim is engaged changes the level you hear, but not the saved pre-Dim level:
turning Dim off returns to the level saved when Dim was engaged. Changing the
Main Dim amount while Dim is engaged updates the current attenuation
immediately. Reassigning or clearing the Main Out turns Dim off first.

Dim affects Main Out. With the Speaker B LINK engaged, Speaker B follows the
Main fader, Dim and Recall by the same amount, keeping its offset. With the
link off, Speaker B keeps its own level. Dim does not attenuate the Phones
outputs; Talkback has its own Phones Dim amount.

Dim is part of the current mix and is stored in a snapshot and a scene. The
saved scene stores the active state, the pre-Dim speaker levels and the Dim
amount, so loading it restores the same dimmed monitoring state.

### Recall

**Recall** sets the Main Out level to the configured listening volume. It is
momentary: it does not latch and has no lit state after release. When Dim is
engaged, Recall changes the saved pre-Dim level and the current dimmed level
together.

Recall needs an assigned Main Out and never acts on a Phones output. With the
Speaker B LINK engaged, the Speaker B pair moves by the same amount as Main,
keeping its offset; unlinked, it keeps its own level.

### Speaker B

**Speaker B** is a latching button that switches monitoring from Main to the
output assigned to Speaker B. Both the Main Out and Speaker B must be
assigned first. The button lights while Speaker B is the active monitor
path. The other monitor output is muted while inactive: with Speaker B off
the Speaker B output is silent, and with it on Main Out is silent (see
[Control Room behaviour](#control-room-behaviour)).

Speaker B is part of the current mix and is stored in a snapshot and a
scene. Loading a scene restores the saved monitor path after the
saved assignments are installed. Clearing the Speaker B assignment also
clears Speaker B and turns the button off.

The Speaker B strip shows a LINK button in place of CUE. Pressing LINK gangs
the Speaker B fader to Main as a fader group: moving either fader moves the
other by the same amount and keeps the relative offset. The FX-return fader
is ganged too, and Dim and Recall move both by the same amount. LINK lights
orange while engaged, like the stereo button. The Speaker B button already
monitors that pair, so the strip has no CUE. Unlinked, Speaker B keeps its own
fader level.

### Mono

**Mono** is a latching monitor check. It acts on exactly one output: the
active monitor output. That is Main Out while Speaker B is off and Speaker B
while it is on.

While Mono is active:

- the left and right signals of the active monitor output are each
  attenuated by 6 dB and then summed;
- the sum is fed to both sides of that output;
- the inactive monitor output keeps its normal stereo mix;
- the Phones outputs and every other hardware output keep their normal stereo
  signal.

A centred signal therefore keeps the same level when Mono is engaged. The
6 dB attenuation on each side prevents the level rise of a direct L+R sum.

The Mono state belongs to the monitor path, not to one assigned pair. If
Speaker B is switched on while Mono is active, Main Out returns to its normal
stereo mix and Speaker B becomes mono. Switching back makes Main Out mono
again and restores Speaker B. Mono stays active until it is switched off.

Mono applies to the signal currently monitored on the active output,
including the External Input pair while External Input is active. It does not
change the Cue/PFL target, Talkback routing or any source levels outside that
monitor output.

Mono is part of the current mix, so it is saved in a snapshot and restored
with it. Without an assigned Main Out there is no active monitor output and
Mono has no effect.

### Talkback and Listenback

Talkback is the engineer’s communication path to the performers. Click
**talkback** to switch it on; the button stays lit while it is active. Click
it again to switch it off. Talkback is momentary: opening a scene or
restarting TCS starts with Talkback off. The per-output receive
switches are part of the current mix and are restored with it.

While Talkback is active:

- the selected Talkback microphone is sent to every output whose Talkback
  receive switch is enabled;
- the other signals on those outputs are attenuated by the Talkback Dim
  amount, so the performer hears the engineer without losing the cue mix
  permanently;
- the FX returns on the affected outputs are silenced, without switching the
  Reverb or Echo processors off;
- Listenback, when configured, sends the recording-room microphone to Main
  and attenuates Main by the Listenback Dim amount.

The Phones outputs are Talkback receivers by default. Any other hardware
output can be added with its Talkback receive switch.

Talkback only rewrites active routes; silent sends are left alone. Switching
Talkback off restores the previous sends and FX-return levels.

The Talkback source, Talkback Dim, Listenback source and Listenback Dim are
set in Control Room Settings. The Talkback receive switch is on each output’s
Settings panel. RME’s Control Room uses both directions; TotalControl exposes
the Talkback button and the receive switches.

### Mute FX

**Mute FX** is a latching control. It silences the Reverb and Echo returns on
both monitor paths, Main Out and Speaker B, without switching either effect
off. Releasing it restores the previous return levels.

Mute FX saves the Main Out FX-return levels, writes −65 dB to both monitor
pairs, and restores the saved Main levels when the button is released; both
Speaker B sides then take the saved Main-left level. Both monitor
pairs are muted so the action stays in effect when you switch between Main
and Speaker B. Phones is not part of this path. Mute FX is part of the mixer
scene and a snapshot. Writing a Main Out or Speaker B FX-return level
above −65 dB while Mute FX is on turns Mute FX off.

### External input

**Ext. input** replaces both monitor mixes, Main Out and Speaker B, with the
stereo hardware-input pair selected in Control Room Settings. It applies the
configured gain, mutes their FX returns, and latches the button. Releasing it
restores the normal monitor mixes. The Phones outputs keep their own mixes.
The source list contains hardware inputs only.

The button is available when a source pair is configured and a Main Out is
assigned. Changing the source or gain while External Input is active
re-engages the path with the new values. The active External Input state is
stored in TCS-state and restored when that scene is opened.

### PFL

With `Live Mode, PFL replaces Solo` enabled, the Solo button on every input
and playback strip becomes **PFL**. PFL sends that channel pre-fader and at
unity to the selected `Cue/PFL to` output, silences the other sources in that
output, and temporarily mutes that output's FX returns. Releasing the last PFL
channel restores the previous submix and FX returns.

PFL and Solo are separate states. Switching the mode changes which button the
strips show; it does not convert, clear or restore either state. Both are
stored in TCS-state.

`Exclusive Solo/PFL Mode` keeps one PFL control and one Solo control active.
Engaging another PFL releases the previous PFL; engaging another Solo releases
the previous Solo. PFL and Solo do not release each other. The Control Strip's
global Solo master shows `F` while a PFL is active; it turns the active PFL
off and does not restore it. Output strips use Cue. The active PFL channels
are stored in TCS-state and restored when that scene is opened.

### What is stored where

| State | Stored in |
|---|---|
| Main and Speaker B assignments | TCS-state; also saved in a scene |
| Phones 1–4 destinations | TCS-state; also saved in a scene |
| Main Dim amount, Recall level, Talkback/Listenback settings, Speaker B link | TCS-state; also saved in a scene |
| Dim and Speaker B active state | Current mix (snapshot and scene) |
| Talkback and Listenback active state | Not stored; starts off |
| External Input and PFL active state | Current mix, snapshot and scene |
| Mono, Mute FX and the mixer levels | Current mix (snapshot and scene) |

### Control Room Settings

The Talkback source and Dim, Listenback source and Dim, Recall level, Main Dim,
External Input and Gain, and the Solo/PFL modes are set on the settings
window's **Control Room** tab. Press `settings`, immediately above `assign`;
the settings window opens on that tab and the cell lights. A second press
closes the window. From any other tab, pressing `settings` brings the
Control Room page up, raises the window to the front and leaves it open.

The tab has four sections:

- **Talkback**: source and Dim.
- **Listenback**: source and Dim.
- **Main Out**: Recall, Dim, External Input and Gain.
- **Solo / PFL Mode**: `Live Mode, PFL replaces Solo` and
  `Exclusive Solo/PFL Mode`. The same two modes are also available as the
  `live` and `excl. solo` toggles in the sidebar's Options card, for switching
  them without opening this panel.

The source lists start with `None` and then use the hardware input names. The
five level controls cover `-65.0` to `0.0 dB` in 101 steps: whole dB
from `-65.0` to `-35.0`, then half-dB steps to `0.0`. Scrolling over one
moves it by one step per notch. The settings
are saved per device in TCS-state, not in the current mix.

Changes apply as you make them — the panel stays open so you can hear the
effect while you adjust, and the External Input source/gain and the Solo/PFL
modes reach the running device immediately. Pressing `settings` again, `Close`
or `Escape` dismisses the panel; there is nothing to confirm and nothing to
cancel. `default` restores the default values.

### Assigning outputs

`assign` opens the destination menu. The first level lists the destinations
your unit offers — the same names as the Control Room channels — plus
`Cue/PFL to`, which
chooses which output carries your cue/PFL signal and never reassigns
hardware. The second level opens to the left of the first. It lists the
hardware channels as their predetermined names (`None`, then every hardware
output, current choice in bold). Choosing
`None` clears a destination. Main Out always holds a pair — it defaults to
AN 1/2 and has no `None` — so Speaker B can never be left as the only Control
Room channel.

A hardware output can sit in only one monitoring destination. Assigning it to
a second destination moves it there instead of showing it twice. Clearing a
destination returns the output to the Hardware Outputs row.

Speaker B appears only on units with a Speaker B monitor path, and the
Phones entries follow your unit's Phones paths.

Speaker B needs an assigned Main. Without one, the Speaker B entry stays in
the first-level list but is grayed out and opens no second level. Assign Main
first. Clearing Main also clears Speaker B.

Control Room channels are always stereo: an assigned pair is linked and
cannot be unlinked, so the `STEREO` switch in its Settings panel stays
engaged and does nothing. A split pair is linked when it is assigned. `Set
all channels mono` leaves the assigned pairs linked.

Control Room channel names are fixed destination names: in `user` name mode
they are always `Main`, `Speaker B` and `Phones 1`–`Phones 4`; in `orig.`
name mode a Control Room strip shows the factory name of the hardware pair
feeding it, like every other strip. They cannot be renamed. The hardware
channel feeding each destination is listed by its own hardware name in the
second menu level.

The Main and Speaker B assignments are TCS-state. They are restored at
startup. A snapshot does not change them; loading a scene restores the
assignments saved in that scene.

Clicking a Control Room strip — including its name, fader or switches —
selects it as the current submix, like any other output. Control Room
channels are ordinary outputs for routing, so a hardware output stays a
submix even while it is your monitoring destination.

The Control Room buttons (dim, speaker B, mono, and so on) behave like the
front-panel equivalent controls of the unit.

## 11. Gestures

- **Drag** a fader, knob, matrix cell or EQ handle to change it. The drag
  keeps working even when the pointer leaves the control or the window,
  until you release it. The pointer stays ordinary over these controls; the
  resize cursor appears only while a matrix cell is being dragged.
- **Hold Shift** while dragging for fine adjustment. This works on faders,
  knobs, matrix cells and EQ handles.
- **Scroll** over a fader or knob nudges it. One notch moves a level by
  about 1.2 dB near the bottom, 0.6 dB around −20 dB and 0.3 dB near the
  top, like TotalMix. Hold **Shift** while scrolling to move a quarter of
  that. On a knob that shows two values, scrolling over one value changes
  only that value; scrolling over the rest of the knob changes both.
- **Double-click** a channel fader to toggle it between 0 dB and the
  bottom; double-click the FX fader, a knob or an EQ handle to reset
  that control; double-click a matrix cell to toggle it between off and
  unity; double-click a channel name to rename it; double-click the dB
  readout to type a value; double-click a strip's background to collapse
  it.
- Ordinary buttons act once per click.
- **Hover** a strip to outline it in silver. The outline follows the pointer
  and is not a persistent selection; it just shows where the next click lands.
- **Shift+click** a strip or its fader adds or removes it from the global
  fader group. The first member turns `F` on and the members' caps take the
  group colour; Shift+drag still fine-adjusts. Press `F` to delete the
  group and hide the colour. A plain click selects one strip for editing (the cursor keys and
  typed values follow it) and leaves the group untouched; there is no
  Ctrl+click.

## 12. Scene and Options menus

The top bar's `OPTIONS` menu contains a `Workspace` entry that opens
and saves the mixer scene described in section 13, and lists the
built-in factory layouts in the same submenu.

The `OPTIONS` menu contains `Audio Config`, `TotalControl`, `MIDI`, `OSC`,
`Remote`, `Channel Layout`, `ARC`, `Control Room`, `Workspace` and
`Reset Mix`. `Audio Config`, `TotalControl`, `MIDI`, `OSC`, `Remote`,
`Control Room`, `Channel Layout` and `ARC` open their tab in the settings window — a separate window with
one tab per settings area. The mixer window stays usable while it is open.
`Control Room` is shown for models whose Control Room path is implemented; the
UC and Babyface-classic currently omit it until their monitoring writes are
mapped. `Channel Layout` and `ARC` carry their own
second row of tabs directly under the settings window's tab row.

The settings window's **TotalControl** tab has a **BACKGROUND** section with a
**Dialog text size** list: 12, 13, 14, 15, 16, 18 or 20 pt, 14 pt by
default. The choice sets the text size of the settings window — every
settings page: the tabs, ARC and Channel Layout — and takes effect at
once. It does not change the mixer zoom or any other window's text.
The mixer window's top bar has its own dialog text size instead of
the mixer zoom: its labels run 2 pt larger than that size, and the
bar itself grows and shrinks with it; Ctrl+wheel over the top bar
changes it. Each debug log window likewise keeps its own text size,
changed by Ctrl+wheel over the log. Every window's choice is saved
in the GUI config.

`Reset Mix` lists the standard mixes:

| Entry | Effect |
|---|---|
| Straight playback with all to Main Out | playbacks 1:1 to the outputs, each also mixed to Main; widths normalized; nothing else routed |
| Straight playback | playbacks 1:1 to the outputs; widths normalized; nothing else routed |
| Clear all submixes | every input and playback send cleared; widths normalized |
| Clear all channel effects | EQ, low cut, dynamics, auto level, phase, M/S, width and FX send off; output FX return and phase off |
| Clear channel effects w/o Room EQ | the same channel effects on a model with Room EQ; the Room EQ filter range is left unchanged |
| Set output volumes | every output 0 dB; Main Out at the recall level (−10 dB by default) |
| Reset channel names | user names cleared |
| Set all channels mono/stereo | the stereo or mono mode of every pair |
| Set inputs mono, outputs stereo | the ADM layout: inputs split, playbacks and outputs joined |
| Total reset | straight playback to Main, effects off, settings and Main bus restored, output volumes set |
| Total reset w/o Room EQ | the same, without resetting the Room EQ filter range |

Choosing one rewrites the whole mixer in one go.

Total reset also restores the factory link state: inputs 1/2 and 3/4 are
split, the other input pairs are linked, and every playback and output pair
is linked. A pair you split before the reset is linked again. The reset then
clears the matrix and rebuilds the factory routing, so the split/link state
from the previous mix does not survive.

The settings window's **TotalControl** tab holds the GUI preferences:
background behaviour, the VU display and the snapshots. The virtual surround
outputs and the CPU-awake option are in the **Audio Config** tab's **AUDIO
ENGINE** section. MIDI, OSC, Remote and Control Room each have their own
tab in the settings window. The startup policy stands in the tray settings
window's **TotalControl** tab. The settings window is a separate window, so the
mixer stays usable while it is open. Independent options are checkboxes;
one-of-many choices are radio buttons.

## 13. Scenes, snapshots, layouts, undo and redo

TCS keeps the mixer and the recall libraries. The GUI keeps only its own
presentation state. “Scene” is the user name for a saved mixer state.

| Term | Meaning |
|---|---|
| **TCS-state** | The current mix managed by TCS: mixer, Control Room, snapshots, layouts, groups, masters, labels and the Remote metadata. TCS saves it automatically. |
| **TCS settings** | Global and per-unit server behaviour: selected unit, Remote port, OSC, MIDI, audio engine, meter OVR and the startup policy. |
| **GUI config** | The TotalControl presentation state: window, view, selection, panels, VU display and other GUI-only options. |
| **Scene** | A saved projection of TCS-state that can be recalled. |
| **Snapshot** | One named scene in a slot. The slot and name are TCS-state; the data is a scene. |
| **Device setup** | One of the unit's own six states, separate from host files. |

| Layer | Contains | Stored |
|---|---|---|
| **TCS-state** | The mixer, Control Room, eight named snapshots, labels, groups (including the global fader group), layouts, masters and the Remote metadata | TCS-state file |
| **TCS settings** | Selected unit, Remote port, OSC, MIDI, audio engine, OVR and startup policy | TCS settings file |
| **GUI config** | Window, view, selection, panels, VU display and other presentation options | GUI config file |
| **Scene** | One mixer state: routing, faders, names, trims and the device settings TCS manages | A snapshot slot or an explicit `.tcscene` file |
| **Snapshot** | A scene in a slot | TCS-state |
| **Device setup** | The unit's own six-slot state | The unit, not a host file |

### Scenes

The Options menu's `Workspace` submenu contains:

- `Open Workspace…`
- `Save Workspace`
- `Save Workspace As…`
- `5.1 Direct`
- `5.1 → 4.0`
- `5.1 Surround`

The file dialogs start in the last folder you used, or in your `Documents`
folder when there is no remembered folder. A scene is one JSON file with the
`.tcscene` extension. Save writes atomically; a failed save cannot destroy the
previous file. There is no combined workspace file; the GUI config is saved
separately and automatically. Quitting the window, or ending the process
with `kill` (SIGTERM) or Ctrl-C, saves the GUI config before the process
exits. This works the same with and without TCS. Connected is never saved:
it is derived live from whether a unit is served, so a powered-off unit
shows `(disconnected)`.

Factory scenes start from a clean mixer, not from the current one.
Routing, playback and input sends, FX sends and returns, Reverb/Echo, EQ,
dynamics, mutes, solos and labels are reset. Device-owned clock, sample rate,
reference levels and preamps are kept. No return FX or other processing is
switched on, and the FX column starts collapsed. Snapshots, layouts and groups
are TCS-state libraries and are not part of a scene; they are left unchanged.
TODO: whether a factory scene also resets those libraries is a TCS operation
to define.

Direct layouts route the virtual surround sink channels one-to-one to the
first available hardware-output pairs. On the Fireface UC/UCX that is:

| Scene | Source | Hardware outputs |
|---|---|---|
| `5.1 Direct` | Front L/R | AN1/2 |
| | Center/LFE, split mono | AN3/4 |
| | Side L/R | AN5/6 |

The 4.0 layout does not create a new sink. It downmixes the 5.1 sink
into two full-range pairs, named Front and Rear on AN1/2 and AN3/4:

| Scene | Downmix |
|---|---|
| `5.1 → 4.0` | Front L/R direct; Center to front L+R at 0.707; LFE to front L+R at 0.707; Side L/R to rear L/R at unity |

Only the front pair is treated as full range, so LFE goes to the front pair
only. The downmix layout does
not add bass management or a sub output.

`5.1 Surround` routes like `5.1 Direct`. It additionally shows only the
surround view: every hardware input is hidden, only the six surround
playback channels and the three configured output pairs are shown, and the
mixer uses the two-row view. Enabling `Virtual 5.1 output` never loads it
implicitly; load it yourself when you want that view.

Front L/Front R, Rear L/R and Side L/R remain linked stereo pairs; Center,
LFE and other mono channels are split mono. Linked user labels drop the L/R
suffix (`Front L` + `Front R` displays `Front`); a split pair shows the two
individual names. The used outputs form group 1. Loading a factory scene also
clears Control Room assignments that use its output pairs, so those pairs stay
available to the surround layout. A factory scene has no file yet: `Save`
opens Save As and writes a normal `.tcscene` file. You can remap the output
routing afterwards and save that result.

When an output pair is split, selecting one output channel selects only that
mono bus. Its strip is the only active output surface, and the source send
faders edit that mono matrix column. A linked pair keeps the pair-level
submix.

A scene contains:

- the current mix, including Dim/Speaker B state;
- user channel labels;
- Control Room assignments and monitoring settings;
- active Cue, External Input and PFL states;
- each output's Talkback receive flag, as part of the current mix;
- the virtual surround-output settings.

A scene does not contain the eight snapshots, the six layout slots, the
groups, the GUI view or window state. Those are separate TCS-state or GUI
config. Undo/redo history, open dialogs, meters, animations, pointer state,
active Talkback and Listenback, and transient selections are not saved. The
unit's six device setups and the device serial number are device state.
Sample rate, pitch/varispeed and the active Dim and Speaker B states are
TCS-state.

Opening a scene replaces the mixer and applies it to the device. The GUI first
warns that loading a scene will overwrite the current mix; the buttons are
`Cancel` and `Open` (or `Load` for a factory scene). `Cancel` leaves the
current mix unchanged. A scene written for a different device model is
refused.

TCS-state is saved by TCS; the GUI
config is saved by the GUI. There is no combined workspace file.

Opening one top-bar menu closes the other at once. Submenus open on the first click.

### Snapshots

**Snapshots** are eight slots named Mix 1 to Mix 8. A snapshot remembers
how the mixer sounded at one moment: faders, mutes, solos, EQ, dynamics,
routing, FX and the Control Room. Storing captures the current mix.
Recalling brings that mix back at once, in every window and in a
TotalMix Remote. The last slot stored or recalled stays lit everywhere:
the active slot is one shared value, and windows cannot disagree about it.

A snapshot remembers the sound only. It does not remember which strips
are hidden, which controllers may see a channel, group memberships, or
trim gains. Recalling a snapshot therefore never changes your strip
layout, your controller visibility, your groups or your trims. The load
settings in **TotalControl settings ▸ SNAPSHOTS** travel with each recall
from the window that makes it.

Four settings decide what a recall applies:

- **Do not load**: `—` (the default) loads everything. `Main Volume`
  keeps the current Main monitor level. `Main/Phones volume` also keeps
  the current Phones levels. `Control Room settings` keeps the whole
  Control Room across the recall.
- `Include Room EQ` on (the default): on, the snapshot's Room EQ
  settings apply. Off: your current Room EQ settings stay.
- `Include Record/Play` off (the usual setting): recalling leaves the
  record-enable and play switches exactly as they are now. On: the
  snapshot's settings apply.
- `Include Groups` off (the usual setting): recalling leaves group
  memberships as they are now. On: the snapshot's groups apply.

All four belong to the window they are set in. Changing one in a
window changes only that window. Press a slot twice in quick succession to rename it in
place: the slot becomes a text field, Enter keeps the name and Escape
drops it. An empty name restores the default `Mix n` label. TCS saves
everything automatically while it changes and again when it closes, the
unit is lost or units are switched. Nothing here is saved by hand.

### Layouts

**Layouts** are six slots that remember which strips are hidden.
Storing captures the hidden set. Recalling brings it back in the window
that asked. A layout never changes how anything sounds: no fader moves.

The Channel Layout tab in the settings window (Options → Channel Layout) edits channel by
channel: the `Hide` column for the main screen, and the controller
columns for MIDI/OSC visibility (which controllers — MIDI or OSC 1 to
4 — may see the channel). Edits apply at once; closing the settings
window keeps them.

Controller visibility is shared. When the window is connected to TCS,
the visibility settings are stored by TCS for the unit, and a change
in one window appears in every other connected window and in the
controllers TCS runs. A window running without TCS keeps its own
visibility settings on its own computer. A linked pair of channels
is set on its left channel and applies to both channels until you
separate the pair.

Recalling a layout shows or hides strips in the window that asked for
it. Other windows keep their own strips as they are. Press a layout
slot twice in quick succession to rename it in place, as with
snapshots. Collapsing or expanding a strip after a recall marks the
active layout with the dirty dot; storing clears it. Layouts are not
part of snapshots and not part of undo: undo restores the mix, never a
layout. The last thing to know is a naming trap: a "layout" here means
which strips are visible. The sizes, colours and controls drawn on each
strip are a separate presentation setting (`gui-layout.json`), described
where the GUI preferences are.

Undo restores the mix as it was before your last mix-changing step; every
continuous drag of one control counts as a single step. A drag in
TotalMix Remote groups into undo steps the same way while it moves
quickly. Redo reapplies what
you undid. The Undo and Redo buttons dim when there is nothing to undo or
redo. They keep a button face at all times, like the snapshot buttons: the
snapshot's selected, lighter face when a step is available, a darker recessed
face when not, so they always read as buttons without drawing the eye. TotalMix Remote's Undo
and Redo buttons follow the same server journal:
they enable when a step is available and dim when it is not. Device settings
and window layout are not part of undo.

### Groups

Four groups, each with its own membership and three independent links: mute,
solo and fader. They are part of TCS-state.

To build one:

1. Press `edit` in the `groups` card. All twelve storage places — `M1`–`M4`,
   `S1`–`S4` and `1`–`4` — flash.
2. Click the place to fill, for example `1` for fader group 1. Only that place
   keeps flashing, its current members are pre-selected, and the button reads
   `end edit`.
3. Click strips to add or remove them. The session is modal, so a plain click
   is enough; Shift+click also works anywhere on a strip, including its fader.
4. Press `end edit` to store. The place stops flashing and keeps its colour,
   and the fader caps of the members take the same colour. A place left
   empty stays off: an empty group never lights.

Clicking another storage place stores the current one and starts the next, so
`1`, `M1` and `S1` can be filled in one session. Esc leaves the session
without storing what was just built. Outside a session, pressing a place
that has no members of its kind does nothing — define it with `edit` first.
The rule holds whichever client presses it: the server enables a group only
while it has members, so an empty place stays dark from TotalMix Remote, OSC
or MIDI as well.
Member mute and solo buttons carry a
circled letter: bright while any containing group is on, dimmed while none
is. A channel can belong to two mute groups or two solo groups at once.
The circle does not show which groups they are.

With the fader link engaged, moving one member applies the same dB change to
the others, so their relative balance is preserved. A fader group can
hold channels from any row — inputs, playbacks and outputs together —
unlike the mute and solo groups, which keep their own domains. A member parked at the
bottom stays there until the dragged fader moves far enough to carry it
back up. Dragging any member fully down takes the whole group fully down.
Mute and solo propagate the same way.
To clear one group, press `clear` and then click its place. Clearing a
mute group clears its memberships on every submix, unmutes its members and
returns their buttons to plain `M`.

The fader groups carry red, blue, green and violet, on their cells and on the
caps of their members; mute cells are steel blue and solo cells amber. A group
that has members — on or off — shows a small line in its colour at the bottom
of its cell.
Shift+click on a strip or its fader builds the **global fader group** (the
`F` master above the faders). While the group is ganged its members' caps take
the group colour and their levels move together; pressing `F` off deletes
the group. A stored group colour replaces the global colour on a cap that
belongs to both. A channel in an engaged stored fader group does not follow
free-group moves.

Two destinations can also be linked as one: when both Main and Speaker B have
an output assigned, a send written at one destination is copied exactly —
level, pan and mute/solo flags — to the same send at the other. An output
carrying a Mirror value behaves the same way toward the destination it names.

Group editing works the same way in TotalControl and TotalMix FX:

- Opening an edit session suspends the group being edited. The other
  groups keep working. `end edit` stores the membership and switches the
  edited group back on when it has members; an empty commit leaves it off.
- During the session a member's button shows the place number, such as
  `M2`, instead of the circled letter, and it lights up like any pressed
  button.
- Membership is per submix. A click toggles membership in the chosen place
  at the current routing only; select another output submix to edit that
  submix's membership. Clearing a group removes its memberships everywhere.
  Joining does not mute, solo or move the channel. Joining is additive for
  mute and solo:
  the channel keeps its other groups. A fader cap that already belongs to
  a stored fader group cannot join another stored fader group. Click the
  cap itself; clicks on the strip body only select it.
- A click that does not fit the place throws every member out of the
  pending group. This includes
  clicking a hardware output while building a solo group. Outputs have
  a Cue button in the Solo position, and clicking it counts as the same
  invalid click. In TotalControl the emptied place is off at `end edit`.
- A mute group never mixes domains. Clicking an output while building an
  input mute group throws the inputs out and keeps only the output.
- The strip face shows the effective state. A channel you muted
  individually with the master on shows a plain lit button, the circle
  hidden. A selected channel held off by a suspended master, with no
  switched-on group keeping it on, shows the pause mark. A member of a
  switched-on named group shows the circled letter lit — even while the
  global master is paused, because the group holds it. A member of a
  switched-off group shows the circled letter dimmed. You cannot always
  see who belongs to a group.

Groups are saved in TCS-state. Loading a scene replaces the current groups
with the stored ones.

## 14. Latency

The Audio tab shows `Latency in` and `Latency out`.
`Latency out` (hover: "Latency out (host to analog output)") is the
host-to-analog-output latency. `Latency in` (hover: "Latency in (analog input
to host)") is the analog-input-to-host latency. Both show the value as `x.x ms`
on the first line and the contributions in milliseconds below. `Latency in`
shows `—` when there is no capture stream or no measured device value for the
rate.

```text
Latency out = host term + bus + converter
Latency in  = capture host term + device in
```

The host term is the live playback `snd_pcm_delay`: the ring fill plus the
in-flight USB queue. The bus and converter are the device output path A. The
capture host term is the live capture `snd_pcm_delay`; device in B is the ADC
plus capture delivery. The queue is counted once. The host term's label
follows the authority: `graph` on the PipeWire and JACK paths, `ring` on
direct ALSA.

A and B are the two halves of the measured device span D: `D = A + B`.
D is measured by the output-5 to input-5 loopback after the capture
start-alignment correction. On UCX IF0 and IF5 the split uses the UCX
converters: DA is 7 samples; AD is 14 at 1x/2x and 11 at 4x. On UC the split
uses the UC converters: DA is 28 samples; AD is 43.2 at 1x/2x and 38.2 at
4x. The digital remainder is split symmetrically. The live host queue is
already in `snd_pcm_delay`.

On UCX IF0 at 48 kHz with a 128-frame live host term:

```text
Latency out = 128 + 34 = 162 frames = 3.4 ms
Latency in  =  96 + 42 = 138 frames = 2.9 ms
```

UCX IF0 device values (frames):

| Rate | A | B | D |
|---|---:|---:|---:|
| 32 kHz | 29 | 37 | 66 |
| 44.1 kHz | 33 | 40 | 73 |
| 48 kHz | 34 | 42 | 76 |
| 64 kHz | 44 | 52 | 96 |
| 88.2 kHz | 52 | 59 | 111 |
| 96 kHz | 54 | 62 | 116 |
| 128 kHz | 77 | 82 | 159 |
| 176.4 kHz | 83 | 88 | 171 |
| 192 kHz | 97 | 102 | 199 |

All nine rates are measured at the four-packet default.

UC PC device values (frames):

| Rate | A | B | D |
|---|---:|---:|---:|
| 32 kHz | 52 | 67 | 119 |
| 44.1 kHz | 52 | 67 | 119 |
| 48 kHz | 52 | 67 | 119 |
| 64 kHz | 72 | 87 | 159 |
| 88.2 kHz | 72 | 87 | 159 |
| 96 kHz | 72 | 87 | 159 |
| 128 kHz | 111 | 122 | 233 |
| 176.4 kHz | 111 | 122 | 233 |
| 192 kHz | 111 | 122 | 233 |

UC AP device values (frames):

| Rate | A | B | D |
|---|---:|---:|---:|
| 32 kHz | 48 | 63 | 111 |
| 44.1 kHz | 51 | 67 | 118 |
| 48 kHz | 53 | 68 | 121 |
| 88.2 kHz | 71 | 86 | 157 |
| 96 kHz | 74 | 89 | 163 |
| 176.4 kHz | 106 | 117 | 223 |
| 192 kHz | 115 | 126 | 241 |

The UC PC 192 kHz D uses one endpoint pair's queue. The UC PC table covers
32–192 kHz; the UC AP table covers 32/44.1/48/88.2/96/176.4/192. Other rates
show `—` for `Latency in` and the horizon A for `Latency out`. A device
without a measured latency personality, such as the Babyface-classic, shows
`—` for both rows.

The UCX IF5 interrupt transport has its own values (frames):

| Rates | A | B | D |
|---|---:|---:|---:|
| 32, 44.1, 48 kHz | 33 | 41 | 74 |
| 64, 88.2, 96 kHz | 52 | 60 | 112 |
| 128, 176.4, 192 kHz | 94 | 98 | 192 |

`Latency out` uses A at every rate. `Latency in` needs a measured D for the
rate; where there is none it shows `—`. The UCX **IF5** interrupt transport has
its own values; the ISO table does not apply to it. The UC split uses the UC
converter delays; the UCX IF0/IF5 split uses the UCX converter delays; both
use a symmetric digital remainder. A firmware or device-path change needs a
new measurement.

The values are measured with the interface's own output-5 to input-5 loopback,
not an acoustic path. Treat the result as the host-side latency budget; an
acoustic measurement adds the room and monitoring path.

### Playback policy

TCS uses one playback policy: interrupt scheduling with a
period-aligned cushion of two periods. The cushion keeps the ring fed at the
fractional rates (44.1/88.2/176.4 kHz), where a smaller or misaligned cushion
drops out under load. It costs about two quanta of extra latency (about 2 ms
at the 48-frame floor) and is placed before each rate and quantum change.

The host stream sets the rate and the buffer where it supports it; TCS follows
and names the owner. The quantum is the smooth-playback control: a
larger quantum raises the cushion and the queued audio, trading latency for
margin. A host that sets the buffer wins. For the lowest latency use JACK: it
opens the device directly and fills the ring just-in-time, so the PipeWire
policy does not apply.

The startup mute window below applies in every path.

### The startup mute window

When playback starts or the sample rate changes, the driver keeps the device
outputs muted for a short window (about 50–100 ms) and unmutes once the ring
delivery is stable. This replaces the scattered crackle that a low-latency
configuration would otherwise produce at every rate switch with one clean,
brief silence. It is normal and intended: you hear one short gap at the switch,
then continuous audio. The window is bounded (256 ms) so a stalled application
cannot leave the output muted. Steady-state latency is unaffected — the window
occurs only at startup.

The driver counts these gated startups (`out_prefills`) and any that hit the
bound (`out_prefill_timeouts`) in the debugfs statistics; a clean session shows
clears with no timeouts. The `prefill` module parameter (default on) disables
the gate for comparison.

Below the latency line, **Diagnostics** lists the kernel transport error
counters. They are counted continuously whether or not this panel is open.
`in` is device-to-host (capture) and `out` is host-to-device (playback);
the host is the computer running TCS. The tooltips are deliberately
short; this section is the full reference. **reset** (tooltip "Clear counters")
clears the counted rows without changing the device or the audio graph.

The counters are grouped into three sections by **when they clear**:

- **Scheduling** — `underrun / overrun` and `errors` (device-requested
  stream restarts / output-error notice frames). Cumulative: counts since
  the driver attached or the last reset, never cleared by a stream restart.
- **This stream** — `max stall`, `usb`, `bad packets`, `feedback`. Per-run:
  clears when the audio stream restarts (see below).
- **Session** — `recover`, `gaps`, `rate mismatch`, `pointer`,
  `events dropped`. Cumulative: counts since the driver attached or the last
  reset.

**reset** clears the cumulative and per-run counted rows. It does not clear
`max stall`, which follows the running stream and shows `—` when no stream
runs.

### Max stall

`max stall` is the longest interval between two host writes to the playback
ring during the current stream, after the startup mute window. It shows `—`
while no playback stream runs.

The comparison uses the current stream's own playable cushion: the queued
frames above the period being consumed, `buffer − period`, converted to time
at the stream's rate. The row is gray while the stall fits inside that
cushion and red when it exceeds it. The cushion therefore follows the
stream's actual quantum and buffer, not an earlier setting.

Read it together with `underrun / overrun`:

- `max stall` red and `underrun / overrun` rising — the host writer was
  late, the ring ran dry, and the driver sent silence for the dry chunk.
- `max stall` large but no underrun — the ring cushion absorbed the stall; a
  larger cushion or fewer stalls would add margin.
- `max stall` small while underruns still occur — the stall is inside the
  device or USB path, not in host scheduling.

`max stall` clears when the audio stream restarts: a sample-rate change, a
buffer-size change, or a recovery. The startup mute window is excluded, so
the first value describes steady-state delivery rather than the prefill.
To measure a fresh worst case, change the buffer size and back, then play the
passage that hiccups. The value includes
the player's own write pattern, so a player that hands over very large blocks
less often can show a larger value than the audio path itself.

To measure host scheduling latency independently, run `cyclictest` under the
same load as the audio session:

```sh
sudo dnf install rt-tests
sudo cyclictest -m -S -p80 -i200 -h400 -D5m
```

The reported **max** is the worst wake-up delay in microseconds. Compare it
with the ring cushion: a max of several milliseconds explains a multi-
millisecond `max stall`. `hwlatdetect` covers hardware and firmware stalls
that `cyclictest` cannot see:

```sh
sudo hwlatdetect --duration=60
```

Load shown in a system monitor does not predict either value: a nearly idle
machine can still stall for milliseconds.

### What "this stream" means — and what it does not

The per-run counters clear when the **device audio stream** restarts, not
when you restart an application. The stream restarts on a **sample-rate
change**, a **quantum (buffer) change**, or a **recovery** after a fault.

It does **not** restart when you start or stop a player. TCS keeps the device
stream running between player sessions (the clock stays locked),
so restarting DeaDBeeF or your DAW transport does not clear these counters.
"Per stream" means per device-stream lifecycle, not per player.

This is deliberate. The per-run counters answer "is the *current
configuration* running clean?" When you change the rate or buffer size to
tune latency, the count starts fresh so you can judge the new setting
without stale errors from the old one. The cumulative counters (Scheduling
and Session) keep the history, so nothing is hidden: a fault that happened
earlier still shows there even after a stream restart clears the per-run
detail.

### Which counter to watch

- **Tuning quantum and host load:** watch `underrun / overrun` (Scheduling).
  It persists while you experiment and clears only when you press reset, so
  you can try a setting, see whether it underruns, and reset before the next
  attempt.
- **Judging a configuration change:** watch the This stream rows right after
  changing rate or buffer. A clean new setting stays at zero.
- **Diagnosing a fault:** watch the Session rows for the accumulated history
  (recoveries, gaps, rate mismatches), and the This stream rows for what the
  current stream is doing.

### Counter reference

| Section | Row | Meaning | What to do |
|---|---|---|---|
| Scheduling | underrun / overrun | The host playback ring ran dry (underrun) or the capture ring overflowed (overrun). On an underrun the driver sends silence for the dry chunk; a single late write is heard as a brief gap. At stream start and after a rate change the startup mute window (see above) holds the output muted while the host fills the ring; starvation inside that window is intended and is not counted here. If the ring stays dry for two consecutive chunks outside that window the driver stops the playback stream and the audio graph restarts it. A dry ring is never heard as stale audio. An underrun is the usual cause of a periodic tick or dropout at a small quantum. | Raise the quantum or buffer size, or reduce system load (CPU spikes, other USB traffic, interrupt storms). |
| Scheduling | errors | Device-requested stream restarts after output-error status frames / output-error notice frames that caused no restart. The device flags an output error in its status frames; a notice is counted when the driver keeps streaming, a restart when the driver stops and restarts the streams. | An occasional notice is harmless. Restarts rising while audio plays mean the device is repeatedly flagging output errors; check the clock source and rate, USB cabling and bus load. |
| This stream | max stall | The longest the host took to feed the playback ring during the current stream, after the startup mute window. It shows `—` while no stream runs. The row is red when it exceeds the current stream's playable ring cushion, `buffer − period` frames at the stream's rate; it is gray otherwise. It resets when the stream restarts. | If max stall is red, reduce the stall or increase the cushion: raise the quantum, use a local file, use the performance governor, or use real-time scheduling. If it stays gray, the ring absorbed the stall; compare with underrun / overrun to see whether it actually dropped out. |
| This stream | usb | USB packet status errors in the current stream. | Try another USB port or cable; avoid hubs; check for bandwidth contention. |
| This stream | bad packets | Short, malformed, misaligned or dropped packets in the current stream. The startup and rate-switch burst is excluded by the per-run reset. | Usually accompanies a USB link problem; see `usb` and `gaps`. |
| This stream | feedback | Clock-tracking packet detail in the current stream: a position discontinuity, a header frame-count mismatch, or feedback unavailable. The device's one-time start resync at a stream start is expected and is not counted. | Check the clock source and sample rate; a growing value indicates a device clock or USB timing fault. |
| Session | recover | The driver restarted the streaming engine after a serious fault. | Check the other rows for the cause; if it repeats, reseat the USB cable or try another port. |
| Session | gaps | Missing packets: a completion arrived late or a packet was absent. | Reduce USB bus load; try a dedicated controller or port. |
| Session | rate mismatch | The capture cadence sustainedly disagrees with the set rate (the rate write did not take effect, or the device was reprogrammed). | Check the clock source and sample rate; if it persists, reload the driver. |
| Session | pointer | The driver's buffer pointer diverged from the ALSA core pointer. | Rare; if it repeats, restart the stream or reload the driver. |
| Session | events dropped | The kernel hwdep event queue was full and the application reader fell behind, so an event was discarded. Not a USB fault. | Reduce UI or system load; harmless if occasional. |

A non-zero error row that keeps growing while audio plays means the
transport is dropping or mis-timing packets; a row that stays at a fixed
value records a past event. A few short packets at a rate change are
expected and are not counted against the new stream.


## 15. Where TCS and TotalControl keep their data

- TCS-state per unit: `state/state-<unit-key>.tcstate` in the data
  directory; owned by TCS, saved automatically and restored on the next
  start.
- TCS settings: `tcs-settings.json` in the `~/.config/totalcontrol/`
  directory. It holds the selected unit, the Remote listener, OSC, MIDI, the
  audio engine, the OVR full-scale sample count and the per-unit startup
  policy.
- Tray config: `tray.json` in the same directory. It holds autostart,
  keep-in-tray, the show-GUI choice and the last requested unit.
- GUI config per unit: `gui/current-<unit-key>.tcgui` in the data directory;
  owned by the TotalControl GUI, saved automatically and restored on the next
  start. It holds presentation state and, on a remote or standalone GUI,
  that GUI's own-host controller settings. The file carries a format
  version, so older files are migrated on load and a file from a newer
  version is refused instead of misread.
- Explicit scenes: `.tcscene` files in the folder you choose when saving.
  There is no combined workspace file.
- Channel strip layout: `gui-layout.json` in the same directory. It holds the
  global and per-interface presentation and is optional.
- Snapshots, layout slots, groups and labels: inside TCS-state, not in
  separate files.

TCS pushes the current mix to a GUI when the GUI connects. The GUI config does
not contain a copy of the mix and does not name a stored TCS-state.

`gui-layout.json` is optional and applies to every view. It
changes the appearance of the strips — their dimensions, text and control
sizes, colours, and which supported controls each channel type shows. Its
`plot_style` section styles the graphical areas of every slideout graph
(EQ, Dynamics and future plots) alike: background, grid and reference
colours, line widths, label size and colour, and how far a switched-off
section's curve desaturates. Its `slideouts` section also holds
`knob_truncated`: with it on (the default), knobs inside slideout
panels draw only the part of the disc under their arc — the bottom
segment is cut away, the panel's plot grows by the saved height —
while strip knobs keep the full disc. The
file has a global default and may have a section for an individual interface
model. The interface capabilities always decide which controls exist: a UC
never shows EQ, Dynamics or the FX fader even if a layout section mentions
them. Without the file the built-in layout is used. It is read once at
startup, so restart TotalControl after editing it. An invalid file is ignored
and the built-in layout is used; start TotalControl from a terminal to see the
reason. The file never changes mixer state, routing or what a control does.

Create a starting document with the layout preview:

```sh
cd ui/totalcontrol
cargo run -p totalcontrol-gui --bin channel-preview -- \
    --example ~/.config/totalcontrol/gui-layout.json
```

The `geometry` section of the file holds the strip dimensions. The
shipped values at zoom 1 are:

| Field | Value | Meaning |
|---|---:|---|
| `strip_w` | 90 | Strip width |
| `strip_h` | 360 | Strip height |
| `strip_gap` | 5 | Gap between neighbouring strips in a row |
| `content_x` | 6 | Left inset of the content box |
| `content_w` | 78 | Content box width |
| `button_w` | 38 | Width of one mute/solo button and of each readout |
| `button_gap` | 2 | Gap between the two buttons and between the two readouts |
| `pan_x` / `pan_w` | 12 / 54 | Pan knob left edge and width |
| `db_x` / `db_w` | 20 / 38 | dB readout left edge and width |
| `vu_x` / `vu_w` | 0 / 13 | VU meter left edge and width |
| `track_x` / `track_w` | 26 / 26 | Fader track left edge and width |
| `fader_canvas_w` | 55 | Width of the fader canvas |
| `tab_x` / `tab_w` | 56 / 20 | Tab column left edge and glyph width |
| `fx_w` | 16.12 | FX fader width |
| `collapse_x` / `collapse_w` | 59 / 19 | Collapse button left edge and glyph width |

Left edges are measured from the content box. Three relationships must
hold, or the file is rejected and the built-in layout is used:

- `strip_w = content_w + 2 × content_x` (90 = 78 + 12).
- `content_w = 2 × button_w + button_gap` (78 = 38 + 2 + 38).
- The pan knob, the dB readout and the fader track are centred on the
  content box: `pan_x = (content_w − pan_w) / 2`, and likewise for
  `db_x` and `track_x`.

So the strip cannot be made narrower while the buttons and the content
inset stay as they are. The minimum strip width follows from the button
pair and the inset. Change `button_w`, `content_x`, or the tab and
collapse positions instead, keeping every relationship above.

## 16. Running in the background

With a system tray, closing the window keeps TotalControl running: the
front-panel DIM button and the restore of your mix after a replug are TCS's
job while it runs. Controllers on the unit's own MIDI ports, controllers
plugged into the TotalControl computer, and OSC also keep working while no
window is open. The tray icon toggles the window; its menu
has dim, recall mix 1–8, settings and quit. `totalcontrol --minimized` starts
hidden. Settings can start TotalControl with your session, hidden in the tray;
a normal launch opens the window. Without a tray, closing the window quits;
one TotalControl runs per session, and a second launch tops up the first.

See [`ui/totalcontrol/docs/guide.md`](../ui/totalcontrol/docs/guide.md) for the Linux
audio stack, building from source and project status.

## 17. Device settings at startup

At connect TCS compares the unit's stored state with TCS-state. If they differ
the unit is not advertised yet. The GUI first syncs to the TCS-state.
It then presents two dialogs in sequence. The dialogs list the differences
and offer:

- **Use TotalControl settings (default)** — write TCS-state to the unit.
- **Use device settings** — adopt the unit's values in TCS-state and keep
  them on the unit.
- **Always use TotalControl settings and do not ask again** — write TCS-state
  and stop asking on this unit.

Enter activates the default answer, the TotalControl settings.
Pressing Escape to dismiss the dialog leaves the same answer.
An always choice is stored per unit in TCS settings, so neither dialog
appears again. Change it back any time in the startup
settings. The choice is answered in the mixer window, on this computer or
another one; the tray only shows the **Startup mismatch** status. TotalMix
Remote never displays this card. The first visible mixer window presents
the dialogs. A minimized or hidden window waits. The presenting window
comes to the front. Behind the dialog the mixer shows your saved mix.
While the chosen state is written the dialogs are disabled.

On the UCX TCS captures the pre-connect state before any write and compares
it with TCS-state. It establishes the unit's pair-link state first, then
compares a linked pair as one control: only the member the unit serves is
listed, so one pair-wide difference produces one line. A reference group is
also one line: inputs 5–8 are one item, the three line-output pairs are one
item, and the Phones pair is one item. The comparison covers
the channel and FX settings: preamp gain, 48 V, Level, Inst, AutoSet, input
mute, FX send, phase and M/S; input EQ/low cut and dynamics;
output volume, balance, mute, FX return, phase, EQ and dynamics.
The input and output pair links and the reverb and echo blocks take the
unit's values silently; they are not listed as differences.
Control Room monitor state is not a difference either.
The stored input-mix
sends are compared from the same dump as a second group of mixer differences.
The comparison covers the hardware-input sends; software-playback sends and
the output fader are not part of it. A send that differs only within the
comparison tolerance — 0.07 dB in level or 0.007 in pan — is not listed.
A send at or below −65 dB is off and is not listed.

The dump does not include the options word (clock source, optical format,
SPDIF professional, word-clock rate and termination, EQ + D for record),
channel names, trims, loopback or the software-playback sends. TCS reads the
options word from the unit with a separate request and keeps the live value;
channel names, trims, loopback and the playback sends stay with TCS-state. On
the UCX the `48 V`, Inst, Level and reference settings are in the dump and are
compared.

TCS writes the options word and the UC reference levels; the kernel driver
does not write device settings. The values therefore survive a driver reload
or a USB reset. The unit's stored settings remain the source, and TCS
re-applies them after the driver connects.

If a decoded difference remains after the chosen state is written, TCS serves
the unit and shows the remaining fields as a synchronization warning on the
tray. It does not claim a silent sync. A field that differs only by the
device's rounding to its 0.1 dB step is not a remaining difference.

The UC has no mixer readback, so the mixer itself is never compared. The
device settings the unit stores (input switches and reference levels) are
compared: if they differ from the saved TCS-state, the same startup dialog
appears for that group, with the same choices. Gain and output-level moves
made at the front panel while TotalControl was closed are taken over.

## 18. The UCX front knob

The UCX has one rotary encoder with push and a two-digit LED display. A green
LED shows CHANNEL or LEVEL mode. Pushing toggles between the modes; pushing
repeatedly jumps to `PH` for the phones volume.

### Channel selection

In CHANNEL mode, turning the encoder cycles through:

| Display | Channel |
|---|---|
| `i1`–`i4` | inputs 1–4 |
| `L1`, `L3`, `L5` | line output pairs 1/2, 3/4 and 5/6 |
| `PH` | phones / line output 7/8 |
| `SP` | SPDIF output |
| `A1`, `A3`, `A5`, `A7` | ADAT output pairs 1/2 … 7/8 |
| `SU` | setup |

Press the encoder to show the selected channel's value. Turning then changes
that value.

### Input gain and reference

Inputs 1/2 use the microphone range: 0 dB, then +10 to +65 dB in 1 dB
steps, with 48 V. Inputs 3/4 are the front instrument inputs with their own
preamp: 0–12 dB in 0.5 dB steps and the Level switch on the UCX; 0–18 dB in
0.5 dB steps with PAD and INST on the UC. They are not line inputs. Inputs
5–8 are the line inputs and have no variable gain; their reference is
−10 dBV, +4 dBu or Lo Gain, which places 0 dBFS at +2 dBV, +13 dBu or
+19 dBu. The line and phones outputs use −10 dBV, +4 dBu or Hi Gain.

The input meter is post-gain. The device's SIG LED is −65 dBFS and the
CLIP LED is −2 dBFS; both follow the same post-gain signal as the meter.

A long press on an input enters pair-adjust mode. The left digit gets a dot
and the encoder moves **both** channels of the pair, whether or not the pair
is linked. For example, a gain of 26 dB shows `2.6` while both channels move,
then returns to `26`.

The device has a fixed link view: inputs `i1`–`i4` are individual, and the
outputs appear only as pairs `L1`/`L3`/`L5` and `A1`/`A3`/`A5`/`A7`. The front
knob cannot link or unlink a pair; the link state is TCS-state.

A linked input pair always shows both gains in the TotalControl Gain knob:
the left gain above, the right gain below, even when they are equal. The knob
position, tick and orange arc follow the higher gain. Turning the knob moves
both preamps by the same step while the higher gain has range left. The whole
knob stops when the higher gain reaches a range limit. The wheel over the top
number moves only the left preamp; over the bottom number it moves only the
right one. The lower preamp can therefore still be moved when the higher one
is at a limit. Double-click resets both gains to the minimum. This mirrors the
device's pair-adjust mode, which moves both channels whether or not they are
linked. An unlinked input shows one value and moves only that channel.

### Output level

Output levels use 1 dB steps. The range is +6 dB down to −64 dB, then mute.
A dot after the second digit marks a negative value; `0` to `+6 dB` has no
dot.

A long press on an output enters panorama mode:

| Display | Meaning |
|---|---|
| `CE` | centre |
| `L.1` / `r.1` | full left / full right |
| intermediate | balance position |

The balance range is −100 to +100 in steps of 5. The display returns to the
output fader after about one second without a change. TCS follows the balance
change and the GUI shows the same position on the output's balance knob.

### Dots

| Dot | Meaning |
|---|---|
| left digit | the encoder is adjusting both channels of the pair |
| right digit on `i3`/`i4` | half-dB step (`11.` = 11.5 dB); always present for a half-dB value, absent for a whole-dB value |
| right digit on an output level | negative value, shown only below 0 dB |

The left dot is not a decimal point. `2.6` on an input means 26 dB with both
channels moving, not 2.6 dB. The right dot is never shown for `i1`/`i2`
because their step is 1 dB. It is not a link marker.

### Setups

`SU` selects a stored setup:

| Display | Meaning |
|---|---|
| `1`–`6` | stored mixer setups |
| `FA` | factory preset / Total Reset |
| `Ad` | 8-channel AD/DA converter mode, only when disconnected from USB |
| `CC` | Class Compliant mode, only when disconnected from USB |

The press that enters the `SU` menu is short. The final press that loads the
selected entry must be held for about one second; a short press does not load
it. `i.o.` means loaded and `n.o.` means an empty slot. Loading a setup while
connected changes only the front-panel parameters — input gains and output
volumes — not the routing. `CC` activates after a power cycle.

The six slots are written from the host application, **Options → Store current State
into Device → Setup 1–6**. The host does not upload a mix; the unit snapshots
its current internal state, including routing, EQ, FX, references and options.
TCS leaves the six device slots untouched. Its own **Mix 1–8** snapshots are
TCS-state, not the unit's setups.

If the unit reports an error at power-up and every user slot still shows
`n.o.` after the host application has stored it, the unit's setup memory has not passed
its self-test. `FA` may still load because it comes from the firmware. In that
case the six device slots are unavailable; keep using host mixes and Mix 1–8
and have the unit serviced.

## Appendix A — Device modes

TCS needs the normal vendor mode of the interface. In that mode the kernel
driver exposes the PCM device and the hwdep mixer node.

In class-compliant mode the stock `snd-usb-audio` driver carries audio, but the
vendor mixer is not available. TCS cannot control the mixer in that mode.
Select the normal mode on the unit before starting TCS. On the
UCX, switch to class-compliant mode only while the unit is disconnected from
USB; power-cycle it after the change before reconnecting.

Only one application may own the mixer at a time. Close other mixer
applications before starting TCS.

## Appendix B — PipeWire

TCS uses the ALSA PCM exposed by the kernel driver. PipeWire sees it
as a normal card. Use the Pro Audio profile when the device should expose all
channels to a DAW.

The buffer-size picker in TCS sets the graph quantum. The driver adds
its own USB queue and device lead; the latency display explains the result.

The installer's WirePlumber rule runs the device in interrupt (IRQ)
scheduling with the 18-channel Pro Audio profile (`api.alsa.disable-tsched =
true`). PipeWire wakes the audio thread on the device's period interrupts,
and the driver's fill lock holds the playback ring at a small, deterministic
level (about 1.7 URBs, ≈1.7 ms) with no server level loop on the device
stream. The device clock is the master and the host follows it; reliability at
this small fill costs no extra latency margin. The driver's startup prefill gate mutes
the outputs from trigger until delivery is stable, so the smallest fill
starts clean (see [section 14](#14-latency)).

Timer scheduling is retained as an internal fallback for diagnosis; it is not
a user setting. It wakes PipeWire on its own timer, lets a delay-locked loop
hold the queued level, and needs a rate-scaled `api.alsa.start-delay` of about
three URBs. Interrupt scheduling is the shipped policy.

At every rate, use at least two graph cycles of quantum for pitch work:
96 frames at 48 kHz, 192 at 96 kHz, 384 at 192 kHz. One 1 ms cycle (48, 96,
192 frames) is the zero-slack corner of the PipeWire duplex wake: under
varispeed it can miss cycles — from occasional dropouts to complete silence —
and collapses at 192 kHz. One further cycle of slack removes the penalty.
The picker offers only values from that pitch-safe minimum upward. The driver
period floor is lower (16 at 1x, 32 at 2x, 64 at 4x) and remains valid for the
driver and for JACK or a direct-ALSA owner; TCS does not offer it as a
PipeWire default on a pitch-capable unit. For the lowest quantum without
pitch, use the JACK or direct-ALSA path.

The unit is the clock master: its converters run on the device's own clock
(SteadyClock) and the host mirrors the stream rate to it. The computer's
clock only paces delivery, and the buffer absorbs the small difference.

For the smallest quanta, keep the host quiet. The audio thread runs at
real-time priority and is not displaced by ordinary CPU load. Deep processor
idle states, interrupts, virtual machines and file indexers (for example KDE
Baloo) scanning the disk can still delay its wake-ups; the setup section's
"Low-latency host tuning" lists the measured measures. Keep the device on its
own USB controller where possible, and avoid heavy disk IO during a session.

The WirePlumber rule in
[`ui/totalcontrol/tools/alsa/wireplumber-uc.conf`](../ui/totalcontrol/tools/alsa/wireplumber-uc.conf)
selects polled scheduling and the 18-channel Pro Audio profile.

### Surround playback

The Pro Audio profile is the right choice for a DAW, but its 18 playback
channels are presented as `AUX0…AUX17`.  Desktop players that send a surround
stream cannot map those speaker positions onto AUX channels, so PipeWire
keeps only the front pair.

For surround media, open `Options → Audio Config` and, under **AUDIO ENGINE**,
enable `Virtual 5.1 output`. The sink exists while TCS runs and
follows the selected Fireface/MR18 device:

- `TotalControl Surround 5.1` → SW playback 1/2 FL/FR, 3/4 C/LFE, 5/6 SL/SR

The factory scenes in section 13 use this same order. The 4.0 factory
layout is a downmix of this sink; it does not create another sink.

Select the matching sink in KDE or in the player.  An already-playing stream
keeps its old device; stop and restart it, or move it to the new sink.  The
bridge is host-side: TCS still sees the audio on the SW playback
channels and can route it like any other playback source.

## Appendix C — MIDI and OSC setup

Remote control has its own pages: `Options > MIDI` and `Options > OSC`.
Both surfaces work on every supported device and
personality — they drive the same mixer model as the GUI; the device only
supplies the writes.

**What to expect from the settings pages.** Changes apply as you make
them, and the page stays open so you can see or hear the effect while you
adjust — handy for trying a controller port or a monitoring level live.
There is no `OK` or `Apply` to remember and no `Cancel`: everything you
changed is already saved. `Escape`, the window's close control or a second
press of the settings door closes the settings window. A section that is
switched off is grayed out; only its `Enable MIDI`
or `Enable OSC` switch stays active until you turn it on. Scrolling over a
closed listbox changes its option without opening it.

### MIDI — control surfaces and remotes

TCS runs MIDI controllers through one generic engine. A controller
is described by a definition file; Mackie Control is the first shipped
definition, so any Mackie Control compatible surface works (Mackie Control,
Behringer BCF2000 in "MC C" mode, X-Touch, and many others).

1. Connect the controller. A DIN surface goes into the unit's MIDI breakout
   ports. A USB surface connects to a computer directly. A surface on the
   unit's own ports runs in TotalControl itself and keeps working while no
   window is open. A USB surface on the same computer as TotalControl also
   runs in TotalControl and keeps working with no window open. A USB surface
   on a different computer — one running the GUI against a remote
   TotalControl — runs in that GUI, so that computer needs TotalControl GUI
   running. OSC runs in TotalControl and needs no window.
2. On the MIDI page, turn on `Enable MIDI Control`. In the `Controller`
   section, pick a tab from 1 to 4: each tab is one controller's own settings
   page, and the rows below it store that controller's settings. Check
   `In Use`, then pick its port in `MIDI In` — every USB MIDI port and the
   unit's own ports are listed — and optionally a different port in
   `MIDI Out` for feedback. Changes take effect immediately. Up to four
   controllers can run at once.
3. The `Protocol` list preselects the matching definition. The
   `Protocol options` heading names the definition file in its tooltip.
   The options below belong to the selected controller. Options pack
   two per row; hovering an option with help text shows that help.
4. Move a fader: the matching channel strip moves, and its name turns
   brown while it is in the surface's 8-channel window. This also
   marks windows that TotalControl itself runs for a DIN surface.

Every entry in the `MIDI In` and `MIDI Out` lists names where it lives: a unit port or
a local USB port. You always see and edit the full list in the GUI. Where
a controller runs depends on where it is plugged in. On the TotalControl
computer it runs in TotalControl, and its settings are stored there and
shared by every window. On a remote GUI's own computer it runs in that
GUI, and its settings are stored with that window. You do not need to
think about this — the GUI is always your control surface.

With the Mackie definition, the surface controls the mix of the selected
submix. Bank and channel buttons move the window, the arrow buttons change
the row, REC selects the submix, and the control-room buttons map to Dim
(STOP), Talkback (PLAY), Mono (PAN), Speaker B (FLIP), Master Mute (EQ),
Master Solo (PLUGINS) and Recall (RECORD). F1–F8 load snapshots; a
snapshot key lights while the mixer still matches that snapshot, and
stops lighting once the mixer is edited. The VPOTs
set pan; pressing one centers it. The full mapping is in
[`spec/midi-controllers/MACKIE_MIDI.md`](spec/midi-controllers/MACKIE_MIDI.md).

Mackie options: `Full Mackie protocol` (off leaves only the simple CC
commands below), `Submix linked`, `Full LCD support`, `Send user defined
names`, `Map Stereo to 2 Mono Channels`, `Submix Selection in
Input/Playback Row`, `Disable MIDI in background`, `Send level messages`
and `Peak hold`. Leave `MIDI Out` on `None` when no feedback is needed;
the controller still works, but its channel block is not marked as the
remote target.
`Show MIDI debug log` opens the MIDI traffic in its own floating window,
which you can move outside the mixer window; it carries `Clear` and
`Copy`, and closing it with the window's close unchecks the box.

The RME ARC USB is supported as a remote. Plug it in; it is enabled on
the `ARC USB Settings` tab of `Options > ARC`, not in the
`MIDI In`/`MIDI Out` lists of the MIDI page.
Its 15 keys
and the footswitch trigger Control Room actions, the encoder adjusts the
volume of its target (Main Out or a phones mix), and the key LEDs follow
the mixer state. The `Key assignment` table reassigns every key; the
encoder target, step and talkback mode are options of the ARC definition.

The original ARC (the round remote with the 9-pin Mini-DIN plug, for the
REMOTE jack on UCX, UFX, 802 and MADIface XT) is also supported. Its
encoder turns the active Main volume, Prog switches Speaker B, A is
Talkback (momentary while held), B is Mono, C mutes Main Out, D and E
select the Phones 1 and Phones 2 cue targets, and F switches External
Input. A unit whose own USB socket takes an ARC USB forwards it the
same way while TotalControl is connected. An ARC USB plugged into a
host USB port follows the `ARC USB Settings` assignments too,
including its usage setting. The `F4` to `F8` rows of the device bank
name the host keyboard's function keys. With the TotalControl
window focused, pressing `F4` to `F8` executes the row's
assignment. A Snapshot assignment recalls that snapshot.
Holding the key repeats the press.

`Options > ARC` opens the ARC tab in the
settings window. The tab carries its own second row of tabs directly under
the settings window's tab row: `ARC and Function Keys` for
the keys arriving through the served unit, and `ARC USB Settings` for an
ARC USB. The `ARC USB Settings` tab carries `Enable ARC` and the
`Device key` field at its top. Each key row picks a command and a mode. Beside the
`Default Encoder Function` listbox, `All Off` clears the ARC USB rows and
`Default` restores them; on the first tab, `Default` restores the Remote
Controller rows and the encoder function. `SAVE` and `LOAD` in the
Import/Export section save all assignments to a JSON file and load them
back. Changes apply as they are made. Stored assignments for Global
Mute Enable, Link Main AB, Mute FX, Reverb Enable, Echo Enable, Cue
Main Out, Mute Phones 1–4 and the phantom and instrument switches
execute under their assigned mode. Mute, solo and fader group
assignments do not act from the key; turn groups on and off with the
Groups controls instead. Assignments are stored per
served unit. On some models a first-time unit starts with the Prog and
A–F rows set to no function. On the current generation of one model
family those rows start in Toggle mode instead. Stored assignments are
never rewritten by a seed rule. The command lists contain only the commands the served unit
supports. `SysEx only` keeps the ARC session in packed SysEx mode: the
session never falls back to the note format. Use it with a unit whose
firmware is set to communicate only via SysEx.

The `Usage of PC connected ARC USB` listbox decides when the PC-connected
ARC USB is read: `Always` (read it all the time), `Ignore PC connected ARC
USB` (never read it), or `Disable when device is offline` (read it only
while the unit is online). TotalControl serves one unit, so there is no
multi-device sharing to choose — `Always` simply means the ARC is active.
The setting is stored with the controller: in TotalControl for an ARC on
the TotalControl computer, with the window for an ARC on a remote GUI's
own computer.

The mode picks what a key press does. `Toggle` switches the command on
each press. `Enable` switches it on, and `Disable` switches it off.
`Push` is momentary: the command is on while the key is held.
`Push-Or` is momentary across keys: if several keys carry the same
command, the command stays on while any of them is held. `Push-Off`
and `Push-off on-or` are the inverted forms: the command starts from
its on value and switches off while a key is held — `Push-off on-or`
keeps it off while any of its keys is held. `Load` (function keys)
loads the snapshot on each press. Cue, mute-phones, snapshot and
layout commands use Toggle or Load only. Volume commands offer
Encoder and Push Enc. only.

**Channel Layout.** `Options > Channel Layout` lists every channel on the
Inputs, Playbacks and Outputs tabs. The checkboxes on the right decide
where a selected channel is visible: in the Mixer and Matrix, or for each
of the MIDI and OSC controllers 1 to 4. The controller checkboxes take
effect once a controller runs in that slot: unticking a channel for slot
1 removes it from that controller's surface only, in every window and
in TotalControl itself. The visibility choices are stored with the
served unit's state by TotalControl and shared by every connected
window; a window without TotalControl keeps its own. For a linked
stereo pair the checkboxes name the pair on its left channel. A hidden
channel keeps working — its routing and processing stay active — but
its strip collapses and it leaves the remote's channel list, and a
Mackie surface skips it inside its 8-channel blocks. The `Color (Name Field)` listbox
colours the selected channel's strip: white (the default), grey, orange,
red, blue, green, yellow or pink. The strip renders in its colour end to
end — the card takes the colour as its background. The channel name
keeps its own colour always: an assigned colour never colours the
name. That colour belongs to the window you set it in. Close keeps
the edits, and Escape closes the dialog keeping them too.
The brown name field is different: it marks the channels a Mackie surface
currently controls, and it follows the surface's window as you bank
through the channels.

Without a Mackie surface, any MIDI controller can use the simple commands
on the unit's ports: CC 7 on channel 1 sets the Main Out volume; CC 9 sets
input gain; CC 102–117 on channels 1–12 set the faders of the three rows;
CC 102/103 on channel 13 switch Trim Gains; CC 104+2n on channel 13 selects
a submix. The complete table is in the Mackie controller spec §9.

**Adding your own controller.** A definition file is JSON. Copy a shipped
file from `/usr/share/totalcontrol/midi-controllers/` (or
`/usr/local/share/totalcontrol/midi-controllers/`) into
`~/.local/share/totalcontrol/midi-controllers/`, edit the controls, feedback
and options, and restart TCS; a file of the same name overrides the
shipped one, a new name adds a protocol. The format is specified in
[`spec/TOTALCONTROL-CONTROLLER-SPEC.md`](spec/TOTALCONTROL-CONTROLLER-SPEC.md).
A tested definition can be contributed back as a pull request.

**Loopback warning.** Do not wire the controller's MIDI output back into its
input. TotalControl sends a detection note every 500 ms; if it hears it
back, it disables that controller until you re-enable it. A surface whose
faders snap back by themselves is usually in such a loop.

**Stand-alone MIDI control.** The unit can execute a Mackie surface at
its DIN ports itself, with no computer interpreting the MIDI: the
surface then controls the mixer even with no host software running.
TotalControl controls this mode with the `Standalone MIDI` switch on
the MIDI settings page. The switch is editable on the Fireface UCX
and Fireface 802 and grayed out on units without a decoded gate
word. The setting is stored on the unit itself, so it survives
power-off and TotalControl reads it back when it connects. With the
switch on, the firmware interprets
the Mackie subset — channel faders and V-Pots 1–8 (pressing a V-Pot
centers pan), channel/bank/row moves, STOP = Dim, EQ = master mute,
mute/select/rec per channel, F1–F6 = Setup 1–6 — and the channel-1
notes Dim (`0x5D`) and Setup 1–6 (`0x36`–`0x3B`), always in View
Submix mode, and it sends LED/display feedback to the surface.
Talkback, Mono, Solo, relative fader ganging and monitor switching
are not available in this mode. Leave the switch off when you do not
need it: with it on, the unit reacts to MIDI notes after power-on and
sends notes itself. The switch does not stop the echo between the
unit's DIN ports and this computer: with MIDI enabled, DIN traffic
always reaches the host and host writes always reach DIN, per the
port selection, whether or not the firmware executes the surface.
With the switch on, the firmware executes the surface, so do not
also configure the same DIN port as a TotalControl controller — one
fader move would then act twice.

### OSC

OSC is opt-in and runs in TotalControl itself, so it works with no window
open and every window shares one OSC configuration. In the OSC part, turn
on `Enable` and choose `OSC 1.96` or `Global`. The input port (default
7001), output port (default 9001) and the `Remote IP` apply as
soon as their content is valid and are saved with the other TotalControl
settings. The line above the ports shows the TotalControl computer's IP
address and host name — the address to point the controller at. Disabling
the switch stops the surface immediately.

While the remote controller IP is 127.0.0.1 the socket stays on loopback.
Set it to the controller's address (for example an iPad on the LAN) and
the socket binds on all interfaces so the controller can reach the
TotalControl computer. Allow the ports through the firewall. Do not run
two controllers on the same feedback port.

`Show OSC debug log` below the enable switch opens the OSC traffic in its
own floating window; it is greyed out until OSC is enabled. The window stays
open when OSC is switched off; close it from its header or its window
close, which unchecks the box.

`RME 1.96` is the banked RME 1.96 address space. The older 1.90
classic surface is not supported. `RME Global` is the absolute-channel RME
2.1+ surface: channels are addressed by their 0-based position and continuous
values use native units instead of the RME 1.96 normalized scale. The selected
mode is saved with the other settings. Global feedback sends each
strip field only on channels that carry the field. On the classic surface,
page 4 carries the Room EQ controls (enable, delay, band type, gain,
frequency and Q, and volume correction) for the selected output, with the
left/right channel selection deciding which side is shown and edited.

The command line remains a development override:

```sh
totalcontrol --osc
```

| Option | Default | Meaning |
|---|---:|---|
| `--osc-mode` | classic | `classic` (OSC 1.96) or `global` protocol |
| `--osc-port` | 7001 | UDP port TotalControl listens on |
| `--osc-send-port` | 9001 | UDP port for feedback |
| `--osc-host` | 127.0.0.1 | Feedback destination |

Configure the controller to send to the receive port and receive feedback on
the send port. Both address spaces are defined in
[`spec/TOTALCONTROL-OSC-SPEC.md`](spec/TOTALCONTROL-OSC-SPEC.md); Global OSC is
§13 of that document.

## Appendix D — Command-line options

| Option | Effect |
|---|---|
| `--osc` | Enable the OSC control surface |
| `--osc-mode classic|global` | Select OSC 1.96 or Global |
| `--view quick|mixer|matrix` | Start on a view |
| `--fullscreen` | Start fullscreen |
| `--minimized` | Start hidden in the tray |
| `--select-out <n>` | Initial submix |
| `--control-only` | Do not open the capture PCM |

Simulation is the mock unit served by TCS. Select it in the device picker.
Or start TCS with a simulation model directly:
`totalcontrol-server --core mock --model madiface_xt`.
The model is the profile slug (`ucx`, `madiface_xt`, `digiface_avb`, and so
on). No device is contacted.
TCS serves it until you select a present device instead. Capture tools are
documented in `DEVELOPMENT-TOOLS.md` and are not supported installation
options.
