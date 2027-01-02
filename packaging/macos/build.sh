#!/bin/bash
# Builds dist/Jotnib.app and dist/Jotnib-<version>.dmg, for Macs with Apple chips and
# with Intel ones.
#
#   packaging/macos/build.sh            both kinds of Macs, with a disk image
#   packaging/macos/build.sh --here     only for this Mac, and without the image
#
# Set JOTNIB_SIGN_IDENTITY to the name of a “Developer ID Application” certificate
# to sign with it. Otherwise Jotnib is signed for no one in particular, and the
# system asks before it opens a copy that was downloaded.
set -euo pipefail
cd "$(dirname "$0")/../.."

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
export MACOSX_DEPLOYMENT_TARGET=12.0
identity=${JOTNIB_SIGN_IDENTITY:--}
if [ "${1:-}" = --here ]; then
	targets=("$(rustc -vV | sed -n 's/^host: //p')")
else
	targets=(aarch64-apple-darwin x86_64-apple-darwin)
fi

# Apple's tools for shaders are only in Xcode. Without them they are made when
# the app starts, which takes a moment longer.
features=()
if ! xcrun metal --version >/dev/null 2>&1; then
	echo "There is no Metal compiler, so the shaders are made when Jotnib starts."
	features=(--features runtime-shaders)
fi

programs=()
for target in "${targets[@]}"; do
	rustup target add "$target" >/dev/null 2>&1 || true
	cargo build --release --locked -p jotnib --target "$target" ${features[@]+"${features[@]}"}
	programs+=("${CARGO_TARGET_DIR:-target}/$target/release/jotnib")
done

app=dist/Jotnib.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create "${programs[@]}" -output "$app/Contents/MacOS/jotnib"
sed -e "s/@VERSION@/$version/" -e "s/@MINIMUM@/$MACOSX_DEPLOYMENT_TARGET/" \
	packaging/macos/Info.plist >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
cp packaging/icon/jotnib.icns "$app/Contents/Resources/jotnib.icns"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"
python3 packaging/licenses.py "$app/Contents/Resources/Licenses.txt" "${targets[@]}"

signing=(--force --sign "$identity")
if [ "$identity" != - ]; then
	# What Apple wants from apps that it checks.
	signing+=(--timestamp --options runtime)
fi
codesign "${signing[@]}" "$app"
codesign --verify --strict --verbose=2 "$app"

if [ "${1:-}" != --here ]; then
	image="dist/Jotnib-$version.dmg"
	rm -f "$image"
	if python3 -c 'import dmgbuild' 2>/dev/null; then
		python3 -m dmgbuild -s packaging/macos/image.py -D app="$app" Jotnib "$image"
	else
		echo "There is no dmgbuild (pip install dmgbuild), so the image is a plain one."
		folder=$(mktemp -d)
		cp -R "$app" "$folder/"
		ln -s /Applications "$folder/Applications"
		hdiutil create -volname Jotnib -srcfolder "$folder" -format ULFO -ov "$image"
		rm -rf "$folder"
	fi
	if [ "$identity" != - ]; then
		codesign --sign "$identity" --timestamp "$image"
	fi
fi
ls -l dist
