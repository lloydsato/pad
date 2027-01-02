# shellcheck shell=bash
# What the scripts that use OpenPad++ on a Mac have in common. To be sourced in the
# folder of the project, with the disk image as the first argument.
# shellcheck disable=SC2034
if [ -z "${CI:-}" ]; then
	echo "This is for Macs that nobody uses. Set CI=1 if this is one." >&2
	exit 1
fi
image=$1
pictures=$PWD/dist/pictures
rm -rf "$pictures"
mkdir -p "$pictures"
work=$(mktemp -d)
hands=$work/hands
home="$HOME/Library/Application Support/OpenPad"
problems=0

clang -fobjc-arc -Wall -framework Cocoa -framework Carbon packaging/macos/hands.m -o "$hands" || exit 1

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

openpad_id() { pgrep -x openpad | head -1; }
pic() { # name [seconds to wait before]
	sleep "${2:-0.6}"
	screencapture -x "$pictures/$1.png"
}
keys() {
	for key in "$@"; do
		"$hands" press "$key" || problems=$((problems + 1))
	done
}
typed() { "$hands" type "$1"; }
told() { "$hands" tell "$(openpad_id)" 2>&1; }
hears() { grep -q -F -- "$1" <<<"$(told)"; }
keyboard_in() { # the role it has for the system
	local now
	now=$("$hands" focus "$(openpad_id)" 2>&1)
	echo "$now"
	[[ $now == "$1 "* ]]
}
window() { "$hands" windows "$(openpad_id)" | awk '$6 == 0' | head -1; }
has_window() { [ -n "$(window)" ]; }
place() { # x y width height
	osascript -e "tell application \"System Events\" to tell process \"openpad\"
		set position of window 1 to {$1, $2}
		set size of window 1 to {$3, $4}
	end tell"
}
looks() { # true for dark, false for light
	osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $1"
}

step "The Mac"
sw_vers
"$hands" screens
"$hands" screen 1440 900 >"$work/screen" 2>&1 &
screen=$!
trap 'kill $screen 2>/dev/null' EXIT
sleep 3
cat "$work/screen"
