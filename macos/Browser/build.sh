#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
app="${1:?Pass the absolute path of the Helix app bundle}"
resources="$app/Contents/Resources"
helper="$app/Contents/MacOS/helix-tab"
mkdir -p "$resources/HelixTab" "$app/Contents/MacOS"
cp Extension/{manifest.json,worker.js,page.js} "$resources/HelixTab/"
cp help.json "$resources/HelixBrowserHelp.json"
xcrun swiftc -parse-as-library -O -target "$(uname -m)-apple-macosx14.4" \
  BridgeProtocol.swift Host/main.swift -o "$helper"
codesign --force --sign "${HELIX_SIGN_IDENTITY:--}" --options runtime --identifier org.helix.desktop.tab "$helper"
