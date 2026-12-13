# RPM spec for the TotalControl user-space application.
#
# These are convenience packages hosted as GitHub release assets, not an
# official Fedora package.  Build with packaging/fedora/build-rpms.sh.

%{!?app_version:%global app_version 0.1.0}
%{!?commit:%global commit unknown}
%global hwdep_abi 9
# Convenience package: keep the release assets to the application and kmod
# binaries, as in the existing Fedora release.
%global debug_package %{nil}

Name:           totalcontrol
Version:        %{app_version}
Release:        2%{?dist}
Summary:        TotalMix-compatible mixer for RME Fireface interfaces
License:        GPL-3.0-only
URL:            https://github.com/jspx-projects/TotalControl
VCS:            git:https://github.com/jspx-projects/TotalControl.git@%{commit}
Source0:        TotalControl-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  make
BuildRequires:  pkgconf-pkg-config
BuildRequires:  alsa-lib-devel
BuildRequires:  mesa-libGL-devel
BuildRequires:  libX11-devel
BuildRequires:  libxkbcommon-devel
BuildRequires:  wayland-devel
BuildRequires:  systemd-devel
BuildRequires:  fontconfig-devel
BuildRequires:  freetype-devel
BuildRequires:  openssl-devel
BuildRequires:  desktop-file-utils
BuildRequires:  systemd-rpm-macros
BuildRequires:  tar
BuildRequires:  gzip

Requires:       hicolor-icon-theme
Requires:       systemd-udev
Requires:       snd-fireface-uc-abi >= %{hwdep_abi}

%description
TotalControl is a Linux control surface for RME Fireface UC and UCX
interfaces in normal vendor mode.  It replaces the vendor mixer application
with direct control of routing, gains, EQ, dynamics, FX, snapshots and the
Control Room.

This package installs the GUI and TUI binaries, desktop entry and icons.
The kernel transport module is provided by the separate totalcontrol-kmod
package.

%prep
%autosetup -n TotalControl-%{version}

%build
abi=$(sed -n 's/^#define[[:space:]][[:space:]]*FF_ABI_VERSION[[:space:]][[:space:]]*\([0-9][0-9]*\).*$/\1/p' kernel/ff-uapi.h | head -n 1)
if [ "$abi" != "%{hwdep_abi}" ]; then
    echo "kernel/ff-uapi.h reports hwdep ABI '${abi:-unknown}', spec expects %{hwdep_abi}" >&2
    exit 1
fi
cd ui/totalcontrol
TOTALCONTROL_DATADIR=%{_datadir} cargo build --release --locked -p totalcontrol-gui -p totalcontrol-tui

%install
install -Dm755 ui/totalcontrol/target/release/totalcontrol-gui %{buildroot}%{_bindir}/totalcontrol-gui
install -Dm755 ui/totalcontrol/target/release/totalcontrol-tui %{buildroot}%{_bindir}/totalcontrol-tui
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol.desktop \
    %{buildroot}%{_datadir}/applications/totalcontrol.desktop
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/totalcontrol.svg
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol-128.png \
    %{buildroot}%{_datadir}/icons/hicolor/128x128/apps/totalcontrol.png
install -Dm644 ui/totalcontrol/totalcontrol-gui/assets/totalcontrol-256.png \
    %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/totalcontrol.png
install -Dm644 LICENSE %{buildroot}%{_licensedir}/totalcontrol/LICENSE
install -Dm644 README.md %{buildroot}%{_docdir}/totalcontrol/README.md
for f in data/midi-controllers/*.json; do
    install -Dm644 "$f" %{buildroot}%{_datadir}/totalcontrol/midi-controllers/"$(basename "$f")"
done
install -Dm644 packaging/pipewire/99-fireface.conf \
    %{buildroot}%{_sysconfdir}/pipewire/pipewire.conf.d/99-fireface.conf
install -Dm644 packaging/wireplumber/60-fireface.conf \
    %{buildroot}%{_sysconfdir}/wireplumber/wireplumber.conf.d/60-fireface.conf
install -Dm644 packaging/udev/70-totalcontrol-cpu-dma-latency.rules \
    %{buildroot}%{_udevrulesdir}/70-totalcontrol-cpu-dma-latency.rules

%check
desktop-file-validate ui/totalcontrol/totalcontrol-gui/assets/totalcontrol.desktop

%post
update-desktop-database &>/dev/null || :
touch --no-create %{_datadir}/icons/hicolor &>/dev/null || :
echo "TotalControl: Fireface PipeWire/WirePlumber policy installed to /etc."
echo "Restart PipeWire and WirePlumber (or log out and back in) to apply it."

%postun
update-desktop-database &>/dev/null || :
touch --no-create %{_datadir}/icons/hicolor &>/dev/null || :

%files
%{_bindir}/totalcontrol-gui
%{_bindir}/totalcontrol-tui
%{_datadir}/applications/totalcontrol.desktop
%{_datadir}/icons/hicolor/scalable/apps/totalcontrol.svg
%{_datadir}/icons/hicolor/128x128/apps/totalcontrol.png
%{_datadir}/icons/hicolor/256x256/apps/totalcontrol.png
%{_datadir}/totalcontrol/midi-controllers/*.json
%config(noreplace) %{_sysconfdir}/pipewire/pipewire.conf.d/99-fireface.conf
%config(noreplace) %{_sysconfdir}/wireplumber/wireplumber.conf.d/60-fireface.conf
%{_udevrulesdir}/70-totalcontrol-cpu-dma-latency.rules
%license %{_licensedir}/totalcontrol/LICENSE
%doc %{_docdir}/totalcontrol/README.md

%changelog
* Wed Dec 09 2026 TotalControl contributors <noreply@localhost> - 0.1.0-2
- Require the kernel module package that provides the matching hwdep ABI.

* Thu Nov 12 2026 TotalControl contributors <noreply@localhost> - 0.1.0-1
- TotalControl 0.1.0: UC front-panel input/output events and matrix cell
  encoding fixes.

* Sun Nov 08 2026 TotalControl contributors <noreply@localhost> - 0.3.1-1
- Initial Fedora convenience package.
