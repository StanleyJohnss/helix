#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-workflow-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library -DHELIX_UI_TESTING \
    "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift "$ui"/Appearance.swift "$ui"/Support.swift \
    "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/Typography.swift "$ui"/DailyCard.swift "$ui"/DailyCards.swift \
    "$ui"/Workflow.swift "$ui"/Tests/WorkflowCheck.swift -o "$work/check"
"$work/check"
