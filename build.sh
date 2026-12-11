#!/usr/bin/env bash
# Build PaperTerm for the tablet and stage the AppLoad bundle in dist/paperterm.
set -euo pipefail
cd "$(dirname "$0")"

TARGET=aarch64-unknown-linux-gnu

# Keep this machine's folder names out of the program: without this, the
# panic messages of every dependency carry the full path it was built from.
# The most specific prefix goes last, because the last match wins.
remap=(
  "--remap-path-prefix=$HOME=/home"
  "--remap-path-prefix=$PWD=/paperterm"
  "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
)
CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; echo "${remap[*]}")
export CARGO_ENCODED_RUSTFLAGS

# cargo-zigbuild cross-compiles without a separate aarch64 toolchain.
if command -v cargo-zigbuild >/dev/null; then
  cargo zigbuild --release --target "$TARGET"
else
  cargo build --release --target "$TARGET"
fi

./make-bundle.sh
