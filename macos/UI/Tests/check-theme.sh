#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-theme-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --appearance -swift-version 5 \
    "$ui/AppearanceSync.swift" "$ui/Tests/ThemeCheck.swift" -o "$work/check"
"$work/check"
