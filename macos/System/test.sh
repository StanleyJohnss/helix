#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
case "${1:-}" in
    "") identity=- ;;
    --development) identity="${HELIX_SIGN_IDENTITY:-Apple Development:}" ;;
    *) echo 'Usage: macos/System/test.sh [--development]' >&2; exit 2 ;;
esac
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-system.XXXXXX")
trap 'rm -rf "$stage"' EXIT
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" -D HELIX_UI_TESTING -D HELIX_LOCAL_WAKE \
    WakeAuthorize.swift WakeInstall.swift \
    WakeProtocol.swift WakeQueue.swift WakeServer.swift Services.swift PowerTests.swift \
    -o "$stage/PowerTests"
codesign --force --sign "$identity" --options runtime --identifier org.helix.desktop.wake-client "$stage/PowerTests"
app="$stage/Helix.app"
mkdir -p "$app/Contents/MacOS"
cp ../Info.plist "$app/Contents/Info.plist"
plutil -insert HelixLocalWake -bool true "$app/Contents/Info.plist"
cp "$stage/PowerTests" "$app/Contents/MacOS/Helix"
HELIX_SIGN_IDENTITY="$identity" ./build.sh "$app" --local-wake
codesign --force --sign "$identity" --options runtime "$app"
if [[ "$identity" != - ]]; then
    cp "$app/Contents/MacOS/helix-waked" "$stage/legacy"
    codesign --force --sign - --options runtime --identifier org.helix.desktop.wake "$stage/legacy"
    "$stage/PowerTests" "$app" "$stage/legacy"
else
    "$stage/PowerTests" "$app"
fi
