#!/bin/bash
# Pass one optional source group first, then the usual swiftc arguments.
# Each check selects its target’s Swift language mode.
set -euo pipefail
macos="$(cd "$(dirname "$0")/.." && pwd)"
ui="$macos/UI"
if [[ "$1" == --palette ]]; then
    shift
    set -- "$ui"/{Palette,Theme,BuiltInThemes,ThemeFile,Surfaces}.swift "$@"
fi

exec xcrun swiftc -j 4 \
    -target "$(uname -m)-apple-macosx14.4" -warnings-as-errors -parse-as-library "$@"
