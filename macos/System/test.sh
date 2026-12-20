#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-system.XXXXXX")
trap 'rm -rf "$stage"' EXIT
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" -D HELIX_UI_TESTING -D HELIX_LOCAL_WAKE \
    WakeAuthorize.swift WakeInstall.swift \
    WakeProtocol.swift WakeQueue.swift WakeServer.swift Services.swift PowerTests.swift \
    -o "$stage/PowerTests"
codesign --force --sign - --options runtime --identifier org.helix.desktop.wake-client "$stage/PowerTests"
app="$stage/Helix.app"
mkdir -p "$app/Contents/MacOS"
cp ../Info.plist "$app/Contents/Info.plist"
plutil -insert HelixLocalWake -bool true "$app/Contents/Info.plist"
cp "$stage/PowerTests" "$app/Contents/MacOS/Helix"
HELIX_SIGN_IDENTITY=- ./build.sh "$app" --local-wake
codesign --force --sign - --options runtime "$app"
"$stage/PowerTests" "$app"
