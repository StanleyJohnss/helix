#!/bin/bash
# Verify the caller's checkout without switching branches or fetching into it.
set -euo pipefail
repo=StanleyJohnss/helix
root=$(git rev-parse --show-toplevel)
printf 'Checkout %s\n' "$root"
origin=$(git remote get-url origin 2>/dev/null || true)
case "${origin%.git}" in
    "https://github.com/$repo"|"git@github.com:$repo"|"ssh://git@github.com/$repo") ;;
    *) echo "Expected origin github.com/$repo. Check the project directory." >&2; exit 1 ;;
esac

if [[ $# == 0 ]]; then
    base=main
    sha=$(gh api "repos/$repo/commits/main" --jq .sha)
elif [[ $# -le 2 && $1 =~ ^[1-9][0-9]*$ ]]; then
    base="PR #$1"
    sha=$(gh pr view "$1" --repo "$repo" --json headRefOid --jq .headRefOid)
else
    echo 'Usage: scripts/check-base.sh [PR_NUMBER [AGREED_HEAD_SHA]]' >&2
    exit 2
fi

printf '%s %s %s\nCurrent %s %s\n' "$repo" "$base" "$sha" "$(git branch --show-current)" "$(git rev-parse HEAD)"
if [[ $# == 2 && $sha != "$2" ]]; then
    echo "The PR head differs from the agreed commit. Coordinate before changing the base." >&2
    exit 1
fi
if ! git merge-base --is-ancestor "$sha" HEAD 2>/dev/null; then
    echo "This checkout does not contain the requested base. Fetch it and use a separate worktree." >&2
    exit 1
fi
