#!/bin/sh
# Renders the coil and packs logo/Helix.icns. The files the app ships in assets/macos are not touched.
set -e
cd "$(dirname "$0")"
pids=""
for j in coil light dark small-light small-dark; do node render-coil.mjs $j & pids="$pids $!"; done
for p in $pids; do wait "$p"; done
set_dir=$(mktemp -d)/Helix.iconset; mkdir "$set_dir"
size() { sips -z "$2" "$2" "$1" --out "$set_dir/$3" >/dev/null; }
size icon-small-light.png 16 icon_16x16.png;   size icon-small-light.png 32 icon_16x16@2x.png
size icon-small-light.png 32 icon_32x32.png;   size icon-light.png 64 icon_32x32@2x.png
size icon-light.png 128 icon_128x128.png;      size icon-light.png 256 icon_128x128@2x.png
size icon-light.png 256 icon_256x256.png;      size icon-light.png 512 icon_256x256@2x.png
size icon-light.png 512 icon_512x512.png;      cp icon-light.png "$set_dir/icon_512x512@2x.png"
iconutil -c icns "$set_dir" -o Helix.icns
