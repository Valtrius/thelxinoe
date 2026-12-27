# Built by scripts/linux-package.mjs, which defines app_version, app_binary and root.
%global debug_package %{nil}
%global __strip /bin/true

Name: thelxinoe
Version: %{app_version}
Release: 1
Summary: Desktop app for a Thelxinoe media server
License: MIT
URL: https://github.com/Valtrius/thelxinoe
ExclusiveArch: x86_64
Requires: mpv >= 0.38
Requires: PackageKit
Requires: hicolor-icon-theme

%description
Plays the movies, shows, music and online videos of a self-hosted Thelxinoe server.

%install
install -Dm755 %{app_binary} %{buildroot}%{_bindir}/thelxinoe-desktop
install -Dm644 -t %{buildroot}%{_datadir}/applications %{_sourcedir}/thelxinoe-desktop.desktop
install -Dm644 -t %{buildroot}%{_metainfodir} %{_sourcedir}/app.thelxinoe.desktop.metainfo.xml
install -Dm644 -t %{buildroot}%{_sysconfdir}/yum.repos.d %{_sourcedir}/thelxinoe.repo
install -Dm644 -t %{buildroot}%{_sysconfdir}/pki/rpm-gpg %{root}/releases/RPM-GPG-KEY-thelxinoe
install -Dm644 %{root}/frontend/public/icon.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/thelxinoe-desktop.svg
install -Dm644 %{root}/frontend/public/512x512.png %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/thelxinoe-desktop.png
install -Dm644 -t %{buildroot}%{_datadir}/licenses/thelxinoe %{root}/LICENSE %{root}/THIRD_PARTY_NOTICES.md

%files
%license %{_datadir}/licenses/thelxinoe
%{_bindir}/thelxinoe-desktop
%{_datadir}/applications/thelxinoe-desktop.desktop
%{_datadir}/icons/hicolor/*/apps/thelxinoe-desktop.*
%{_metainfodir}/app.thelxinoe.desktop.metainfo.xml
%config(noreplace) %{_sysconfdir}/yum.repos.d/thelxinoe.repo
%{_sysconfdir}/pki/rpm-gpg/RPM-GPG-KEY-thelxinoe
