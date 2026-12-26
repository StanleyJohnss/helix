#!/bin/sh
# Changes a transcript at random. What the reader holds must not move.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-transcript-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -O -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/TranscriptLayout.swift "$ui"/Tests/TranscriptCheck.swift -o "$work/check"
"$work/check" "$@"
