#!/bin/bash
# Takes the pictures that the README shows, on a real Mac, with the project in
# packaging/pictures as the example. They are in dist/pictures afterwards: one
# window each, with the shadow that the system gives it.
#
#   CI=1 packaging/macos/pictures.sh dist/OpenPad-0.1.0.dmg
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
# shellcheck source=packaging/macos/hands.sh
. packaging/macos/hands.sh
app=/Applications/OpenPad++.app
openpad=$app/Contents/MacOS/openpad
project=$HOME/Projects/tideline

theme() { # light or dark, and its name
	if [ "$1" = dark ]; then looks true; else looks false; fi
	printf 'blink-caret = false\n%s-theme = "%s"\n' "$1" "$2" >"$home/settings.toml"
	sleep 1.5
}
shot() { # name
	# The mouse is where it changes nothing.
	"$hands" move 20 880
	sleep 1
	screencapture -x -l "$(window | cut -d ' ' -f 1)" "$pictures/$1.png"
}
run() { # a command, by its name
	keys cmd+shift+p
	typed "$1"
	sleep 0.5
	keys return
	sleep 0.5
}

step "Getting ready"
volume=$(hdiutil attach "$image" -noautoopen | sed -n 's|.*\(/Volumes/.*\)|\1|p')
rm -rf "$app"
cp -R "$volume/OpenPad++.app" /Applications/
hdiutil detach "$volume" -quiet
defaults write com.apple.dock autohide -bool true
killall Dock
defaults write -g AppleShowScrollBars WhenScrolling
mkdir -p "$home" "${project%/*}"
cp -R packaging/pictures/tideline "${project%/*}"
theme light Paper
open "$app"
check "a window opens" soon 20 has_window
place 130 60 1180 760

step "The editor, in every theme"
"$openpad" "$project" "$project/web/style.css" "$project/README.md"
sleep 1
"$openpad" "$project/src/tide.rs:44:29"
sleep 1
keys cmd+d
check "the same text is there eight times more" soon 5 hears "5 characters selected"
for theme in "light Paper" "light Legal Pad" "light Steno" "dark Ink" "dark Graphite" "dark Blueprint"; do
	theme "${theme%% *}" "${theme#* }"
	shot "$(echo "${theme#* }" | tr 'A-Z ' 'a-z-')"
done

step "Finding things"
theme light Paper
keys cmd+shift+p
typed sort
check "the palette" soon 5 hears "Sort Selected Texts"
shot palette
keys escape escape
"$openpad" "$project/logs/server.log:1:50"
sleep 1
keys cmd+shift+l ctrl+1
"$openpad" "$project/logs/server.log:2:50"
sleep 1
keys cmd+shift+l ctrl+2 cmd+up cmd+alt+l
typed "WARN|ERROR"
for switch in "Match Case" "Regular Expression"; do "$hands" use "$(openpad_id)" "$switch"; done
check "the lines are filtered" soon 5 hears "1 of 66"
shot filter
keys escape escape cmd+w

step "Two texts"
theme dark Ink
"$openpad" "$project/src/station.rs"
sleep 1
keys "cmd+\\"
"$openpad" "$project/src/tide.rs:66:14"
sleep 1
keys cmd+d
shot split
run "close split"
theme dark Graphite
"$openpad" "$project/src/tide.rs:10:1"
sleep 1
keys cmd+shift+right
typed "/// Whether the water is rising or falling."
"$openpad" "$project/src/tide.rs:20:1"
sleep 1
keys cmd+right return
typed "pub station: String,"
run "compare with saved"
check "the comparison" soon 5 hears "1 of 2"
shot compare
keys cmd+w

step "The settings"
theme light Paper
keys cmd+,
check "the settings" soon 5 "$hands" use "$(openpad_id)" "Appearance"
shot settings
keys cmd+w cmd+q

echo
echo "$problems problems"
[ "$problems" = 0 ]
