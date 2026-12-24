#!/bin/bash
set -euo pipefail
helper="${1:?Pass the absolute path of the Helix app bundle}/Contents/MacOS/helix-document"
cd "$(dirname "$0")"
xcrun swiftc -swift-version 6 -parse-as-library -O -target "$(uname -m)-apple-macosx${MACOSX_DEPLOYMENT_TARGET:-14.4}" \
    Document.swift -o "$helper"
codesign --force --sign "${HELIX_SIGN_IDENTITY:--}" --options runtime --identifier org.helix.desktop.document "$helper"
codesign --verify --strict "$helper"
