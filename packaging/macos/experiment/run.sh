#!/bin/bash
# Lets VoiceOver listen to the same keys in every kind of text.
set -uo pipefail
cd "$(dirname "$0")" || exit 1
work=$(mktemp -d)
clang -fobjc-arc -Wall -Wno-deprecated-declarations -framework Cocoa voice.m -o "$work/voice" || exit 1
clang -fobjc-arc -Wall -framework Cocoa -framework Carbon ../hands.m -o "$work/hands" || exit 1
defaults write com.apple.VoiceOver4/default SCREnableAppleScript -bool true
defaults write com.apple.VoiceOverTraining doNotShowSplashScreen -bool true
sudo sh -c 'printf a >/private/var/db/Accessibility/.VoiceOverAppleScriptEnabled'
for library in "$HOME/Library" /Library; do
	sudo sqlite3 "$library/Application Support/com.apple.TCC/TCC.db" "
		CREATE TEMP TABLE more AS SELECT * FROM access
		WHERE service = 'kTCCServiceAppleEvents' AND indirect_object_identifier = 'com.apple.systemevents';
		UPDATE more SET indirect_object_identifier = 'com.apple.VoiceOver', indirect_object_code_identity = NULL;
		INSERT OR REPLACE INTO access SELECT * FROM more;"
done
says() { osascript -e 'tell application "VoiceOver" to return content of last phrase' 2>&1 | tr '\n' '|'; }
listen() {
	for key in "$@"; do
		case $key in
		type:*) "$work/hands" type "${key#type:}" ;;
		*) "$work/hands" press "$key" ;;
		esac
		sleep 0.9
		printf '  %-12s %s\n' "$key" "$(says | cut -c1-150)"
	done
}
step() { # a program that is running
	echo "-- what can be asked"
	"$work/hands" names "$1" 2>&1 | sed 's/^/  /'
	echo "-- what it tells"
	"$work/hands" watch "$1" 6 2>&1 | sed 's/^/  /' &
	local watching=$!
	sleep 1
	for key in down right shift+right alt+right up; do
		"$work/hands" press "$key"
		sleep 0.3
	done
	"$work/hands" type x
	sleep 0.3
	"$work/hands" press delete
	wait "$watching"
}
"$work/hands" press cmd+f5
for _ in $(seq 40); do
	says >/dev/null && break
	sleep 1
done
sleep 8
printf 'first line\nsecond one\nthird here\nfourth and last\n' >"$work/notes.txt"
if [ -d /Applications/Pad.app ]; then
	echo "== Pad"
	open -a /Applications/Pad.app "$work/notes.txt"
	sleep 9
	echo "  at first     $(says)"
	listen cmd+up down right right shift+right right type:x type:y delete up alt+right cmd+right down down
	listen cmd+shift+p down down type:sort down escape
	listen f6 tab shift+f6 shift+f6 up up
	listen cmd+f type:one return return escape
	listen f6 f6 f6 f6
	listen cmd+w
	step "$(pgrep -x pad)"
	pkill -x pad
	sleep 1
fi
for kind in "$@"; do
	echo "== $kind"
	"$work/voice" "$kind" &
	app=$!
	sleep 2.2
	listen down right right shift+right
	kill "$app"
	wait "$app" 2>/dev/null
	sleep 0.3
done
exit 0
