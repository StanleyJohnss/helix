#!/bin/bash
# The CI jobs run the same groups individually. No group needs an active desktop.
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

deny() {
    run cargo deny --workspace --locked check -W unmaintained --hide-inclusion-graph --show-stats
}

smoke() {
    export HELIX_FUZZ_SEEDS="${HELIX_FUZZ_SEEDS:-200}"
    export CARGO_PROFILE_TEST_OPT_LEVEL="${CARGO_PROFILE_TEST_OPT_LEVEL:-0}"
    run scripts/fuzz.sh
}

native() {
    run /usr/bin/python3 -I -B scripts/doc_lint.py
    run /usr/bin/python3 -B scripts/eval/test_eval.py Numbers
    run /usr/bin/python3 -B -m unittest discover -s scripts -p 'test_*.py'
    run node macos/Browser/Tests/extension.mjs
    for check in macos/UI/Tests/check-*.sh macos/{Settings,System}/test.sh \
                 macos/Planner/Tests/verify.sh; do
        run "$check"
    done
    run macos/Artifacts/Tests/verify.sh --headless
    run macos/Workspace/Tests/check-terminal.sh
    run /usr/bin/python3 -B macos/Browser/Tests/check.py --access
    run /usr/bin/python3 -B macos/Browser/Tests/check.py
}

fixture() {
    local started=$SECONDS
    run scripts/build.sh --fixture --release --timings
    run /usr/bin/python3 -I -B scripts/build_report.py "$((SECONDS - started))"
    # Workspace scenarios require a visible window or the general pasteboard.
    for check in macos/Workspace/Tests/check-*.sh; do
        run "$check" --compile-only
    done
    run /usr/bin/python3 -B scripts/eval/test_eval.py
    run /usr/bin/python3 -B scripts/recovery.py
    run /usr/bin/python3 -B scripts/load.py --service-only --agents 1
    run /usr/bin/python3 -B scripts/payload_audit.py
    run /usr/bin/python3 -B scripts/soak.py --series deleted --cycles 20 --sample-every 5
    run /usr/bin/python3 -B scripts/soak.py --faults --cycles 4 --seed 7
}

usage='Usage: scripts/check.sh [--fast | --full | --rust | --native | --fixture | --deny | --smoke]'
if (( $# > 1 )); then
    echo "$usage" >&2
    exit 2
fi
case "${1:---fast}" in
    --fast) rust; native ;;
    --full) rust; native; deny; smoke; fixture ;;
    --deny) deny ;;
    --smoke) smoke ;;
    --rust) rust ;;
    --native) native ;;
    --fixture) fixture ;;
    -h|--help) echo "$usage" ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
