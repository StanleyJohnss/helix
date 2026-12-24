#!/bin/bash
# Embed only. Registration is a separate user action in Settings.
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || "$1" != *.app || ! -d "$1/Contents/MacOS" ||
      ( $# == 2 && "$2" != --local-wake ) ]]; then
    echo "Usage: macos/System/build.sh path/to/Helix.app [--local-wake]" >&2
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
if [[ ${2:-} == --local-wake ]]; then
    compile helix-wake wake-client -D HELIX_LOCAL_WAKE WakeAuthorize.swift WakeClient.swift
    if [[ "$identity" != - ]]; then
        development='anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.1] exists'
        development+=' and certificate leaf[field.1.2.840.113635.100.6.1.12] exists'
        development+=' and !(entitlement["com.apple.security.get-task-allow"] exists)'
        codesign --verify --strict -R "=$development" "$contents/MacOS/helix-wake"
    fi
    compile helix-waked wake -D HELIX_LOCAL_WAKE WakeInstall.swift WakeQueue.swift WakeServer.swift WakeDaemon.swift
else
    compile helix-wake wake-client WakeClient.swift
    compile helix-waked wake WakeQueue.swift WakeServer.swift WakeDaemon.swift
fi
