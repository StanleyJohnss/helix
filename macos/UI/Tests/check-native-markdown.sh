#!/bin/sh
# Heights, line breaks, links and copied text of MarkdownNative against SwiftUI.
# --verbose, --bench and --pictures DIR are passed to the check.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-native-markdown-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -O -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/PerfProbe.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift "$ui"/Appearance.swift "$ui"/Icons.swift "$ui"/Motion.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Markdown*.swift "$ui"/../Workspace/Address.swift "$ui"/Tests/NativeMarkdownCheck.swift -o "$work/check"
export HELIX_FONTS="$ui/../../assets/macos/Fonts"
"$work/check" "$@"
[ $# -gt 0 ] || "$work/check" --bars
