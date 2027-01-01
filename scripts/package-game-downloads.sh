#!/usr/bin/env bash
# Packs games as downloads and writes a page that lists them: for each game a native package for
# this machine (zip and one-file form) and a web zip, each checked by running the packed game
# headless first. See docs/game-engine/wiki/build.md ("Downloads").
#
#   scripts/package-game-downloads.sh OUT GAME...
#
# GAME is a game folder (holding game.json) or a built .scgame. Environment:
#   SOLIDCRAFT_CLI            the CLI (default: solidcraft-cli on PATH)
#   SOLIDCRAFT_PLAYER_NATIVE  the native player to pack (default: solidcraft-player on PATH)
#   SOLIDCRAFT_PLAYER_WEB     the web player folder; without it no web zips are made
#   FRAMES                    headless frames each package must run (default 120)
set -euo pipefail
out="${1:?usage: scripts/package-game-downloads.sh OUT GAME...}"
shift
[ $# -gt 0 ] || { echo "usage: scripts/package-game-downloads.sh OUT GAME..." >&2; exit 2; }
cli="${SOLIDCRAFT_CLI:-$(command -v solidcraft-cli || true)}"
player="${SOLIDCRAFT_PLAYER_NATIVE:-$(command -v solidcraft-player || true)}"
web="${SOLIDCRAFT_PLAYER_WEB:-}"
frames="${FRAMES:-120}"
[ -x "$cli" ] || { echo "no solidcraft-cli (set SOLIDCRAFT_CLI)" >&2; exit 1; }
[ -x "$player" ] || { echo "no solidcraft-player (set SOLIDCRAFT_PLAYER_NATIVE)" >&2; exit 1; }
mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
rows="$work/rows.jsonl"
: > "$rows"
failed=()
for g in "$@"; do
  key="$(basename "${g%.scgame}")"
  echo "== $key"
  # A copy, so the bake cache does not land in the source folder.
  src="$g"
  if [ -d "$g" ]; then
    src="$work/src/$key"
    mkdir -p "$src"
    cp -a "$g/." "$src/"
  fi
  native="$work/$key/native"
  if ! "$cli" game build "$src" --target native --embed --player "$player" --out "$native" > "$work/$key.native.json"; then
    failed+=("$key"); continue
  fi
  zip="$(jq -r .zip "$work/$key.native.json")"
  single="$(jq -r .single_file "$work/$key.native.json")"
  # The package must play from a fresh unzip, through its launcher, before it is offered.
  check="$work/$key/check"
  mkdir -p "$check"
  (cd "$check" && python3 -I -c 'import sys, zipfile, os
z = zipfile.ZipFile(sys.argv[1])
for i in z.infolist():
    p = z.extract(i)
    m = (i.external_attr >> 16) & 0o777
    if m: os.chmod(p, m)' "$zip")
  launcher="$(jq -r .launcher "$work/$key.native.json")"
  top="$(basename "${zip%.zip}")"
  if ! "$check/$top/$launcher" --headless --frames "$frames" > "$work/$key.report.json"; then
    echo "  $key: the unzipped package did not run" >&2
    failed+=("$key"); continue
  fi
  "$single" --headless --frames 2 > /dev/null || { echo "  $key: the one-file form did not run" >&2; failed+=("$key"); continue; }
  cp "$zip" "$single" "$out/"
  webzip=""
  if [ -n "$web" ] && "$cli" game build "$src" --target web --player "$web" --out "$work/$key/web" > "$work/$key.web.json"; then
    webzip="$(jq -r .zip "$work/$key.web.json")"
    cp "$webzip" "$out/"
    webzip="$(basename "$webzip")"
  fi
  jq -c --arg key "$key" --arg zip "$(basename "$zip")" --arg single "$(basename "$single")" --arg web "$webzip" \
    --argjson zipb "$(stat -c %s "$zip")" --argjson singleb "$(stat -c %s "$single")" --slurpfile rep "$work/$key.report.json" \
    '{key: $key, name, version, os, arch, zip: $zip, zip_bytes: $zipb, single: $single, single_bytes: $singleb, web: $web,
      objects: $rep[0].objects, draws: $rep[0].draws, steps: $rep[0].steps}' "$work/$key.native.json" >> "$rows"
done

python3 -I - "$rows" "$out/index.html" <<'PY'
import html, json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
def mb(n): return f"{n / 1048576:.1f} MB"
cards = []
for r in rows:
    e = {k: html.escape(str(v)) for k, v in r.items()}
    web = f'<a href="{e["web"]}">Web ({e["web"]})</a> · unzip and serve the folder over HTTP' if r["web"] else ""
    cards.append(f"""<section><h2>{e['name']} <small>{e['version']}</small></h2>
<p class="dim">{e['os']} {e['arch']} · checked headless after unzipping: {e['steps']} steps, {e['objects']} objects, {e['draws']} parts drawn</p>
<ul><li><a href="{e['zip']}">{e['zip']}</a> ({mb(r['zip_bytes'])}): unzip, then run <code>./play.sh</code></li>
<li><a href="{e['single']}">{e['single']}</a> ({mb(r['single_bytes'])}): one file; <code>chmod +x</code> it and run it</li>
{f'<li>{web}</li>' if web else ''}</ul></section>""")
page = f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>SolidCraft games: downloads</title>
<style>
:root{{color-scheme:dark}}body{{margin:0 auto;max-width:860px;padding:24px;background:#16181c;color:#e6e8eb;font:15px/1.5 system-ui,sans-serif}}
a{{color:#f0a070}}section{{background:#20232a;border:1px solid #2f333c;border-radius:8px;padding:4px 18px;margin:14px 0}}
h2 small,.dim{{color:#9aa1ab;font-weight:normal}}code{{background:#2a2e36;padding:1px 5px;border-radius:4px}}
</style></head><body>
<h1>SolidCraft games: downloads</h1>
<p>Standalone packages of the games made with SolidCraft's game engine. Every object in them is a CAD design, baked into the game.
Each Linux package holds the player, the game (<code>game.scgame</code>), an icon and a launcher. The one-file form is the player with the game inside.
Other systems: see <code>scripts/package-game-cross.sh</code>. Play in the browser: <a href="../play/">/game/play/</a>.</p>
<p class="dim">Linux needs a Vulkan or OpenGL driver and X11 or Wayland. Options: <code>--headless --frames N</code> runs without a window and prints a JSON report.</p>
{''.join(cards)}
</body></html>
"""
open(sys.argv[2], "w").write(page)
print(f"wrote {sys.argv[2]} with {len(rows)} games")
PY
ls -la "$out"
if [ ${#failed[@]} -gt 0 ]; then
  echo "not packed: ${failed[*]}" >&2
  exit 1
fi
