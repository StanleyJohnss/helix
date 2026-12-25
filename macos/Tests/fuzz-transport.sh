#!/bin/sh
# HELIX_FUZZ_SEEDS damaged service replies from HELIX_FUZZ_START through Transport.
set -eu
macos="$(cd "$(dirname "$0")/.." && pwd)"
# A short path keeps the socket name within sockaddr_un.
work="$(mktemp -d /tmp/hxfz.XXXXXXXX)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/app/Contents/MacOS" "$work/home"
chmod 700 "$work/home"
xcrun swiftc -O -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library -D HELIX_UI_TESTING \
    "$macos"/Transport.swift "$macos"/Tests/TransportFuzz.swift -o "$work/app/Contents/MacOS/helix-service"
env HELIX_FIXTURE=1 HELIX_HOME="$work/home" "$work/app/Contents/MacOS/helix-service" 2>"$work/seed" || {
    echo "transport: failed at seed $(head -n1 "$work/seed"); replay with HELIX_FUZZ_START=<seed> HELIX_FUZZ_SEEDS=1" >&2
    sed -n '2,20p' "$work/seed" >&2
    exit 1
}
