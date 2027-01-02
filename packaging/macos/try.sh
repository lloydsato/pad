#!/bin/bash
# Installs OpenPad++ from its disk image and uses it like a person would, to find out
# what only a real Mac can tell. Leaves pictures of everything, and what
# VoiceOver is told, in dist/pictures.
#
#   CI=1 packaging/macos/try.sh dist/OpenPad-0.1.0.dmg
#
# It changes the looks of the system and replaces OpenPad++ in the folder
# Applications. It is meant for a Mac that nobody uses, as GitHub has them.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
# shellcheck source=packaging/macos/hands.sh
. packaging/macos/hands.sh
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
rm -rf /Applications/OpenPad++.app
cp -R "$volume/OpenPad++.app" /Applications/
osascript -e 'tell application "Finder" to close every window'
hdiutil detach "$volume" -quiet
app=/Applications/OpenPad++.app
check "the signature is whole" codesign --verify --strict --deep "$app"
check "it is for both kinds of Macs" lipo "$app/Contents/MacOS/openpad" -verify_arch arm64 x86_64
spctl --assess --verbose "$app" 2>&1 | sed 's/^/        the system says: /'
/System/Library/CoreServices/pbs -update
open -R "$app"
pic 03-in-applications 4
osascript -e 'tell application "Finder" to close every window'

step "A copy that was downloaded"
copy="$HOME/Downloads/OpenPad++.app"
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
cp -R docs crates/openpad-core/src/filter.rs crates/openpad-core/themes "$work/notes/"
open "$app"
check "a window opens" soon 20 has_window
"$hands" windows "$(openpad_id)"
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
# The tabs in the title bar, and the same again in the sidebar.
are_tabs() {
	local names
	names=$(told | sed -n 's/^.*AXButton .*Title=“Close \([^”]*\)”.*$/\1/p' | paste -sd' ' -)
	echo "$names"
	[ "$names" = "$* $*" ]
}
drag_to() {
	local from to
	read -ra from <<<"$("$hands" where "$(openpad_id)" "$1")"
	read -ra to <<<"$("$hands" where "$(openpad_id)" "$2")"
	"$hands" drag "${from[@]}" "${to[@]}"
}
check "they are in the order of asking" soon 5 are_tabs settings.md filter.rs
drag_to settings.md filter.rs
check "tabs can be dragged" soon 5 are_tabs filter.rs settings.md
drag_to settings.md filter.rs
check "and back again" soon 5 are_tabs settings.md filter.rs
"$hands" use "$(openpad_id)" filter.rs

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
keys escape cmd+d ctrl+1
pic 16-highlighted
"$hands" use "$(openpad_id)" "Bookmarks and Highlights"
check "a highlighter has marked the selected word" soon 5 hears ", yellow: "
told >"$pictures/16-highlighted.txt"
keys ctrl+1
"$hands" use "$(openpad_id)" "Files"

step "Menus"
n=0
for menu in OpenPad++ File Edit Selection Find View Go Tools Window Help; do
	check "the menu $menu" "$hands" menu "$(openpad_id)" "$menu"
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

step "Scripts"
mkdir -p "$home/scripts"
printf '#!/bin/sh\n# Puts brackets around every line.\nsed "s/.*/<&>/"\n' >"$home/scripts/In Brackets.sh"
printf '#!/bin/sh\n# Takes its time.\nsleep 600\n' >"$home/scripts/Slow.sh"
chmod +x "$home/scripts/"*.sh
# Neither says what it is for, nor may it be started, but its name ends well.
printf '# Where Homebrew is.\ncommand -v brew\n' >"$home/scripts/Homebrew.sh"
printf 'über\r\nzwei\r\n' >"$work/notes/lines.txt"
open -a "$app" "$work/notes/lines.txt"
soon 5 hears "Close lines.txt"
lines_are() { [ "$(od -c "$work/notes/lines.txt")" = "$(printf '%b' "$1" | od -c)" ]; }
is_stopped() { ! pgrep -f Slow.sh; }
keys cmd+shift+p
typed "In Brackets"
keys return
check "a script works on the text" soon 5 hears "In Brackets is done"
keys cmd+s
check "with its letters and line endings" soon 5 lines_are '<über>\r\n<zwei>\r\n'
keys cmd+shift+p
typed "Homebrew"
keys return
check "one of another kind finds more than the system has" soon 5 hears "Homebrew is done"
keys cmd+s
check "which is a program from elsewhere" soon 5 grep -q "/bin/brew" "$work/notes/lines.txt"
keys cmd+shift+p
typed "Slow"
keys return
check "one that takes its time says so" soon 5 hears "Stop Slow"
pic 19-script
"$hands" use "$(openpad_id)" "Stop Slow"
check "and can be stopped" soon 5 is_stopped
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
"$hands" service "New OpenPad++ Note with Selection" "from a service"
check "the service for a note" soon 5 hears "from a service"
pic 51-service

step "From the terminal"
openpad="$app/Contents/MacOS/openpad"
"$openpad" --version
check "the version" test "$("$openpad" --version)" = "OpenPad++ $(defaults read "$app/Contents/Info" CFBundleShortVersionString)"
echo "through a pipe" | "$openpad" -
check "what is piped in" soon 5 hears "through a pipe"
echo "one" >"$work/message.txt"
"$openpad" --wait "$work/message.txt" &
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
is_gone() { [ -z "$(openpad_id)" ]; }
check "it ends at once, without a question" soon 5 is_gone
open "$app"
check "it comes back" soon 20 has_window
check "with the notes that are in no file" soon 5 hears "from a service"
pic 60-back 2
keys cmd+q
soon 5 is_gone

step "Problems"
check "nothing crashed" test -z "$(find ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports -name 'openpad*' 2>/dev/null)"
find ~/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports -name 'openpad*' -exec cp {} "$pictures/" \; 2>/dev/null
log show --last 10m --predicate 'process == "openpad" AND messageType == fault' --style compact 2>/dev/null | head -20
echo
echo "$problems problems"
[ "$problems" = 0 ]
