#!/bin/bash
# Installs OpenPad++ from its package on a computer with Debian or Ubuntu that nobody
# sits at, uses it like a person would, and removes it again. Leaves pictures
# of everything, and what a screen reader is told, in dist/pictures.
#
#   CI=1 packaging/linux/try.sh dist/openpad_0.1.0_amd64.deb
set -uo pipefail
if [ -z "${CI:-}" ]; then
	echo "This is for computers that nobody uses. Set CI=1 if this is one." >&2
	exit 1
fi
root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
if [ "${1:-}" != --with-a-screen ]; then
	package=$(realpath "$1")
	cd "$(dirname "$0")/../.." || exit 1
	root apt-get update >/dev/null
	root apt-get install -y --no-install-recommends "$package" mesa-vulkan-drivers \
		appstream at-spi2-core dbus desktop-file-utils gir1.2-atspi-2.0 \
		hsetroot imagemagick libglib2.0-bin python3-gi weston x11-utils xdotool \
		xfwm4 xvfb >dist/apt.log || exit 1
	exec dbus-run-session -- "$PWD/packaging/linux/try.sh" --with-a-screen
fi

cd "$(dirname "$0")/../.." || exit 1
pictures=$PWD/dist/pictures
rm -rf "$pictures"
mkdir -p "$pictures"
work=$(mktemp -d)
export HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" DISPLAY=:97
unset WAYLAND_DISPLAY
# As on a screen with a high resolution.
export GPUI_X11_SCALE_FACTOR=2
home=$XDG_CONFIG_HOME/openpad
mkdir -p "$home"
problems=0

step() { printf '\n== %s\n' "$*"; }

# Says whether something is as it should be: check "what" command…
check() {
	local what=$1
	shift
	if "$@" >"$work/said" 2>&1; then
		echo "ok      $what"
	else
		echo "NOT OK  $what"
		sed 's/^/        /' "$work/said" | head -5
		problems=$((problems + 1))
	fi
}

# Waits up to so many seconds until a command succeeds: soon 10 command…
soon() {
	local end=$(($(date +%s) + $1))
	shift
	until "$@" >"$work/tried" 2>&1; do
		if [ "$(date +%s)" -ge "$end" ]; then
			cat "$work/tried"
			return 1
		fi
		sleep 0.2
	done
}

pic() { # name [seconds to wait before]
	sleep "${2:-0.6}"
	import -window root "$pictures/$1.png"
}
keys() { for key in "$@"; do xdotool key --delay 30 "$key" && sleep 0.15; done; }
# The number of the key. By its name, xdotool holds Alt or Ctrl as well where
# keyboards have newer descriptions.
F10=76
typed() { xdotool type --delay 15 "$1"; }
window() { xdotool search --onlyvisible --class openpad | tail -1; }
has_window() { [ -n "$(window)" ]; }
has_settings() { [ -n "$(xdotool search --onlyvisible --name '^Settings$')" ]; }
told() { python3 packaging/linux/tell.py openpad; }
hears() { grep -q -F -- "$1" <<<"$(told)"; }
keyboard_in() { grep -q "^ *$1 .*focused" <<<"$(told)"; }
# The tabs in the title bar, and the same again in the sidebar.
are_tabs() {
	local names
	names=$(told | sed -n 's/^ *\(push \)\?button “Close \([^”]*\)”.*$/\2/p' | paste -sd' ')
	echo "$names"
	[ "$names" = "$* $*" ]
}
# Where the middle of the first thing with a name is on the screen.
where() {
	local X Y
	eval "$(xdotool getwindowgeometry --shell "$(window)" | grep -E '^(X|Y)=')"
	# shellcheck disable=SC1111
	told | sed -n "s/^.* “$1”.* (\([0-9]*\), \([0-9]*\), \([0-9]*\) x \([0-9]*\))$/\1 \2 \3 \4/p" |
		awk -v x="$X" -v y="$Y" 'NR == 1 { printf "%d %d", x + $1 + $3 / 2, y + $2 + $4 / 2 }'
}
drag_to() { # what, and on what
	local from to step
	read -ra from <<<"$(where "$1")"
	read -ra to <<<"$(where "$2")"
	xdotool mousemove "${from[@]}" sleep 0.2 mousedown 1
	for step in 1 2 3 4 5 6 7 8; do
		xdotool mousemove $((from[0] + (to[0] - from[0]) * step / 8)) $((from[1] + (to[1] - from[1]) * step / 8)) sleep 0.03
	done
	xdotool mouseup 1
}

