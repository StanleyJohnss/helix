#!/bin/bash
# Stable Rust uses libtest to reach private functions. The benchmark modules
# time their own batches and run only when explicitly selected.
set -euo pipefail
cd "$(dirname "$0")/.."
# A filter with no matches succeeds in libtest, even with a stale binary
# from another worktree. Require a measurement from every documented group.
cargo bench --locked -j 4 -p helix -p helix-documents -p helix-data \
    -p helix-cad -p helix-memory -- \
    --test --ignored --test-threads=1 --no-capture benchmarks:: |
    awk '
        { print }
        /^\{.*"benchmark":"/ {
            split($0, parts, /"benchmark":"/)
            split(parts[2], name, /[.]/)
            seen[name[1] "." name[2]] = 1
        }
        END {
            split("archive.copy_sync archive.recall_tail capture.first capture.unchanged " \
                  "history.window history.delta merge.separate merge.adjacent merge.conflict " \
                  "replay.full replay.16_hidden sheets.parse sheets.evaluate " \
                  "data.profile_csv data.profile_parquet data.sql_csv data.sql_parquet " \
                  "cad.evaluate cad.tessellate cad.stl cad.glb " \
                  "documents.word documents.slides sheets.xlsx_recalc sheets.xlsx_edit " \
                  "memory.search memory.selection", groups)
            for (group in groups) if (!(groups[group] in seen)) {
                print "No benchmark results for " groups[group] > "/dev/stderr"
                missing = 1
            }
            exit missing
        }
    '
