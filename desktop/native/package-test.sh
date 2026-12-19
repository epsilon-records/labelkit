#!/bin/sh
# A disposable ad hoc bundle only. No signing identity lookup or release upload.
set -eu
cd "$(dirname "$0")"
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
app="$dir/stage/LabelKit Preview.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/debug/labelkit-native "$app/Contents/MacOS/"
cp ./icons/icon.icns "$app/Contents/Resources/"
plist="$app/Contents/Info.plist"
cp ./Info.plist "$plist"
plutil -extract NSLocalNetworkUsageDescription raw -expect string "$plist" >/dev/null
plutil -insert CFBundleExecutable -string labelkit-native "$plist"
plutil -insert CFBundleIdentifier -string co.labelkit.desktop.preview "$plist"
plutil -insert CFBundleName -string 'LabelKit Preview' "$plist"
plutil -insert CFBundleIconFile -string icon.icns "$plist"
plutil -insert CFBundlePackageType -string APPL "$plist"
version=$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' Cargo.toml | head -1)
test -n "$version"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string 1 "$plist"
plutil -lint "$plist"
codesign --force --sign - --options runtime --timestamp=none "$app"
codesign --verify --strict --verbose "$app"
tar -C "$dir/stage" -czf "$dir/preview.app.tar.gz" 'LabelKit Preview.app'
./verify-test.sh "$dir/preview.app.tar.gz"
hdiutil create -quiet -volname 'LabelKit Preview' -srcfolder "$dir/stage" -format UDZO "$dir/preview.dmg"
hdiutil verify "$dir/preview.dmg"

# Use a private copy for the install test. Keep it out of the preview disk image.
mkdir "$dir/update"
copy="$dir/update/LabelKit.app"
cp -R "$app" "$copy"
plutil -replace CFBundleIdentifier -string co.labelkit.desktop "$copy/Contents/Info.plist"
codesign --force --sign - --options runtime --timestamp=none "$copy"
export TEST_MAC_ARCHIVE="$dir/mac.tar.gz"
COPYFILE_DISABLE=1 tar -C "$dir/update" -czf "$TEST_MAC_ARCHIVE" LabelKit.app
./verify-test.sh "$TEST_MAC_ARCHIVE" --launch

# Sign a separate, test-only executable. Never place the harness in the disk image.
./mac-build.sh rehearsal
exercise="$dir/LabelKit Rehearsal.app"
cp -R "$app" "$exercise"
cp target/debug/labelkit-native "$exercise/Contents/MacOS/"
plutil -replace CFBundleIdentifier -string co.labelkit.test.rehearsal "$exercise/Contents/Info.plist"
codesign --force --sign - --options runtime --timestamp=none "$exercise"
codesign --verify --strict --verbose "$exercise"
./mac-build.sh
python3 rehearsal.py "$exercise/Contents/MacOS/labelkit-native"
