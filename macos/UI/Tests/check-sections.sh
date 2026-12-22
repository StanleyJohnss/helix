#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-sections-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/Palette.swift "$ui"/Support.swift "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/Sections.swift \
    "$ui"/Tests/SectionsCheck.swift -o "$work/check"
"$work/check"
