#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-settings.XXXXXX")
trap 'rm -rf "$stage"' EXIT
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" -D HELIX_UI_TESTING \
    ./*.swift ../Browser/*.swift ../Workspace/*.swift ../UI/Palette.swift ../UI/Theme.swift ../UI/Surfaces.swift ../UI/Appearance.swift ../UI/Support.swift ../UI/Icons.swift ../UI/Motion.swift ../UI/Typography.swift ../UI/Prompts.swift ../UI/Slash.swift ../System/Services.swift \
    Tests/ConnectionTests.swift -o "$stage/ConnectionTests"
"$stage/ConnectionTests"
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" UsageSource.swift Tests/UsageTests.swift -o "$stage/UsageTests"
"$stage/UsageTests"
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" UsageSource.swift UsagePage.swift Tests/UsagePageTests.swift -o "$stage/UsagePageTests"
"$stage/UsagePageTests"
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" Notices.swift Tests/NoticesTests.swift -o "$stage/NoticesTests"
"$stage/NoticesTests"
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" Tests/RemoteWebTests.swift -o "$stage/RemoteWebTests"
"$stage/RemoteWebTests"
