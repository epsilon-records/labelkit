#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked "$@"
out=target/linux
mkdir -p "$out"
install -m 755 linux.py "$out/labelkit-native"
cp target/debug/liblabelkit_native.so "$out/"
if [ "$#" -eq 0 ]; then tar -C target -czf target/labelkit-linux.tar.gz linux; fi
