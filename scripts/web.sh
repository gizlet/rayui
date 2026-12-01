#!/bin/sh
# scripts/web.sh [OUT]: builds the gallery for the browser with emscripten
# into OUT (web/dist by default): index.html, gallery.js and gallery.wasm.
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
export EMCC_CFLAGS="-O3 -sUSE_GLFW=3 -sGL_ENABLE_GET_PROC_ADDRESS=1 -sALLOW_MEMORY_GROWTH=1 -sSTACK_SIZE=1048576 -sEXPORTED_FUNCTIONS=_main,_rayui_virtual_button"

cd "$root"
cargo build --release --locked --target "$target" --example gallery
mkdir -p "$out"
cp "target/$target/release/examples/gallery.js" "target/$target/release/examples/gallery.wasm" web/index.html "$out/"
echo "Built $out"
