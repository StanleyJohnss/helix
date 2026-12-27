#!/bin/sh
# Heights, line breaks, links and copied text of MarkdownNative against SwiftUI.
# --verbose, --bench and --pictures DIR are passed to the check.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-native-markdown-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --markdown -swift-version 5 -O \
    "$ui"/Tests/NativeMarkdownCheck.swift -o "$work/check"
export HELIX_FONTS="$ui/../../assets/macos/Fonts"
"$work/check" "$@"
[ $# -gt 0 ] || "$work/check" --bars
