#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-settings.XXXXXX")
trap 'rm -rf "$stage"' EXIT
../Tests/swiftc.sh --appearance -swift-version 5 -D HELIX_UI_TESTING \
    ThemeEditorSheet.swift Tests/ThemeEditorTests.swift -o "$stage/ThemeEditorTests"
"$stage/ThemeEditorTests"
../Tests/swiftc.sh --workspace -swift-version 5 \
    ./*.swift ../UI/Prompts.swift ../UI/Slash.swift ../System/Services.swift \
    Tests/ConnectionTests.swift -o "$stage/ConnectionTests"
"$stage/ConnectionTests"
../Tests/swiftc.sh -swift-version 5 UsageSource.swift Tests/UsageTests.swift -o "$stage/UsageTests"
"$stage/UsageTests"
../Tests/swiftc.sh -swift-version 5 UsageSource.swift UsagePage.swift Tests/UsagePageTests.swift -o "$stage/UsagePageTests"
"$stage/UsagePageTests"
../Tests/swiftc.sh -swift-version 5 Notices.swift Tests/NoticesTests.swift -o "$stage/NoticesTests"
"$stage/NoticesTests"
../Tests/swiftc.sh --ui -swift-version 5 -D HELIX_UI_TESTING \
    Notices.swift ResetStatus.swift ResetPoller.swift ResetMonitor.swift Tests/ResetTests.swift -o "$stage/ResetTests"
"$stage/ResetTests"
../Tests/swiftc.sh -swift-version 5 -D HELIX_UI_TESTING \
    ResetPoller.swift Tests/ResetPollerTests.swift -o "$stage/ResetPollerTests"
"$stage/ResetPollerTests"
xcrun swiftc -parse-as-library -swift-version 5 -warnings-as-errors \
    -target "$(uname -m)-apple-macosx14.4" Tests/RemoteWebTests.swift -o "$stage/RemoteWebTests"
"$stage/RemoteWebTests"
