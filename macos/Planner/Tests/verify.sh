#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/helix-planner.XXXXXXXX")
trap 'rm -f "$work/edit-scope"; rmdir "$work"' EXIT
../Tests/swiftc.sh -swift-version 6 Schedule.swift Tests/EditScope.swift -o "$work/edit-scope"
"$work/edit-scope"
