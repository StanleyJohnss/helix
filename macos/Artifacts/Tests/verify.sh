#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-render.XXXXXXXX")"
trap 'rm -f "$work/checks"; rmdir "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macos14.0" -swift-version 6 -parse-as-library \
  ./*.swift ../UI/Palette.swift ../UI/Theme.swift ../UI/Surfaces.swift Tests/Checks.swift -o "$work/checks"
"$work/checks" "$@"
