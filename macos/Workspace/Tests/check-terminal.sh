#!/bin/sh
# Run the native terminal in a hidden window with a disposable login shell.
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-terminal-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
"$macos/Tests/swiftc.sh" --ui -swift-version 5 "$macos"/Workspace/Terminal*.swift \
    "$macos/Workspace/Tests/TerminalCheck.swift" -o "$work/check"
[ "${1:-}" != --compile-only ] || exit 0
"$work/check" "$work"
