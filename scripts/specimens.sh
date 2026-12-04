#!/bin/sh
# scripts/specimens.sh [NAME...]: renders every component (or the NAMEs)
# with examples/specimens into web/components/NAME.webp, the pictures on
# rayui.gizlet.io, and writes their sizes into web/index.html. Run it on a
# desktop with a display, and commit the pictures with the change whenever
# a component's look changes.
#
# Needs ImageMagick (magick on PATH). Pictures are taken in a 640×480
# window, which fits on any screen, and scaled to 1280×960: twice the R36S's
# pixels. A HiDPI display draws them at that size, so they stay sharp. Parts
# are trimmed to the component; whole screens are halved to 640×480.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/web/components

command -v magick >/dev/null || { echo "magick is not on PATH; install ImageMagick" >&2; exit 1; }
cd "$root"
cargo build --release --locked --example specimens
bin=$root/target/release/examples/specimens
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$out"

"$bin" --list | while read -r name kind; do
  if [ $# -gt 0 ]; then
    case " $* " in *" $name "*) ;; *) continue ;; esac
  fi
  shot=$tmp/$name.png
  RENDER=$name RAYUI_WINDOW=640x480 RAYUI_SCRIPT="wait:60,shot:$shot,quit" "$bin" </dev/null >/dev/null 2>&1 || true
  [ -f "$shot" ] || { echo "$name: no picture" >&2; exit 1; }
  # Every picture starts 1280×960, whatever the display's pixel density.
  magick "$shot" -resize 1280x960! "$shot"
  if [ "$kind" = screen ]; then
    magick "$shot" -resize 50% "$shot"
  else
    magick "$shot" -fuzz 1.5% -trim +repage -bordercolor '#121418' -border 28 "$shot"
  fi
  magick "$shot" -strip -quality 88 -define webp:method=6 "$out/$name.webp"
  echo "$name $(magick identify -format '%wx%h' "$out/$name.webp")"
done

# Each picture shows at half its pixels, the R36S's size; give the page
# those sizes so nothing moves as the pictures load.
"${PYTHON:-python3}" - "$root/web/index.html" "$out" <<'EOF'
import os, re, subprocess, sys
page, pictures = sys.argv[1], sys.argv[2]
html = open(page, encoding="utf-8").read()
def size(m):
    path = os.path.join(pictures, m.group(1) + ".webp")
    if not os.path.exists(path):
        return m.group(0)
    w, h = subprocess.check_output(["magick", "identify", "-format", "%w %h", path]).split()
    return f'src="components/{m.group(1)}.webp" width="{int(w) // 2}" height="{int(h) // 2}"'
html = re.sub(r'src="components/([\w-]+)\.webp"(?: width="\d+" height="\d+")?', size, html)
open(page, "w", encoding="utf-8").write(html)
EOF
echo "Pictures in $out"
