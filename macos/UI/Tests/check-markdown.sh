#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-markdown-check.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
"$ui/../Tests/swiftc.sh" --markdown -swift-version 5 -gline-tables-only \
    "$ui/Tests/MarkdownCheck.swift" -o "$work/check"
"$work/check" "$@" || {
    status=$?
    # Hosted macOS runners discard local crash reports after the job.
    if [ "${GITHUB_ACTIONS:-}" = true ] && [ "$status" -gt 128 ] && [ "$#" -eq 0 ]; then
        xcrun lldb --batch -o run -k 'bt 30' -- "$work/check" || true
    fi
    exit "$status"
}
