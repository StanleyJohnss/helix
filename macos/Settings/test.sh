#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
stage=$(mktemp -d "${TMPDIR:-/tmp}/helix-settings.XXXXXX")
trap 'rm -rf "$stage"' EXIT
../Tests/swiftc.sh -swift-version 5 Tests/RemoteWebTests.swift -o "$stage/RemoteWebTests"
"$stage/RemoteWebTests"
