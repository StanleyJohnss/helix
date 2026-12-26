#!/bin/sh
# The 3D viewer against the real document service and the example models, on a
# private data folder. Build the service with `cargo build --features fixture`.
#   check-solid.sh <helix-service> [render folder]
# Pass --compile-only alone to check the build without running the viewer.
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-solid-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
"$macos/Tests/swiftc.sh" --viewer -swift-version 5 -O \
    "$macos/Workspace/Tests/SolidCheck.swift" -o "$work/check"
[ "${1:-}" != --compile-only ] || exit 0
trap 'pkill -f "${work##*/}/Contents/MacOS/helix-service" || true; rm -rf "$work"' EXIT
mkdir -p "$work/Contents/MacOS" "$work/Contents/Resources" "$work/home" "$work/files"
chmod 700 "$work/home"
cp "$1" "$work/Contents/MacOS/helix-service"
cp "$macos"/../crates/cad/examples/models/*.hcad "$work/files/"
cp -R "$macos/Workspace/Viewer" "$work/Contents/Resources/Viewer"
HELIX_FIXTURE=1 HELIX_HOME="$work/home" "$work/check" "$work/files" "${2:-}"
