# SolidCraft web player

The standalone game player (`apps/solidcraft-player`) built for the browser: wasm-bindgen
`--target web` output named `solidcraft_player.js` and `solidcraft_player_bg.wasm`, and a page
(`index.html`) that imports it, and `env.js`: the wasm imports one host function,
`env.__rquickjs_host_now_us` (the script engine's clock), which the page's import map points at
`env.js`. A page of your own must carry the same import map. `solidcraft-cli game build --target web` copies this folder next
to the game's `game.scgame` and `player.json` (give `--player <this folder>` or set
`SOLIDCRAFT_PLAYER_WEB`).

Which game the page plays: `?game=URL` (a `.scgame` or a `player.json`), else `player.json`
beside the page, else the built-in demo (`?demo` forces it). `?renderer=flat` uses the simple
renderer instead of the PBR one.

Keys the game does not bind: P pause, `.` single step while paused, `[` `]` time scale, `\` back
to 1.

Build it (from the repository root; `scripts/build-player-web.sh` does all of this):

    cargo build --release --target wasm32-unknown-unknown -p solidcraft-player
    wasm-bindgen --target web --no-typescript --out-name solidcraft_player \
      --out-dir <out> <target>/wasm32-unknown-unknown/release/solidcraft-player.wasm
    wasm-opt -Oz <out>/solidcraft_player_bg.wasm -o <out>/solidcraft_player_bg.wasm   # optional
    cp apps/solidcraft-player/web/{index.html,env.js,README.md} <out>/

See docs/game-engine/wiki/player.md.