step "The package"
id=io.github.lloydsato.openpad
check "the version" test "$(openpad --version)" = "OpenPad++ $(dpkg-query -W -f '${Version}' openpad)"
check "the entry for menus is valid" desktop-file-validate "/usr/share/applications/$id.desktop"
check "the entry for software centers is valid" appstreamcli validate --no-net "/usr/share/metainfo/$id.metainfo.xml"
check "it is offered for texts" bash -c "gio mime text/plain | grep -q $id"

step "The screen"
Xvfb "$DISPLAY" -noreset -screen 0 2880x1800x24 >/dev/null 2>&1 &
screen=$!
trap 'kill $screen $(jobs -p) 2>/dev/null' EXIT
soon 10 xprop -root
hsetroot -solid '#7a9aa8'
xfwm4 --compositor=on >/dev/null 2>&1 &
/usr/libexec/at-spi-bus-launcher --launch-immediately >/dev/null 2>&1 &
# An app that is there before them has no keyboard and another border.
is_managed() { xprop -root _NET_SUPPORTED | grep -q _GTK_FRAME_EXTENTS; }
check "it has a window manager" soon 20 is_managed
sleep 1
for what in IsEnabled ScreenReaderEnabled; do
	gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
		--method org.freedesktop.DBus.Properties.Set org.a11y.Status "$what" "<true>" >/dev/null
done

step "The first start"
check "the terminal is free again at once" timeout 20 script -qec openpad /dev/null
check "a window opens" soon 20 has_window
pic 10-first-start 2
told >"$pictures/10-first-start.txt"
check "the keyboard is in the text" soon 5 keyboard_in entry

step "Files"
mkdir -p "$work/notes"
cp -R docs crates/openpad-core/src/filter.rs crates/openpad-core/themes "$work/notes/"
openpad "$work/notes" "$work/notes/docs/settings.md" "$work/notes/filter.rs"
soon 10 hears "Close filter.rs"
check "they are open, in the order of asking" soon 5 are_tabs settings.md filter.rs
xdotool windowsize "$(window)" 2448 1608 windowmove "$(window)" 200 90
pic 11-files 2
told >"$pictures/11-files.txt"
drag_to settings.md filter.rs
check "tabs can be dragged" soon 5 are_tabs filter.rs settings.md
drag_to settings.md filter.rs
check "and back again" soon 5 are_tabs settings.md filter.rs
openpad "$work/notes/filter.rs"

step "The title bar"
is_maximized() { xprop -id "$(window)" _NET_WM_STATE | grep -q MAXIMIZED; }
is_free() { ! is_maximized; }
# Presses the mouse where there is nothing else, so far from the right.
in_bar() { # from the right, from the top, how often
	local X Y WIDTH
	eval "$(xdotool getwindowgeometry --shell "$(window)" | grep -E '^(X|Y|WIDTH)=')"
	xdotool mousemove $((X + WIDTH - $1)) $((Y + $2)) sleep 0.3 click --repeat "${3:-1}" --delay 60 1
}
in_bar 480 68 2
check "a double click makes the window fill the screen" soon 5 is_maximized
pic 11-maximized 1
in_bar 480 44 2
check "and another one gives it its size back" soon 5 is_free

step "Writing and saving"
keys ctrl+Home
typed "// written by hand"
keys Return
pic 12-written
keys ctrl+s
check "what was written is in the file" soon 5 grep -q "written by hand" "$work/notes/filter.rs"

step "Find, the palette, menus and settings"
keys ctrl+f
typed "text"
pic 13-find
keys Escape ctrl+shift+p
typed "sort"
pic 14-palette
check "the keyboard is in the list of commands" soon 5 keyboard_in "list item"
told >"$pictures/14-palette.txt"
keys Escape Escape $F10
check "F10 opens the menu" soon 5 keyboard_in "menu item"
pic 15-menu
keys Escape Escape ctrl+comma
check "the settings open" soon 5 has_settings
check "the keyboard is in the list of sections" soon 5 keyboard_in "page tab"
pic 16-settings 1
told >"$pictures/16-settings.txt"
keys ctrl+w

