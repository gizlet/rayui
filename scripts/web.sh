#!/bin/sh
# scripts/web.sh [OUT]: builds the gallery for the browser with emscripten
# into OUT (web/dist by default): index.html, gallery.js, gallery.wasm and the
# components' pictures from web/components.
#
# Needs emscripten (emcc on PATH) and the Rust target wasm32-unknown-emscripten.
# The page runs single-threaded, so it can be served by any static host,
# GitHub Pages included.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/web/dist}
target=wasm32-unknown-emscripten

command -v emcc >/dev/null || { echo "emcc is not on PATH; install emscripten" >&2; exit 1; }
# raylib-sys builds raylib with these and refuses to build without them; Rust
# links with emcc, which reads them too.
# bindgen reads raylib.h for wasm: give it emscripten's headers, not the host's.
sysroot=$(em-config CACHE)/sysroot
export BINDGEN_EXTRA_CLANG_ARGS_wasm32_unknown_emscripten="--sysroot=$sysroot -isystem $sysroot/include"
export EMCC_CFLAGS="-O3 -sUSE_GLFW=3 -sGL_ENABLE_GET_PROC_ADDRESS=1 -sALLOW_MEMORY_GROWTH=1 -sSTACK_SIZE=1048576"

cd "$root"
# The controls come from gizlet-input on the page, through gizlet-device-input's emscripten library.
input=$(cargo metadata --locked --format-version=1 --filter-platform "$target" | "${PYTHON:-python3}" -c \
  'import json, sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "gizlet-device-input"))')
cargo rustc --release --locked --target "$target" --example gallery -- \
  -C link-arg=--js-library -C "link-arg=$(dirname "$input")/web/src/emscripten.js"
mkdir -p "$out"
cp "target/$target/release/examples/gallery.js" "target/$target/release/examples/gallery.wasm" "$out/"
# The page shows the version in Cargo.toml, and the components' pictures.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
sed "s/{{version}}/$version/g" web/index.html > "$out/index.html"
mkdir -p "$out/components"
cp web/components/*.webp "$out/components/"
echo "Built $out"
