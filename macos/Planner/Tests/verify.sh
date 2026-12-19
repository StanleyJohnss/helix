#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/helix-planner.XXXXXXXX")
trap 'rm -f "$work/edit-scope"; rmdir "$work"' EXIT
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors \
    Schedule.swift Tests/EditScope.swift -o "$work/edit-scope"
"$work/edit-scope"
