#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-list-merge-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" -swift-version 5 \
    "$ui/ListMerge.swift" "$ui/Tests/ListMergeCheck.swift" -o "$work/check"
"$work/check"
