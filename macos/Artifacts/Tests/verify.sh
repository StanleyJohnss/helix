#!/bin/sh
# verify.sh [--headless] [export directory]
# A headless run reports when WebKit cannot demonstrate loopback UDP.
# Both modes require a working WebRTC control and reject any preview traffic.
set -eu
cd "$(dirname "$0")/.."
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-render.XXXXXXXX")"
trap 'rm -f "$work/checks"; rmdir "$work"' EXIT
../Tests/swiftc.sh --palette -swift-version 6 ./*.swift Tests/Checks.swift -o "$work/checks"
"$work/checks" "$@"
