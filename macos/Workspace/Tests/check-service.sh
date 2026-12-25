#!/bin/sh
# The viewer page against the real document service, on a private data folder.
# Build the service with `scripts/build.sh --fixture --release`, then write the files
# (standard library only, same bytes every run) and check:
#   /usr/bin/python3 -B macos/Workspace/Tests/service-fixtures.py <folder>
#   macos/Workspace/Tests/check-service.sh "$PWD/dist/.fixture.noindex/Helix Fixture.app/Contents/MacOS/helix-service" <folder>
#   check-service.sh <helix-service> <folder with memo.docx, deck.pptx, notes.md, main.rs,
#   budget.xlsx (sheet Data with 1500 numbered rows and a total) and people.csv> [render folder]
set -eu
macos="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-service-check.XXXXXXXX")"
trap 'pkill -f "${work##*/}/Contents/MacOS/helix-service" || true; rm -rf "$work"' EXIT
ui="$macos/UI"
mkdir -p "$work/Contents/MacOS" "$work/Contents/Resources" "$work/home" "$work/files"
chmod 700 "$work/home"
cp "$1" "$work/Contents/MacOS/helix-service"
cp "$2"/memo.docx "$2"/deck.pptx "$2"/notes.md "$2"/main.rs "$2"/budget.xlsx "$2"/people.csv "$work/files/"
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library -D HELIX_UI_TESTING \
    "$macos"/Transport.swift "$macos"/System/Services.swift "$macos"/System/WakeProtocol.swift \
    "$macos"/Browser/*.swift "$macos"/Workspace/*.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift \
    "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Appearance.swift \
    "$macos"/Workspace/Tests/ServiceCheck.swift -o "$work/check"
cp -R "$macos/Workspace/Viewer" "$work/Contents/Resources/Viewer"
HELIX_FIXTURE=1 HELIX_HOME="$work/home" "$work/check" "$work/files" "${3:-}"
