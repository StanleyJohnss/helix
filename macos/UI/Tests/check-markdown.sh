#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-markdown-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/PerfProbe.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift "$ui"/Appearance.swift "$ui"/Icons.swift "$ui"/Motion.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Markdown*.swift "$ui"/Shelves.swift "$ui"/../Workspace/Address.swift "$ui"/Tests/MarkdownCheck.swift -o "$work/check"
"$work/check" "$@"
