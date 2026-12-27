#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-screen-tags.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" -swift-version 5 \
    "$ui/ScreenTags.swift" "$ui/Tests/ScreenTagsCheck.swift" -o "$work/check"
"$work/check"
