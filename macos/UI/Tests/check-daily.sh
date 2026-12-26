#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-daily-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 -D HELIX_UI_TESTING \
    "$ui/DailyCard.swift" "$ui/DailyCards.swift" "$ui/Tests/DailyCheck.swift" -o "$work/check"
"$work/check"
