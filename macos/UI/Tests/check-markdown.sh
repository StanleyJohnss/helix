#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-markdown-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --markdown -swift-version 5 -O \
    "$ui/Tests/MarkdownCheck.swift" -o "$work/check"
"$work/check" "$@"
