#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-effort-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 \
    "$ui/EffortPicker.swift" "$ui/EffortTwist.swift" "$ui/PersistentSky.swift" "$ui/Tests/EffortCheck.swift" -o "$work/check"
"$work/check"
