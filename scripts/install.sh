#!/bin/bash
# Explicitly move the local release. This does not start Helix or register any services.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || ( $# -eq 1 && "$1" != --check && "$1" != --undo ) ]]; then
    echo 'Usage: scripts/install.sh [--check | --undo]' >&2
    exit 2
fi
updater="${CARGO_TARGET_DIR:-"$PWD/target"}/release/helix-update"
if [[ ! -x "$updater" || -L "$updater" ]]; then
    echo 'Build Helix first with scripts/build.sh --release.' >&2
    exit 1
fi
exec /usr/bin/python3 -I -B desktop/package.py --install "$updater" "${1:-install}"
