#!/usr/bin/env bash
# Redraw the pictures in docs/ that the README shows.
#
# The terminal screens in them are drawn with PaperTerm's own code by the test
# `readme_screens`. Chrome then sets them in glass over a wallpaper
# (tools/readme-pictures.html) and saves each picture as WebP.
#
# A redrawn picture is not always the same file as the last one: Chrome does
# not draw every rounded edge the same way each time, which can move a few
# pixels along the rim of the glass. The lettering is in the system's own
# font, so on another system it will look a little different.
set -euo pipefail
cd "$(dirname "$0")/.."

chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
[ -x "$chrome" ] || {
  echo "set CHROME to a Chrome or Chromium program" >&2
  exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

PAPERTERM_TEST_DUMP="$work" cargo test --quiet readme_screens
for name in landscape dark keyboard sizes; do
  tools/dump2png.py "$work"/readme-"$name"-*.rgb565 "$work/$name.png"
done
cp tools/readme-pictures.html "$work/"

# A page that cuts the picture out of a screenshot and hands it back as WebP.
cat > "$work/webp.html" <<'PAGE'
<!DOCTYPE html><meta charset="utf-8"><pre id="out"></pre><script>
  const size = new URLSearchParams(location.search);
  const shot = new Image();
  shot.onload = () => {
    const canvas = document.createElement("canvas");
    canvas.width = size.get("w");
    canvas.height = size.get("h");
    canvas.getContext("2d").drawImage(shot, 0, 0);
    document.getElementById("out").textContent = canvas.toDataURL("image/webp", 0.9);
  };
  shot.src = "shot.png";
</script>
PAGE

# Chrome without a window, drawing in software (steadier than the graphics
# card) and with a profile of its own each time. It can fail to start now and
# then, so it gets three tries; what it prints is passed on only from the try
# that worked.
headless() {
  local try profile
  for try in 1 2 3; do
    profile=$(mktemp -d "$work/profile.XXXXXX")
    if "$chrome" --headless=new --disable-gpu --user-data-dir="$profile" --no-first-run \
      --disable-extensions --hide-scrollbars --allow-file-access-from-files \
      --virtual-time-budget=8000 "$@" < /dev/null > "$work/printed" 2> /dev/null; then
      rm -rf "$profile"
      cat "$work/printed"
      return 0
    fi
    rm -rf "$profile"
  done
  echo "Chrome did not run" >&2
  return 1
}

# Each picture: the section's name in the page, and its width and height there.
mkdir "$work/pictures"
while read -r name width height; do
  # The picture is drawn at twice its size, for sharp screens. Chrome's page
  # is a little shorter than its window, so the window is taller than the
  # picture and the picture is cut out of what Chrome saves.
  rm -f "$work/shot.png"
  headless --force-device-scale-factor=2 --default-background-color=00000000 \
    --window-size="$width,$((height + 200))" --screenshot="$work/shot.png" \
    "file://$work/readme-pictures.html#$name" > /dev/null
  headless --dump-dom "file://$work/webp.html?w=$((width * 2))&h=$((height * 2))" |
    sed -n 's/.*data:image\/webp;base64,\([A-Za-z0-9+\/=]*\).*/\1/p' |
    base64 --decode > "$work/pictures/$name.webp"
  [ -s "$work/pictures/$name.webp" ] || {
    echo "could not draw $name" >&2
    exit 1
  }
done <<'LIST'
hero 860 782
nav-install 98 52
nav-features 142 52
nav-using 104 52
nav-settings 108 52
nav-building 108 52
nav-releases 112 52
card-folio 412 222
card-landscape 412 222
card-eink 412 222
card-sizes 412 222
card-keyboard 412 222
card-terminal 412 222
screens 860 400
sizes 860 256
LIST

# Only now, with every picture drawn, are the ones in docs/ replaced.
mkdir -p docs
cp "$work"/pictures/*.webp docs/
echo "redrawn: $(ls "$work/pictures" | wc -l | tr -d ' ') pictures in docs/"
