#!/bin/sh
# The 3D viewer against the real document service and the example models, on a
# private data folder. Build the service with `cargo build --features fixture`.
#   check-solid.sh <helix-service> [render folder]
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-solid-check.XXXXXXXX")"
trap 'pkill -f "${work##*/}/Contents/MacOS/helix-service" || true; rm -rf "$work"' EXIT
ui="$macos/UI"
mkdir -p "$work/Contents/MacOS" "$work/Contents/Resources" "$work/home" "$work/files"
chmod 700 "$work/home"
cp "$1" "$work/Contents/MacOS/helix-service"
cp "$macos"/../crates/cad/examples/models/*.hcad "$work/files/"
xcrun swiftc -O -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library -D HELIX_UI_TESTING \
    "$macos"/Transport.swift "$macos"/System/Services.swift "$macos"/System/WakeProtocol.swift \
    "$macos"/Browser/*.swift "$macos"/Workspace/*.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift \
    "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Appearance.swift \
    "$macos"/Workspace/Tests/SolidCheck.swift -o "$work/check"
cp -R "$macos/Workspace/Viewer" "$work/Contents/Resources/Viewer"
HELIX_FIXTURE=1 HELIX_HOME="$work/home" "$work/check" "$work/files" "${2:-}"
