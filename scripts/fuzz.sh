#!/bin/sh
# Seeded fuzzing of the parsers that read untrusted input.
#
#   scripts/fuzz.sh [gmail|documents|ipc|transport|markdown ...]
#
# With no name it runs all five. HELIX_FUZZ_SEEDS sets how many cases each one
# runs and HELIX_FUZZ_START the first; each target has its own default count.
# A panic, crash or hang names its seed. To replay it, pass that seed as
# HELIX_FUZZ_START with HELIX_FUZZ_SEEDS=1. IPC cases share a service in blocks
# of 500, so start an IPC replay at the multiple of 500 below the seed.
set -eu
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- gmail documents ipc transport markdown
# Optimized enough for large runs; debug assertions and overflow checks stay.
export CARGO_PROFILE_TEST_OPT_LEVEL="${CARGO_PROFILE_TEST_OPT_LEVEL:-2}"
for target in "$@"; do
    case "$target" in
        gmail) cargo test --locked -p helix-gmail fuzz_ -- --ignored --nocapture ;;
        documents) cargo test --locked -p helix-documents --test fuzz -- --ignored --nocapture ;;
        ipc)
            cargo build --locked -p helix-worker
            cargo test --locked -p helix --features fixture --bin helix-service fuzz_ -- --ignored --nocapture ;;
        transport) macos/Tests/fuzz-transport.sh ;;
        markdown) macos/UI/Tests/fuzz-markdown.sh ;;
        *) echo "unknown target: $target" >&2; exit 2 ;;
    esac
done
