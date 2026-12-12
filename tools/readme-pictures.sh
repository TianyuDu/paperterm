#!/usr/bin/env bash
# Redraw the pictures in docs/ that the README shows. The test `readme_screens`
# draws them with PaperTerm's own code; this turns what it saves into PNGs.
set -euo pipefail
cd "$(dirname "$0")/.."

dumps=$(mktemp -d)
trap 'rm -rf "$dumps"' EXIT
PAPERTERM_TEST_DUMP="$dumps" cargo test --quiet readme_screens

mkdir -p docs
for name in landscape dark keyboard; do
  tools/dump2png.py "$dumps"/readme-"$name"-*.rgb565 docs/"$name".png --frame
done
tools/dump2png.py "$dumps"/readme-sizes-*.rgb565 docs/sizes.png
echo "redrawn: $(ls docs/*.png | tr '\n' ' ')"
