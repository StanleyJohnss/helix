#!/bin/bash
# Pass one optional source group first, then the usual swiftc arguments.
# Each check selects its target’s Swift language mode.
set -euo pipefail
macos="$(cd "$(dirname "$0")/.." && pwd)"
ui="$macos/UI"
palette=("$ui"/{Palette,Theme,Surfaces}.swift)
appearance=("${palette[@]}" "$ui"/{Appearance,Typography}.swift)
components=("${appearance[@]}" "$ui"/{Icons,Motion,Support}.swift)

case "$1" in
    --palette) shift; set -- "${palette[@]}" "$@" ;;
    --appearance) shift; set -- "${appearance[@]}" "$@" ;;
    --ui) shift; set -- "${components[@]}" "$@" ;;
    --markdown)
        shift
        set -- "${components[@]}" "$ui"/Markdown*.swift "$ui/Shelves.swift" "$macos/Workspace/Address.swift" "$@"
        ;;
    --workspace|--viewer)
        # Browser and Workspace depend on one another. Keep these clients in fixture mode.
        group=$1
        shift
        set -- -D HELIX_UI_TESTING "${components[@]}" "$macos"/Browser/*.swift "$macos"/Workspace/*.swift "$@"
        if [[ "$group" == --viewer ]]; then
            set -- "$macos/Transport.swift" "$macos"/System/{Services,WakeProtocol}.swift "$@"
        fi
        ;;
esac

exec xcrun swiftc -j 4 -enable-batch-mode \
    -target "$(uname -m)-apple-macosx14.4" -warnings-as-errors -parse-as-library "$@"
