#!/usr/bin/env bash
# Builds the standalone web player into a folder that `solidcraft-cli game build --target web`
# can use as its player (docs/game-engine/wiki/player.md).
#
#   scripts/build-player-web.sh OUT_DIR
#
# Needs the wasm32-unknown-unknown target and a wasm-bindgen CLI of the same version as the
# wasm-bindgen crate in Cargo.lock (trunk downloads one to ~/.cache/trunk). wasm-opt is used when
# it is found.
set -euo pipefail
out="${1:?usage: scripts/build-player-web.sh OUT_DIR}"
root="$(cd "$(dirname "$0")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
version="$(grep -A1 '^name = "wasm-bindgen"$' "$root/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)"
bindgen="$(command -v wasm-bindgen || true)"
if [ -z "$bindgen" ] || ! "$bindgen" --version | grep -q "$version"; then
  bindgen="$HOME/.cache/trunk/wasm-bindgen-$version/wasm-bindgen"
fi
[ -x "$bindgen" ] || { echo "no wasm-bindgen $version (install it, or run trunk once)" >&2; exit 1; }
cargo build --release --target wasm32-unknown-unknown -p solidcraft-player --manifest-path "$root/Cargo.toml"
mkdir -p "$out"
"$bindgen" --target web --no-typescript --out-name solidcraft_player --out-dir "$out" \
  "$target/wasm32-unknown-unknown/release/solidcraft-player.wasm"
opt="$(command -v wasm-opt || ls "$HOME"/.cache/trunk/wasm-opt-*/bin/wasm-opt 2>/dev/null | head -1 || true)"
if [ -n "$opt" ]; then
  "$opt" -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --strip-debug \
    "$out/solidcraft_player_bg.wasm" -o "$out/solidcraft_player_bg.wasm"
fi
cp "$root/apps/solidcraft-player/web/index.html" "$root/apps/solidcraft-player/web/env.js" "$root/apps/solidcraft-player/web/README.md" "$out/"
ls -la "$out"
