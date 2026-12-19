#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-system.XXXXXX")
trap 'rm -rf "$stage"' EXIT
xcrun swiftc -parse-as-library -swift-version 6 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" -D HELIX_UI_TESTING \
    WakeProtocol.swift WakeQueue.swift WakeServer.swift Services.swift PowerTests.swift \
    -o "$stage/PowerTests"
"$stage/PowerTests"
