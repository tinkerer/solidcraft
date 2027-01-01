#!/usr/bin/env bash
# Builds standalone packages of one game for several systems: the player cross-compiled per
# system, then `solidcraft-cli game build --target native --os OS --arch ARCH --player ...`.
# See docs/game-engine/wiki/build.md ("Standalone packages" and "Other systems").
#
#   scripts/package-game-cross.sh GAME OUT [TARGET...]
#
# GAME    a game folder (holding game.json) or a built .scgame
# OUT     where the packages go: OUT/<os>-<arch>/ (the package folder, its .zip and, with EMBED=1,
#         the one-file form) and OUT/web/
# TARGET  linux-x86_64 linux-aarch64 windows-x86_64 windows-aarch64 macos-x86_64 macos-aarch64 web
#         (default: linux-x86_64 windows-x86_64 web)
#
# Environment:
#   SOLIDCRAFT_CLI   the CLI to pack with (default: target/release/solidcraft-cli, built if missing)
#   EMBED=1          also write the one-file form of each native package
#   CARGO_TARGET_DIR as usual
#
# What each system needs on a Linux machine:
#   linux-x86_64     nothing more (on an x86_64 host)
#   linux-aarch64    rustup target add aarch64-unknown-linux-gnu; apt install gcc-aarch64-linux-gnu
#   windows-x86_64   rustup target add x86_64-pc-windows-gnu; apt install gcc-mingw-w64-x86-64
#   windows-aarch64  a Windows machine (MSVC): cargo build --release -p solidcraft-player
#   macos-*          a Mac (xcode-select --install; rustup target add aarch64-apple-darwin
#                    x86_64-apple-darwin), or osxcross with a macOS SDK you are licensed to use
#                    (o64-clang / oa64-clang on PATH). Apple's SDK cannot be shipped with SolidCraft.
#   web              rustup target add wasm32-unknown-unknown and a wasm-bindgen CLI (see
#                    scripts/build-player-web.sh)
# The player links no C libraries of its own on Windows and macOS; on Linux it needs a Vulkan or
# GL driver at run time, and X11 or Wayland.
set -euo pipefail
game="${1:?usage: scripts/package-game-cross.sh GAME OUT [TARGET...]}"
out="${2:?usage: scripts/package-game-cross.sh GAME OUT [TARGET...]}"
shift 2
targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=(linux-x86_64 windows-x86_64 web)
root="$(cd "$(dirname "$0")/.." && pwd)"
tdir="${CARGO_TARGET_DIR:-$root/target}"
cli="${SOLIDCRAFT_CLI:-}"
if [ -z "$cli" ]; then
  cli="$tdir/release/solidcraft-cli"
  [ -x "$cli" ] || cargo build --release -p solidcraft-cli --manifest-path "$root/Cargo.toml"
fi
embed=()
[ "${EMBED:-0}" = 1 ] && embed=(--embed)
host_os="$(uname -s)"
failed=()

need() { # need TOOL WHAT
  command -v "$1" >/dev/null 2>&1 || { echo "  missing $1: $2" >&2; return 1; }
}
has_target() {
  rustup target list --installed 2>/dev/null | grep -qx "$1" || { echo "  missing Rust target: rustup target add $1" >&2; return 1; }
}

for t in "${targets[@]}"; do
  echo "== $t"
  if [ "$t" = web ]; then
    if has_target wasm32-unknown-unknown && bash "$root/scripts/build-player-web.sh" "$tdir/player-web" >/dev/null; then
      "$cli" game build "$game" --target web --player "$tdir/player-web" --out "$out/web" || failed+=("$t")
    else
      failed+=("$t")
    fi
    continue
  fi
  os="${t%-*}"
  arch="${t#*-}"
  exe=solidcraft-player
  linker_var=""
  linker=""
  case "$os" in
    linux)
      triple="$arch-unknown-linux-gnu"
      if [ "$arch" != "$(uname -m)" ]; then
        linker="$arch-linux-gnu-gcc"
        need "$linker" "apt install gcc-$arch-linux-gnu" || { failed+=("$t"); continue; }
      fi ;;
    windows)
      triple="$arch-pc-windows-gnu"
      exe=solidcraft-player.exe
      if [ "$arch" != x86_64 ]; then
        echo "  build windows-$arch on a Windows machine: cargo build --release -p solidcraft-player, then --player <it>" >&2
        failed+=("$t"); continue
      fi
      linker="x86_64-w64-mingw32-gcc"
      need "$linker" "apt install gcc-mingw-w64-x86-64" || { failed+=("$t"); continue; } ;;
    macos)
      triple="$arch-apple-darwin"
      if [ "$host_os" != Darwin ]; then
        linker="$([ "$arch" = aarch64 ] && echo oa64-clang || echo o64-clang)"
        need "$linker" "osxcross with a macOS SDK, or run this script on a Mac" || { failed+=("$t"); continue; }
      fi ;;
    *) echo "  unknown target $t" >&2; failed+=("$t"); continue ;;
  esac
  has_target "$triple" || { failed+=("$t"); continue; }
  if [ -n "$linker" ]; then
    linker_var="CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_LINKER"
    env "$linker_var=$linker" cargo build --release -p solidcraft-player --target "$triple" --manifest-path "$root/Cargo.toml" || { failed+=("$t"); continue; }
  else
    cargo build --release -p solidcraft-player --target "$triple" --manifest-path "$root/Cargo.toml" || { failed+=("$t"); continue; }
  fi
  "$cli" game build "$game" --target native --os "$os" --arch "$arch" --player "$tdir/$triple/release/$exe" \
    --out "$out/$os-$arch" "${embed[@]}" || failed+=("$t")
done

ls -la "$out"/*/*.zip 2>/dev/null || true
if [ ${#failed[@]} -gt 0 ]; then
  echo "not packed: ${failed[*]} (see the messages above for what each needs)" >&2
  exit 1
fi
