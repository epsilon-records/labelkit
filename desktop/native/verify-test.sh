#!/bin/sh
# Use a fresh throwaway pair for each run. Never import signing identities.
set -eu
cd "$(dirname "$0")"
umask 077
# Minisign 2 defaults to SLH-DSA. The desktop verifier expects prehashed Ed25519.
generate_ed25519() {
    case "$(minisign -v 2>&1)" in
        *" 0."*) minisign "$@" ;;
        *) minisign -E "$@" ;;
    esac
}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
if [ "$#" -gt 0 ]; then
    cp "$1" "$dir/archive"
else
    printf 'Disposable verification input\n' >"$dir/archive"
fi
generate_ed25519 -G -W -p "$dir/key.pub" -s "$dir/key" >/dev/null
minisign -S -W -s "$dir/key" -m "$dir/archive" -x "$dir/sig"
base64 <"$dir/sig" | tr -d '\r\n' >"$dir/encoded"
export LABELKIT_NATIVE_UPDATE_PUBLIC_KEY=$(base64 <"$dir/key.pub" | tr -d '\r\n')
cargo build --locked -p labelkit-verify
verify() {
    "${CARGO_TARGET_DIR:-target}/debug/labelkit-verify" "$dir/archive" "$dir/encoded"
}
verify
printf 'modified' >>"$dir/archive"
expect_rejection() {
    if verify 2>"$dir/rejection"; then
        echo "Expected signature rejection" >&2
        exit 1
    fi
    if ! grep -Fxq "Error: $1" "$dir/rejection"; then
        echo "Unexpected verifier failure while checking $1" >&2
        exit 1
    fi
    printf 'Rejected update as expected (%s)\n' "$1"
}
expect_rejection InvalidSignature
generate_ed25519 -G -W -p "$dir/other.pub" -s "$dir/other" >/dev/null
minisign -S -W -s "$dir/other" -m "$dir/archive" -x "$dir/other.sig"
base64 <"$dir/other.sig" | tr -d '\r\n' >"$dir/encoded"
expect_rejection UnexpectedKeyId

bundle="$dir/LabelKit.app/Contents"
mkdir -p "$bundle/MacOS"
printf replacement >"$bundle/MacOS/labelkit-native"
cat >"$bundle/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>labelkit-native</string>
<key>CFBundleIdentifier</key><string>co.labelkit.desktop</string>
<key>CFBundleShortVersionString</key><string>1.2.3</string>
</dict></plist>
PLIST
export TEST_ARCHIVE="$dir/upgrade.tar.gz" TEST_SIGNATURE="$dir/upgrade.sig"
COPYFILE_DISABLE=1 tar -C "$dir" -czf "$TEST_ARCHIVE" LabelKit.app
minisign -S -W -s "$dir/key" -m "$TEST_ARCHIVE" -x "$dir/upgrade.minisig"
base64 <"$dir/upgrade.minisig" | tr -d '\r\n' >"$TEST_SIGNATURE"
cargo test --locked -p labelkit-verify --lib atomic_install_and_rollback -- --ignored
if [ "${2:-}" = --launch ]; then
    export TEST_MAC_SIG="$dir/mac.sig"
    base64 <"$dir/sig" | tr -d '\r\n' >"$TEST_MAC_SIG"
    cargo test --locked -p labelkit-verify --lib launch_updated_bundle -- --ignored
fi
