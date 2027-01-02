# The package for Fedora, Red Hat, openSUSE and their relatives. `build.sh` calls
# it with the version, and with the folder in which everything is already there.
Name:           jotnib
Version:        %{version_of_jotnib}
Release:        1
Summary:        Fast and friendly text editor
License:        GPL-3.0-or-later
URL:            https://github.com/lloydsato/jotnib
Packager:       lloydsato
Group:          Applications/Editors

# What it is linked to is found out by itself. This is what it looks for when it
# runs, by names that are the same everywhere.
Requires:       libwayland-client.so.0()(64bit)
Requires:       libvulkan.so.1()(64bit)
Requires:       hicolor-icon-theme
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-desktop-portal

# The program is finished. There is nothing to strip, and no source to keep.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
# Every version of rpm that is still in use can read this.
%global _binary_payload w6.xzdio

%description
Jotnib looks like a real writing pad, opens at once, stays light with very
large files, and never loses what you write. It has several cursors, a live
filter for lines, older versions of every file, comparing, macros, and colors
for more than 120 languages.

%install
mkdir -p %{buildroot}/usr
cp -R %{made}/bin %{made}/share %{buildroot}/usr/

%files
/usr/bin/jotnib
/usr/share/applications/*.desktop
/usr/share/metainfo/*.xml
/usr/share/icons/hicolor/*/apps/*
%dir /usr/share/doc/jotnib
%license /usr/share/doc/jotnib/LICENSE
%license /usr/share/doc/jotnib/Licenses.txt
