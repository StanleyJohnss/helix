#!/bin/sh
# Component checks for the panel. Pass a folder to also render its views there.
# The sheet check restores clipboard items unless a newer copy replaced the fixture.
# Pass --compile-only alone to check the build without running the viewer.
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-workspace-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
"$macos/Tests/swiftc.sh" --workspace -swift-version 5 \
    "$macos/Workspace/Tests/WorkspaceCheck.swift" -o "$work/check"
[ "${1:-}" != --compile-only ] || exit 0
# The check loads the real viewer page from the folder the app resources would hold.
cp -R "$macos/Workspace/Viewer" "$work/Viewer"
"$work/check" "$@"
