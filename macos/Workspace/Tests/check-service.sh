#!/bin/sh
# The viewer page against the real document service, on a private data folder.
# Build the service with `scripts/build.sh --fixture --release`, then write the files
# (standard library only, same bytes every run) and check:
#   /usr/bin/python3 -B macos/Workspace/Tests/service-fixtures.py <folder>
#   macos/Workspace/Tests/check-service.sh "$PWD/dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/helix-service" <folder>
#   check-service.sh <helix-service> <folder with memo.docx, deck.pptx, notes.md, main.rs,
#   budget.xlsx (sheet Data with 1500 numbered rows and a total) and people.csv> [render folder]
# Pass --compile-only alone to check the build without running the viewer.
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-service-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
"$macos/Tests/swiftc.sh" --viewer -swift-version 5 \
    "$macos/Workspace/Tests/ServiceCheck.swift" -o "$work/check"
[ "${1:-}" != --compile-only ] || exit 0
trap 'pkill -f "${work##*/}/Contents/MacOS/helix-service" || true; rm -rf "$work"' EXIT
mkdir -p "$work/Contents/MacOS" "$work/Contents/Resources" "$work/home" "$work/files"
chmod 700 "$work/home"
cp "$1" "$work/Contents/MacOS/helix-service"
cp "$2"/memo.docx "$2"/deck.pptx "$2"/notes.md "$2"/main.rs "$2"/budget.xlsx "$2"/people.csv "$work/files/"
cp -R "$macos/Workspace/Viewer" "$work/Contents/Resources/Viewer"
HELIX_FIXTURE=1 HELIX_HOME="$work/home" "$work/check" "$work/files" "${3:-}"
