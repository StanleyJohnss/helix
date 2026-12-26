#!/bin/bash
# Stable Rust uses libtest to reach private functions. The benchmark modules
# time their own batches and run only when explicitly selected.
set -euo pipefail
cd "$(dirname "$0")/.."
# A filter with no matches succeeds in libtest, even with a stale binary
# from another worktree. Require a measurement from every documented group.
cargo bench --locked -j 4 -p helix -p helix-documents -- \
    --test --ignored --test-threads=1 --no-capture benchmarks:: |
    awk '
        { print }
        /^\{.*"benchmark":"/ {
            split($0, parts, /"benchmark":"/)
            split(parts[2], name, /[.]/)
            seen[name[1]] = 1
        }
        END {
            split("archive capture history merge replay sheets", groups)
            for (group in groups) if (!(groups[group] in seen)) {
                print "No benchmark results for " groups[group] > "/dev/stderr"
                missing = 1
            }
            exit missing
        }
    '
