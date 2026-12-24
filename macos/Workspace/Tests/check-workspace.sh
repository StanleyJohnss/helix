#!/bin/sh
# Component checks for the panel. Pass a folder to also render its views there.
# The sheet copy check uses the clipboard and puts its text back.
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-workspace-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
ui="$macos/UI"
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library -D HELIX_UI_TESTING \
    "$macos"/Browser/*.swift "$macos"/Workspace/*.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift \
    "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Appearance.swift \
    "$macos"/Workspace/Tests/WorkspaceCheck.swift -o "$work/check"
# The check loads the real viewer page from the folder the app resources would hold.
cp -R "$macos/Workspace/Viewer" "$work/Viewer"
"$work/check" "$@"
