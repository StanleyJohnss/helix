#!/bin/sh
set -eu
ui="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/helix-git-review.XXXXXXXX")"
trap 'rm -f "$work/check"; rmdir "$work"' EXIT
xcrun swiftc -j 2 -target "$(uname -m)-apple-macosx14.4" -swift-version 5 -parse-as-library \
    "$ui"/Palette.swift "$ui"/Theme.swift "$ui"/Surfaces.swift "$ui"/Appearance.swift "$ui"/Typography.swift \
    "$ui"/Support.swift "$ui"/Motion.swift "$ui"/Icons.swift "$ui"/MarkdownSyntax.swift \
    "$ui"/../Workspace/Address.swift "$ui"/../Workspace/Context.swift \
    "$ui"/GitDiff.swift "$ui"/TurnEdits.swift "$ui"/Worktree.swift "$ui"/GitReviewNotes.swift "$ui"/GitDiffView.swift "$ui"/Tests/GitReviewCheck.swift -o "$work/check"
"$work/check"
