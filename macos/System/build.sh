#!/bin/bash
# Embed only. SMAppService registration is a separate user action in Settings.
set -euo pipefail
if [[ $# != 1 || "$1" != *.app || ! -d "$1/Contents/MacOS" ]]; then
    echo "Usage: macos/System/build.sh path/to/Helix.app" >&2
    exit 2
fi
contents="$(cd "$1/Contents" && pwd)"
cd "$(dirname "$0")"
identity="${HELIX_SIGN_IDENTITY:--}"
target="$(uname -m)-apple-macosx${MACOSX_DEPLOYMENT_TARGET:-14.4}"
mkdir -p "$contents/Library/LaunchAgents" "$contents/Library/LaunchDaemons"
plutil -lint org.helix.desktop.{service,wake}.plist
install -m 644 org.helix.desktop.service.plist "$contents/Library/LaunchAgents/"
install -m 644 org.helix.desktop.wake.plist "$contents/Library/LaunchDaemons/"
compile() {
    local file="$contents/MacOS/$1" role="$2"
    shift 2
    xcrun swiftc -swift-version 6 -target "$target" -O -whole-module-optimization \
        -parse-as-library WakeProtocol.swift "$@" -o "$file"
    codesign --force --sign "$identity" --options runtime --identifier "org.helix.desktop.$role" "$file"
    codesign --verify --strict "$file"
}
compile helix-wake wake-client WakeClient.swift
compile helix-waked wake WakeQueue.swift WakeServer.swift WakeDaemon.swift
