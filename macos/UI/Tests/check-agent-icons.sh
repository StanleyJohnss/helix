#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-agent-icons.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 \
    "$ui/Strand.swift" "$ui/AgentIcons.swift" "$ui/AgentIdentity.swift" \
    "$ui/Tests/AgentIconsCheck.swift" -o "$work/check"
"$work/check"
