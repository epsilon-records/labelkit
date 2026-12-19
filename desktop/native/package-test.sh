#!/bin/sh
# A disposable ad hoc bundle only. No signing identity lookup or release upload.
set -eu
cd "$(dirname "$0")"
dir=$(mktemp -d)
phase="prepare and sign the application"
cleanup() {
    status=$?
    if [ "$status" -ne 0 ]; then
        printf 'Mac packaging failed during %s (exit %s)\n' "$phase" "$status" >&2
    fi
    rm -rf "$dir"
    exit "$status"
}
trap cleanup EXIT
step() {
    phase=$1
    printf 'Mac packaging — %s\n' "$phase"
}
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
step "inspect bundled dependencies and verify preview archive"
otool -L "$app/Contents/MacOS/labelkit-native" >"$dir/libraries"
python3 release-check.py "$app" "$dir/libraries"
tar -C "$dir/stage" -czf "$dir/preview.app.tar.gz" 'LabelKit Preview.app'
./verify-test.sh "$dir/preview.app.tar.gz"

# Use a private copy for the install test. Keep it out of the preview disk image.
step "sign private installation copy"
mkdir "$dir/update"
copy="$dir/update/LabelKit.app"
cp -R "$app" "$copy"
plutil -replace CFBundleIdentifier -string co.labelkit.desktop "$copy/Contents/Info.plist"
codesign --force --sign - --options runtime --timestamp=none "$copy"
export TEST_MAC_ARCHIVE="$dir/mac.tar.gz"
COPYFILE_DISABLE=1 tar -C "$dir/update" -czf "$TEST_MAC_ARCHIVE" LabelKit.app
step "verify signatures, swap, launch updated bundle and check rollback copy"
./verify-test.sh "$TEST_MAC_ARCHIVE" --launch

# Sign a separate, test-only executable. Never place the harness in the disk image.
step "build and sign isolated rehearsal"
./mac-build.sh rehearsal
exercise="$dir/LabelKit Rehearsal.app"
cp -R "$app" "$exercise"
cp target/debug/labelkit-native "$exercise/Contents/MacOS/"
plutil -replace CFBundleIdentifier -string co.labelkit.test.rehearsal "$exercise/Contents/Info.plist"
codesign --force --sign - --options runtime --timestamp=none "$exercise"
codesign --verify --strict --verbose "$exercise"
./mac-build.sh
step "exercise bundled migration and disposable Keychain"
python3 rehearsal.py "$exercise/Contents/MacOS/labelkit-native"

# Keep disk image creation independent of the update and migration exercises.
# Use an explicit filesystem and allow space for filesystem metadata.
step "hdiutil create"
size_kib=$(du -sk "$dir/stage" | awk '{print $1}')
hdiutil create -fs HFS+ -size "$((size_kib / 1024 + 128))m" -volname 'LabelKit Preview' \
    -srcfolder "$dir/stage" -format UDZO "$dir/preview.dmg"
step "hdiutil verify"
hdiutil verify "$dir/preview.dmg"
