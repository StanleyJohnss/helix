#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

run() {
    printf '\n+ %s\n' "$*"
    "$@"
}

rust() {
    # Tests that create temporary homes cannot use rustup's default-toolchain file.
    if command -v rustup >/dev/null; then
        local cargo_path
        cargo_path=$(rustup which cargo)
        export PATH="${cargo_path%/*}:$PATH"
    fi
    if ! command -v rg >/dev/null; then
        PATH="${CARGO_TARGET_DIR:-$PWD/target}/helix-tools/$(uname -m)-14.4/bin:$PATH"
        command -v rg >/dev/null || { echo 'Install ripgrep or build the fixture first.' >&2; exit 1; }
    fi
    run cargo fmt --all -- --check
    run cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
    run cargo test --locked --workspace --all-features
}

native() {
    run /usr/bin/python3 -I -B scripts/doc_lint.py
    run macos/System/test.sh
    run macos/Artifacts/Tests/verify.sh --headless
    run node macos/Browser/Tests/extension.mjs
    run /usr/bin/python3 -B macos/Browser/Tests/check.py --access
    run macos/Settings/test.sh
    run macos/Planner/Tests/verify.sh
}

usage='Usage: scripts/check.sh [--rust | --native]'
if (( $# > 1 )); then
    echo "$usage" >&2
    exit 2
fi
case "${1-}" in
    '') rust; native ;;
    --rust) rust ;;
    --native) native ;;
    -h|--help) echo "$usage" ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
