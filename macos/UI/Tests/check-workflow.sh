#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-workflow-check.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 -DHELIX_UI_TESTING \
    "$ui"/DailyCard.swift "$ui"/DailyCards.swift \
    "$ui"/Workflow.swift "$ui"/Tests/WorkflowCheck.swift -o "$work/check"
"$work/check"
