#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-export-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui/ExportAttachments.swift" "$ui/Tests/ExportCheck.swift" -o "$work/check"
"$work/check" "$work"
