#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-git-review.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
"$ui/../Tests/swiftc.sh" --ui -swift-version 5 \
    "$ui"/MarkdownSyntax.swift \
    "$ui"/../Workspace/Address.swift "$ui"/../Workspace/Context.swift \
    "$ui"/GitDiff.swift "$ui"/TurnEdits.swift "$ui"/Worktree.swift "$ui"/GitReviewNotes.swift "$ui"/GitDiffView.swift "$ui"/Tests/GitReviewCheck.swift -o "$work/check"
"$work/check"
