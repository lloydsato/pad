#!/bin/bash
# Builds dist/jotnib-<version>-linux-<machine>.tar.gz, a package for Debian,
# Ubuntu and their relatives if `dpkg-dev` is there, and one for Fedora, Red Hat,
# openSUSE and theirs if `rpmbuild` is there.
#
# Needs a C compiler and some headers:
#   apt install build-essential clang cmake pkg-config libfontconfig-dev \
#     libfreetype-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
set -euo pipefail
cd "$(dirname "$0")/../.."

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
target=$(rustc -vV | sed -n 's/^host: //p')
machine=${target%%-*}
id=io.github.lloydsato.jotnib

cargo build --release --locked -p jotnib

name="jotnib-$version-linux-$machine"
root="dist/$name"
rm -rf "$root"
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/jotnib" "$root/bin/jotnib"
install -Dm644 "packaging/linux/$id.desktop" "$root/share/applications/$id.desktop"
install -Dm644 "packaging/linux/$id.metainfo.xml" "$root/share/metainfo/$id.metainfo.xml"
for size in 16 24 32 48 64 128 256 512; do
	install -Dm644 "packaging/icon/$size.png" \
		"$root/share/icons/hicolor/${size}x$size/apps/$id.png"
done
install -Dm644 packaging/icon/jotnib.svg "$root/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 LICENSE "$root/share/doc/jotnib/LICENSE"
python3 packaging/licenses.py "$root/share/doc/jotnib/Licenses.txt" "$target"
install -m755 packaging/linux/install.sh "$root/install.sh"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"

if command -v dpkg-shlibdeps >/dev/null; then
	package=dist/package
	rm -rf "$package"
	mkdir -p "$package/DEBIAN" "$package/usr"
	cp -R "$root/bin" "$root/share" "$package/usr/"
	# Where the rules of Debian want it.
	ln -s LICENSE "$package/usr/share/doc/jotnib/copyright"
	architecture=$(dpkg --print-architecture)
	# What the program is linked to, and what it looks for when it runs.
	mkdir "$package/debian"
	touch "$package/debian/control"
	linked=$(cd "$package" && dpkg-shlibdeps -O usr/bin/jotnib | sed 's/^shlibs:Depends=//')
	rm -r "$package/debian"
	cat >"$package/DEBIAN/control" <<-END
		Package: jotnib
		Version: $version
		Architecture: $architecture
		Maintainer: lloydsato <https://github.com/lloydsato/jotnib/issues>
		Installed-Size: $(du -sk "$package/usr" | cut -f1)
		Depends: $linked, libwayland-client0, libvulkan1
		Recommends: mesa-vulkan-drivers, xdg-desktop-portal
		Section: editors
		Priority: optional
		Homepage: https://github.com/lloydsato/jotnib
		Description: Fast and friendly text editor
		 Jotnib looks like a real writing pad, opens at once, stays light with very
		 large files, and never loses what you write. It has several cursors, a
		 live filter for lines, older versions of every file, comparing, macros,
		 and colors for more than 120 languages.
	END
	dpkg-deb --root-owner-group --build "$package" "dist/jotnib_${version}_$architecture.deb"
	rm -rf "$package"
fi

if command -v rpmbuild >/dev/null; then
	work=$PWD/dist/rpm
	rm -rf "$work"
	# Without the dependencies of this system, which may be another kind.
	rpmbuild -bb --quiet --nodeps --target "$machine" \
		--define "_topdir $work" \
		--define "version_of_jotnib $version" \
		--define "made $PWD/$root" \
		packaging/linux/jotnib.spec
	mv "$work/RPMS/$machine/"*.rpm dist/
	rm -rf "$work"
fi
ls -l dist
