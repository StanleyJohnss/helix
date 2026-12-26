#!/bin/sh
# HELIX_FUZZ_SEEDS cases from HELIX_FUZZ_START through the reply renderer's parsers.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-markdown-fuzz.XXXXXXXX")"
trap 'rm -f "$work/fuzz" "$work/seed"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --markdown -swift-version 5 -O \
    "$ui/Tests/MarkdownFuzz.swift" -o "$work/fuzz"
"$work/fuzz" "$work/seed" || {
    echo "markdown: failed at seed $(head -n1 "$work/seed"); replay with HELIX_FUZZ_START=<seed> HELIX_FUZZ_SEEDS=1" >&2
    exit 1
}
