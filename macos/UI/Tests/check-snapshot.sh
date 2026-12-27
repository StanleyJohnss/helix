#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-snapshot-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" -swift-version 5 \
    "$ui/ServiceRecord.swift" "$ui/SnapshotMerge.swift" "$ui/ActivityReceipts.swift" \
    "$ui/Tests/SnapshotCheck.swift" -o "$work/check"
"$work/check"
