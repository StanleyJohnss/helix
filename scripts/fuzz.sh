#!/bin/sh
# Seeded fuzzing of the parsers that read untrusted input.
#
#   scripts/fuzz.sh [gmail|documents|cad|cad-schema|data|calendar|provider|extensions|updater|worker|merge|ipc|transport|markdown ...]
#
# With no name it runs all targets. HELIX_FUZZ_SEEDS sets how many cases each one
# runs and HELIX_FUZZ_START the first; each target has its own default count.
# A panic, crash or hang names its seed. To replay it, pass that seed as
# HELIX_FUZZ_START with HELIX_FUZZ_SEEDS=1. IPC cases share a service in blocks
# of 500, so start an IPC replay at the multiple of 500 below the seed.
set -eu
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- gmail documents cad cad-schema data calendar provider extensions updater worker merge ipc transport markdown
# Optimized enough for large runs; debug assertions and overflow checks stay.
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export CARGO_PROFILE_TEST_OPT_LEVEL="${CARGO_PROFILE_TEST_OPT_LEVEL:-2}"
seeds="$(mktemp "${TMPDIR:-/tmp}/helix-fuzz-seed.XXXXXXXX")"
trap 'rm -f "$seeds"' EXIT
# The Rust targets write each seed there before running it.
rust() {
    : >"$seeds"
    HELIX_FUZZ_SEED_FILE="$seeds" cargo test --locked "$@" "$filter" -- --ignored --nocapture || {
        if read -r seed <"$seeds"; then
            echo "$target: failed at seed $seed; replay with HELIX_FUZZ_START=$seed HELIX_FUZZ_SEEDS=1" >&2
        fi
        exit 1
    }
}
for target in "$@"; do
    filter=fuzz_
    case "$target" in
        gmail) rust -p helix-gmail ;;
        documents|cad|cad-schema|data|calendar) rust -p "helix-$target" --test fuzz ;;
        provider|extensions|updater|worker) rust -p "helix-$target" --lib ;;
        merge) filter=fuzz_merge_lines; rust -p helix --features fixture --bin helix-service ;;
        ipc)
            filter=fuzz_ipc_requests
            cargo build --locked -p helix-worker
            rust -p helix --features fixture --bin helix-service ;;
        transport) macos/Tests/fuzz-transport.sh ;;
        markdown) macos/UI/Tests/fuzz-markdown.sh ;;
        *) echo "unknown target: $target" >&2; exit 2 ;;
    esac
done