step "Scripts"
mkdir -p "$home/scripts"
printf '#!/bin/sh\n# Puts brackets around every line.\nsed "s/.*/<&>/"\n' >"$home/scripts/In Brackets.sh"
printf '#!/bin/sh\n# Takes its time.\nsleep 600\n' >"$home/scripts/Slow.sh"
chmod +x "$home/scripts/"*.sh
printf 'über\r\nzwei\r\n' >"$work/notes/lines.txt"
openpad "$work/notes/lines.txt"
soon 5 hears "Close lines.txt"
lines_are() { [ "$(od -c "$work/notes/lines.txt")" = "$(printf '%b' "$1" | od -c)" ]; }
is_stopped() { ! pgrep -f Slow.sh; }
keys ctrl+shift+p
typed "In Brackets"
keys Return
check "a script works on the text" soon 5 hears "In Brackets is done"
keys ctrl+s
check "with its letters and line endings" soon 5 lines_are '<über>\r\n<zwei>\r\n'
keys ctrl+shift+p
typed "Slow"
keys Return
check "one that takes its time says so" soon 5 hears "Stop Slow"
pic 19-script
read -ra place <<<"$(where "Stop Slow")"
xdotool mousemove "${place[@]}" sleep 0.2 click 1
check "and can be stopped" soon 5 is_stopped
keys ctrl+w

step "Themes"
n=0
for theme in "light Paper" "light Legal Pad" "light Steno" "dark Ink" "dark Graphite" "dark Blueprint"; do
	kind=${theme%% *}
	name=${theme#* }
	n=$((n + 1))
	printf 'appearance = "%s"\n%s-theme = "%s"\n' "$kind" "$kind" "$name" >"$home/settings.toml"
	pic "2$n-$(echo "$name" | tr 'A-Z ' 'a-z-')" 1.5
done

step "From the terminal"
echo "through a pipe" | openpad -
check "what is piped in" soon 5 hears "through a pipe"
echo "one" >"$work/message.txt"
openpad --wait "$work/message.txt" &
waiting=$!
check "another file opens" soon 5 hears "Close message.txt"
check "it waits" kill -0 "$waiting"
keys ctrl+w
is_over() { ! kill -0 "$waiting"; }
check "and ends with the tab" soon 5 is_over

step "Quitting and coming back"
keys ctrl+q
is_gone() { ! pgrep -x openpad; }
check "it ends at once, without a question" soon 5 is_gone
script -qec openpad /dev/null
check "it comes back" soon 20 has_window
check "with the note that is in no file" soon 5 hears "through a pipe"
pic 30-back 2
in_bar 480 68 2
soon 5 is_maximized
xdotool mousemove 2879 0
pic 31-in-the-corner 1
xdotool click 1
check "the corner of the screen closes it" soon 5 is_gone

# Most desktops of today. Here it is a window on the screen from before, so
# that the same hands can be used.
step "On Wayland"
cat >"$work/weston.ini" <<-END
	[core]
	idle-time=0
	[shell]
	background-color=0xff7a9aa8
	panel-position=none
	[output]
	name=screen0
	mode=1440x900
	scale=2
END
export XDG_RUNTIME_DIR=$work/run
mkdir -m 700 "$XDG_RUNTIME_DIR"
weston --backend=x11 --renderer=pixman --config="$work/weston.ini" \
	--socket=wayland-openpad --log="$pictures/40-weston.txt" >/dev/null 2>&1 &
is_up() { [ -S "$XDG_RUNTIME_DIR/wayland-openpad" ]; }
check "there is a screen" soon 10 is_up
sleep 1
rm "$home/session.json"
env -u DISPLAY WAYLAND_DISPLAY=wayland-openpad script -qec "openpad '$work/notes/docs/themes.md'" /dev/null
check "a window opens" soon 20 hears "Close themes.md"
sleep 1
xdotool mousemove 1440 900 click 1
keys ctrl+Home
typed "Written on Wayland. "
pic 41-wayland
keys ctrl+s
check "what was written is in the file" soon 5 grep -q "on Wayland" "$work/notes/docs/themes.md"
keys $F10
check "F10 opens the menu" soon 5 keyboard_in "menu item"
pic 42-menu-on-wayland
keys Escape ctrl+q
check "it ends" soon 5 is_gone

step "Removing it"
check "it goes" root apt-get remove -y openpad
check "and leaves nothing behind" test -z "$(ls -d /usr/bin/openpad /usr/share/doc/openpad* /usr/share/*/$id* 2>/dev/null)"
check "but the settings" test -s "$home/settings.toml"

echo
echo "$problems problems"
[ "$problems" = 0 ]
