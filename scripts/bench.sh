#!/bin/sh
# Stable Rust uses libtest to reach private functions. The benchmark modules
# time their own batches and run only when explicitly selected.
set -eu
cd "$(dirname "$0")/.."
exec cargo bench --locked -j 4 -p helix -p helix-documents -- \
    --test --ignored --test-threads=1 --no-capture benchmarks::
