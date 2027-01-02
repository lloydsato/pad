#!/bin/bash
# Installs Pad from its disk image and uses it like a person would, to find out
# what only a real Mac can tell. Leaves pictures of everything, and what
# VoiceOver is told, in dist/pictures.
#
#   CI=1 packaging/macos/try.sh dist/Pad-0.1.0.dmg
#
# It changes the looks of the system and replaces Pad in the folder
# Applications. It is meant for a Mac that nobody uses, as GitHub has them.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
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
home="$HOME/Library/Application Support/Pad"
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

pad_id() { pgrep -x pad | head -1; }
pic() { # name [seconds to wait before]
	sleep "${2:-0.6}"
	screencapture -x "$pictures/$1.png"
}
keys() { for key in "$@"; do "$hands" press "$key"; done; }
typed() { "$hands" type "$1"; }
told() { "$hands" tell "$(pad_id)" 2>&1; }
hears() { grep -q -F -- "$1" <<<"$(told)"; }
keyboard_in() { # the role it has for the system
	local now
	now=$("$hands" focus "$(pad_id)" 2>&1)
	echo "$now"
	[[ $now == "$1 "* ]]
}
window() { "$hands" windows "$(pad_id)" | awk '$6 == 0' | head -1; }
has_window() { [ -n "$(window)" ]; }
place() { # x y width height
	osascript -e "tell application \"System Events\" to tell process \"pad\"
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
pic 00-before

step "The disk image"
volume=$(hdiutil attach "$image" -noautoopen | sed -n 's|.*\(/Volumes/.*\)|\1|p')
echo "$volume"
open "$volume"
pic 01-image-light 3
looks true
pic 02-image-dark 2
looks false
ls -la "$volume"

step "Installing it"
rm -rf /Applications/Pad.app
cp -R "$volume/Pad.app" /Applications/
osascript -e 'tell application "Finder" to close every window'
hdiutil detach "$volume" -quiet
app=/Applications/Pad.app
check "the signature is whole" codesign --verify --strict --deep "$app"
check "it is for both kinds of Macs" lipo "$app/Contents/MacOS/pad" -verify_arch arm64 x86_64
spctl --assess --verbose "$app" 2>&1 | sed 's/^/        the system says: /'
/System/Library/CoreServices/pbs -update
open -R "$app"
pic 03-in-applications 4
osascript -e 'tell application "Finder" to close every window'

step "A copy that was downloaded"
copy="$HOME/Downloads/Pad.app"
cp -R "$app" "$copy"
xattr -w com.apple.quarantine "0081;$(printf %x "$(date +%s)");Safari;" "$copy"
open "$copy" &
pic 04-downloaded 5
"$hands" use "$(pgrep -x CoreServicesUIAgent)" Done
open "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Security"
pic 05-open-anyway 5
osascript -e 'tell application "System Settings" to quit'
check "the mark of a download can be taken away" xattr -dr com.apple.quarantine "$copy"
rm -rf "$copy"

step "The first start"
mkdir -p "$work/notes"
cp -R docs crates/pad-core/src/filter.rs crates/pad-core/themes "$work/notes/"
open "$app"
check "a window opens" soon 20 has_window
"$hands" windows "$(pad_id)"
pic 10-first-start 2
told >"$pictures/10-first-start.txt"
check "its folder is where it is said to be" test -d "$home"
check "VoiceOver knows that the keyboard is in the text" soon 5 keyboard_in AXTextArea
defaults write com.apple.dock autohide -bool true
killall Dock

step "Files from other apps"
open -a "$app" "$work/notes" "$work/notes/docs/settings.md"
check "one is open" soon 10 hears settings.md
open -a "$app" "$work/notes/filter.rs"
check "and the other" soon 10 hears "Close filter.rs"
place 120 60 1200 780
pic 11-files 2
told >"$pictures/11-files.txt"

step "The title bar"
size() { window | awk '{ print $4 " " $5 }'; }
at() { window | awk '{ print $2 " " $3 }'; }
is_now() { # what it should be, and how to find out
	echo "It is $("$2")"
	[ "$("$2")" = "$1" ]
}
is_not() { ! is_now "$@"; }
in_bar() { # does something at a place where there is nothing else
	local x y
	read -r x y <<<"$(window | awk '{ print $2 + $4 - 160, $3 + 22 }')"
	"$hands" "$1" "$x" "$y" "${@:2}"
}
usual=$(size)
in_bar click double
check "a double click makes the window larger" soon 5 is_not "$usual" size
pic 11-zoomed 1.5
in_bar click double
check "and another one gives it its size back" soon 5 is_now "$usual" size
sleep 1
place 120 60 1200 780
in_bar drag 1220 142
check "it moves the window" soon 5 is_now "180 120" at
place 120 60 1200 780

step "Writing and saving"
keys cmd+up
typed "// written by hand"
keys return
pic 12-written
keys cmd+s
check "what was written is in the file" soon 5 grep -q "written by hand" "$work/notes/filter.rs"

step "The same text everywhere, and the palette"
keys cmd+f
typed "text"
pic 13-find 1
keys escape cmd+shift+p
typed "sort"
pic 14-palette 1
check "VoiceOver knows that the keyboard is in the list of commands" soon 5 keyboard_in AXStaticText
told >"$pictures/14-palette.txt"
keys escape escape ctrl+return
check "a key opens the menu of a right click" soon 5 keyboard_in AXMenuItem
pic 15-right-click
keys escape

step "Menus"
n=0
for menu in Pad File Edit Selection Find View Go Tools Window Help; do
	check "the menu $menu" "$hands" menu "$(pad_id)" "$menu"
	pic "2$n-menu-$menu"
	keys escape
	n=$((n + 1))
done

step "Settings"
keys cmd+,
check "they open" soon 5 hears "General"
pic 30-settings 1
check "VoiceOver knows that the keyboard is in the sections" soon 5 keyboard_in AXRadioButton
told >"$pictures/30-settings.txt"
keys cmd+w

step "Themes"
n=0
for theme in "false Paper" "false Legal Pad" "false Steno" "true Ink" "true Graphite" "true Blueprint"; do
	name=${theme#* }
	n=$((n + 1))
	looks "${theme%% *}"
	printf 'light-theme = "%s"\ndark-theme = "%s"\n' "$name" "$name" >"$home/settings.toml"
	pic "4$n-$(echo "$name" | tr 'A-Z ' 'a-z-')" 1.5
done
looks false
printf '[shortcuts]\nnote-from-any-app = "ctrl-alt-n"\n' >"$home/settings.toml"

step "What works while another app is in front"
sleep 1
open -a Finder
sleep 1
keys ctrl+alt+n
typed "from anywhere"
check "the shortcut for a note" soon 5 hears "from anywhere"
pic 50-note
open -a Finder
sleep 1
"$hands" service "New Pad Note with Selection" "from a service"
check "the service for a note" soon 5 hears "from a service"
pic 51-service

step "From the terminal"
pad="$app/Contents/MacOS/pad"
"$pad" --version
check "the version" test "$("$pad" --version)" = "Pad $(defaults read "$app/Contents/Info" CFBundleShortVersionString)"
echo "through a pipe" | "$pad" -
check "what is piped in" soon 5 hears "through a pipe"
echo "one" >"$work/message.txt"
"$pad" --wait "$work/message.txt" &
waiting=$!
soon 5 hears message.txt
check "it waits" kill -0 "$waiting"
keys cmd+w
is_over() { ! kill -0 "$waiting"; }
check "and ends with the tab" soon 5 is_over
pic 52-terminal

step "What VoiceOver says"
# Scripts may only ask it after this, where the system lets itself be changed.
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
says() { osascript -e 'tell application "VoiceOver" to return content of last phrase'; }
listen() { # presses keys one after the other, and writes down what is said
	for key in "$@"; do
		case $key in
		type:*) typed "${key#type:}" ;;
		*) keys "$key" ;;
		esac
		sleep 1.2
		heard=$(says 2>&1 | tr '\n' ' ')
		printf '%-16s %s\n' "$key" "$heard" | tee -a "$pictures/70-voiceover.txt"
	done
}
said() { # whether the last thing that was heard has something in it
	echo "$heard"
	[[ $heard == *"$1"* ]]
}
printf 'first line\nsecond one\nthird\n' >"$work/notes/letters.txt"
open -a "$app" "$work/notes/letters.txt"
sleep 1
keys cmd+f5
check "it runs" soon 40 says
pic 70-voiceover 3
# It welcomes people before it listens to anything else.
sleep 8
listen cmd+up down right
check "it reads letters" said s
listen shift+right
check "it says what is selected" said "e selected"
listen right type:x
check "it says what is typed" said sexcond
listen alt+right down
listen cmd+shift+p type:sort
check "it reads the first command found" said "Sort Lines, Lines"
listen down
check "and the next one" said "Sort Selected"
listen escape f6 tab shift+f6 shift+f6 up
listen cmd+f type:third return escape
listen f6 f6 f6
listen cmd+, down down tab tab tab space space cmd+w
keys cmd+f5

step "Quitting and coming back"
keys cmd+q
is_gone() { [ -z "$(pad_id)" ]; }
check "it ends at once, without a question" soon 5 is_gone
open "$app"
check "it comes back" soon 20 has_window
check "with the notes that are in no file" soon 5 hears "from a service"
pic 60-back 2
keys cmd+q
soon 5 is_gone

step "Problems"
check "nothing crashed" test -z "$(find ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports -name 'pad*' 2>/dev/null)"
find ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports -name 'pad*' -exec cp {} "$pictures/" \; 2>/dev/null
log show --last 10m --predicate 'process == "pad" AND messageType == fault' --style compact 2>/dev/null | head -20
echo
echo "$problems problems"
[ "$problems" = 0 ]
