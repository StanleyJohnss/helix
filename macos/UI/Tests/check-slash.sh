#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-slash-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" -swift-version 5 \
    "$ui/Slash.swift" "$ui/Review.swift" "$ui/Tests/SlashCheck.swift" -o "$work/check"
"$work/check"
