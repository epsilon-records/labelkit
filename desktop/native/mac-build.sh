#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out=target/debug
mkdir -p "$out"
if [[ ${1:-} == rehearsal ]]; then
    set -- --features rehearsal
    swift_flags=(-D REHEARSAL)
else
    set --
    swift_flags=(-D PREVIEW)
fi
# Include Rust in the signed executable. Ask rustc which system frameworks its
# dependencies require instead of relying on a global library search path.
cargo rustc --locked --lib "$@" --crate-type staticlib --color never -- --print native-static-libs 2>&1 | tee "$out/link.log"
read -r -a libs <<< "$(sed -n 's/^note: native-static-libs: //p' "$out/link.log" | tail -1)"
test -n "${libs[0]:-}"
swiftc -swift-version 5 Continuity.swift ContinuityTests.swift -o "$out/continuity-tests"
"$out/continuity-tests"
swiftc -swift-version 5 "${swift_flags[@]}" -import-objc-header labelkit.h Continuity.swift main.swift \
    "$out/liblabelkit_native.a" "${libs[@]}" -o "$out/labelkit-native"
codesign --force --sign - --timestamp=none "$out/labelkit-native"
