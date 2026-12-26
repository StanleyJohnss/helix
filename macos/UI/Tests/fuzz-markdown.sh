#!/bin/sh
# HELIX_FUZZ_SEEDS cases from HELIX_FUZZ_START through the reply renderer's parsers.
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-markdown-fuzz.XXXXXXXX")"
trap 'rm -f "$work/fuzz" "$work/seed"; rmdir "$work"' EXIT
xcrun swiftc -O -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/PerfProbe.swift "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift "$ui"/Appearance.swift "$ui"/Icons.swift "$ui"/Motion.swift "$ui"/Support.swift "$ui"/Typography.swift "$ui"/Markdown*.swift "$ui"/Shelves.swift "$ui"/../Workspace/Address.swift "$ui"/Tests/MarkdownFuzz.swift -o "$work/fuzz"
"$work/fuzz" "$work/seed" || {
    echo "markdown: failed at seed $(head -n1 "$work/seed"); replay with HELIX_FUZZ_START=<seed> HELIX_FUZZ_SEEDS=1" >&2
    exit 1
}
