#!/bin/sh
# Simulated permissions, an offscreen text view and synthetic audio. No microphone access.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d -t helix-voice-check)"
trap 'rm -rf "$work"' EXIT
xcrun swiftc -j 1 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    -warnings-as-errors -D HELIX_UI_TESTING "$ui"/../Settings/VoicePreferences.swift \
    "$ui"/VoiceInput.swift "$ui"/Whisper.swift "$ui"/Tests/VoiceCheck.swift -o "$work/check"
"$work/check" "$work"
