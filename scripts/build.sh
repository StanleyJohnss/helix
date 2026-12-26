#!/bin/bash
# Build and sign a local bundle. This does not launch or register anything.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
export MACOSX_DEPLOYMENT_TARGET=14.4
arch=$(uname -m)
target=${CARGO_TARGET_DIR:-"$root/target"}
profile=debug
update=false
fixture=false
migrate=false
github=false
cargo_args=(--locked -p helix -p helix-worker -p helix-desktop -p helix-cli -p helix-updater --bins)
for arg in "$@"; do
    case "$arg" in
        --release)
            profile=release
            cargo_args+=(--release)
            ;;
        --fixture)
            fixture=true
            cargo_args+=(--features "helix/fixture helix-desktop/fixture helix-cli/fixture")
            ;;
        --timings)
            cargo_args+=(--timings)
            ;;
        --update)
            update=true
            ;;
        --github)
            github=true
            ;;
        --migrate-signing)
            migrate=true
            ;;
        *)
            echo 'Usage: scripts/build.sh [--release] [--fixture] [--update] [--timings] | --github | --migrate-signing' >&2
            exit 2
            ;;
    esac
done
build_target="$target"
if $github; then
    if $fixture || $migrate || [[ -n "${HELIX_UPDATE_FEED:-}" || "${HELIX_SIGN_IDENTITY:-}" == "-" ]]; then
        echo 'GitHub releases require Developer ID Application signing and the built-in GitHub feed.' >&2
        exit 2
    fi
    if ! /usr/bin/security find-identity -v -p codesigning | grep -F '"Developer ID Application:' >/dev/null; then
        echo 'No valid Developer ID Application identity found for GitHub distribution.' >&2
        exit 1
    fi
    export HELIX_SIGN_IDENTITY="${HELIX_SIGN_IDENTITY:-Developer ID Application}"
    update=github
    if [[ "$profile" == debug ]]; then
        profile=release
        cargo_args+=(--release)
    fi
elif $migrate; then
    if $fixture || $update || [[ ! -f "$root/.helix-local/update/installation.json" ]]; then
        echo 'Use --migrate-signing alone in the checkout that installed Helix.' >&2
        exit 2
    fi
    export HELIX_SIGN_IDENTITY="${HELIX_SIGN_IDENTITY:-Apple Development}"
    if [[ "$profile" == debug ]]; then
        profile=release
        cargo_args+=(--release)
    fi
elif $fixture; then
    # A fixture must never become a trusted client of the real wake helper.
    export HELIX_SIGN_IDENTITY=-
    build_target="$target/fixture"
elif [[ -f "$root/.helix-local/update/installation.json" && "$profile" == debug ]]; then
    # A user-installed copy always gets optimized updates, even with no arguments.
    profile=release
    cargo_args+=(--release)
fi

# Panic messages hold source paths. Keep the builder's home folder out of
# binaries that go to other people.
remap="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
if [[ "$profile" == release && -z "${RUSTFLAGS:-}${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    export CARGO_ENCODED_RUSTFLAGS="$remap"
fi

# Keep a standalone rg. Some Homebrew builds link PCRE2 from a path on the build host.
tools="$target/helix-tools/$arch-$MACOSX_DEPLOYMENT_TARGET"
rg_version=15.2.0
rg_notices="$tools/ripgrep-$rg_version-notices.txt"
# One built with other flags may still hold the builder's home folder.
rg_ready=false
if [[ -x "$tools/bin/rg" && -e "$rg_notices" && "$(cat "$tools/flags" 2>/dev/null)" == "$remap" ]]; then
    rg_ready=true
fi
if ! $rg_ready || [[ scripts/notices.py -nt "$rg_notices" ]]; then
    # A change to the license collector only needs the existing crate sources.
    registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"
    sources=("$registry"/*/"ripgrep-$rg_version/Cargo.toml")
    if ! $rg_ready || [[ ! -f "${sources[0]}" ]]; then
        CARGO_ENCODED_RUSTFLAGS="$remap" cargo install --locked --force ripgrep --version "$rg_version" \
            --root "$tools" --target-dir "$target/helix-tools/build"
        sources=("$registry"/*/"ripgrep-$rg_version/Cargo.toml")
    fi
    /usr/bin/python3 -I -B scripts/notices.py "${sources[0]}" "$rg_notices"
    printf '%s' "$remap" > "$tools/flags"
fi
# Keep function names in Cargo's output for matching crash reports. The packager
# strips the app copies just before signing, including for incremental builds.
if [[ "$profile" == release ]]; then
    cargo_args+=(--config 'profile.release.strip="debuginfo"')
fi
# Cargo watches each existing Swift input. Changing the list also catches additions
# without tracking the contents of Tests, Viewer or the browser extension.
printf -v HELIX_SWIFT_FILES '%s\n' macos/{UI,Settings,Artifacts,Planner,Browser,Workspace}/*.swift
export HELIX_SWIFT_FILES
cargo build "${cargo_args[@]}" --target-dir "$build_target"
/usr/bin/python3 -I -B scripts/notices.py Cargo.toml "$tools/THIRD-PARTY-NOTICES.txt"
standard=$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html
if [[ -e "$standard" ]]; then
    install -m 644 "$standard" "$tools/Rust-standard-library.html"
else
    rm -f "$tools/Rust-standard-library.html"
    echo "This Rust toolchain has no COPYRIGHT-library.html. Add it before sharing the app." >&2
fi

if $migrate; then
    exec /usr/bin/python3 -I -B desktop/migrate_signing.py "$build_target/$profile" "$tools"
fi
exec /usr/bin/python3 -I -B desktop/package.py "$build_target/$profile" "$tools" "$fixture" "$update"
