#!/bin/bash
# Installs Jotnib from its rpm package, opens a file with it, and takes it away
# again. For a container with Fedora or openSUSE, as root:
#
#   docker run --rm -v "$PWD:/jotnib" -w /jotnib fedora packaging/linux/try-rpm.sh dist/*.rpm
set -uo pipefail
package=$(realpath "$1")
pictures=$PWD/dist/pictures
mkdir -p "$pictures"
# shellcheck source=/dev/null
. /etc/os-release
problems=0

check() {
	local what=$1
	shift
	if "$@" >/tmp/said 2>&1; then
		echo "ok   $what"
	else
		echo "NO   $what"
		cat /tmp/said
		problems=$((problems + 1))
	fi
}

echo "$PRETTY_NAME"
if command -v dnf >/dev/null; then
	check "it installs" dnf install -y "$package"
	check "a screen" dnf install -y xorg-x11-server-Xvfb xdotool ImageMagick mesa-vulkan-drivers dejavu-sans-fonts procps-ng
	remove=(dnf remove -y jotnib)
else
	check "it installs" zypper --non-interactive --no-gpg-checks install --allow-unsigned-rpm "$package"
	check "a screen" zypper --non-interactive install xorg-x11-server-Xvfb xdotool ImageMagick libvulkan_lvp dejavu-fonts procps
	remove=(zypper --non-interactive remove jotnib)
fi
check "every file is as it should be" rpm --verify jotnib
check "nothing it is linked to is missing" sh -c '! ldd /usr/bin/jotnib | grep "not found"'
check "the version" test "$(jotnib --version)" = "Jotnib $(rpm -q --qf '%{VERSION}' jotnib)"

Xvfb :7 -screen 0 1440x900x24 >/dev/null 2>&1 &
screen=$!
export DISPLAY=:7 HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run
mkdir -m 700 "$HOME" "$XDG_RUNTIME_DIR"
sleep 2
echo "Jotnib on $PRETTY_NAME" >"$HOME/hello.md"
jotnib --foreground "$HOME/hello.md" >/tmp/log 2>&1 &
app=$!
check "a window opens" timeout 30 xdotool search --sync --onlyvisible --name hello.md
sleep 4
check "it is still there" kill -0 "$app"
import -window root "$pictures/rpm-$ID.png"
kill "$app" "$screen"

check "it can be removed" "${remove[@]}"
check "nothing stays behind" sh -c '! ls -d /usr/bin/jotnib /usr/share/doc/jotnib /usr/share/icons/hicolor/*/apps/*jotnib*'
if [ $problems -gt 0 ]; then
	cat /tmp/log
fi
echo "$problems problems"
[ $problems = 0 ]
