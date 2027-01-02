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
says() { osascript -e 'tell application "VoiceOver" to return content of last phrase' 2>&1; }
listen() {
	for key in "$@"; do
		case $key in
		type:*) "$work/hands" type "${key#type:}" ;;
		*) "$work/hands" press "$key" ;;
		esac
		sleep 0.9
		printf '  %-12s %s\n' "$key" "$(says | tr '\n' '|')"
	done
}
"$work/hands" press cmd+f5
for _ in $(seq 40); do
	says >/dev/null && break
	sleep 1
done
keys=(down right right shift+right shift+right right type:x type:y delete up)
for kind in "$@"; do
	echo "== $kind"
	"$work/voice" "$kind" &
	app=$!
	sleep 2.5
	echo "  at first     $(says | tr '\n' '|')"
	listen "${keys[@]}"
	kill "$app"
	wait "$app" 2>/dev/null
	sleep 0.5
done
echo "== TextEdit"
printf 'first line\nsecond one\nthird here\nfourth and last\n' >"$work/notes.txt"
open -a TextEdit "$work/notes.txt"
sleep 3
listen cmd+up "${keys[@]}"
