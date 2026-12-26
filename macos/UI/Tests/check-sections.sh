#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-sections-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 \
    "$ui/Sections.swift" "$ui/Archive.swift" "$ui/Layout.swift" "$ui/Tests/SectionsCheck.swift" -o "$work/check"
"$work/check"
