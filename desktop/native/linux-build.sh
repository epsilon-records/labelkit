#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked "$@"
cargo build --locked -p labelkit-verify --bin labelkit-launch
out=target/linux
mkdir -p "$out"
install -m 755 linux.py "$out/labelkit-native"
cp target/debug/liblabelkit_native.so "$out/"
install -m 755 target/debug/labelkit-launch "$out/labelkit-launch"
if [ "$#" -eq 0 ]; then tar -C target -czf target/labelkit-linux.tar.gz linux; fi
