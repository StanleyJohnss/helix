#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-settings.XXXXXX")
trap 'rm -rf "$stage"' EXIT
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
