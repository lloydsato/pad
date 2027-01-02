#!/bin/sh
# Installs Jotnib for you alone, or for everyone with PREFIX=/usr/local (as root).
#
#   ./install.sh            installs
#   ./install.sh --remove   takes all of it away again. Settings and notes stay.
set -eu
cd "$(dirname "$0")"
prefix=${PREFIX:-$HOME/.local}
id=io.github.lloydsato.jotnib

find bin share -type f | while read -r file; do
	if [ "${1:-}" = --remove ]; then
		rm -f "$prefix/$file"
	else
		mkdir -p "$prefix/$(dirname "$file")"
		# A program that is running can be replaced, but not written to.
		cp "$file" "$prefix/$file.new"
		mv "$prefix/$file.new" "$prefix/$file"
	fi
done

if [ "${1:-}" = --remove ]; then
	rmdir "$prefix/share/doc/jotnib" 2>/dev/null || true
	echo "Jotnib was removed from $prefix."
else
	# Started from a menu, it is found wherever it is.
	entry="$prefix/share/applications/$id.desktop"
	sed "s|^Exec=jotnib|Exec=\"$prefix/bin/jotnib\"|" "$entry" >"$entry.new"
	mv "$entry.new" "$entry"
	echo "Jotnib was installed in $prefix."
	case ":$PATH:" in
	*":$prefix/bin:"*) ;;
	*) echo "For the command jotnib in a terminal, add $prefix/bin to your PATH." ;;
	esac
fi
if command -v update-desktop-database >/dev/null; then
	update-desktop-database -q "$prefix/share/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null && [ -f "$prefix/share/icons/hicolor/index.theme" ]; then
	gtk-update-icon-cache -qtf "$prefix/share/icons/hicolor" || true
fi
