# SolidCraft web + ProPanes widget

This fork embeds the [ProPanes](https://github.com/tinkerer/propanes) feedback
widget in the web app (`apps/solidcraft-web/index.html`). The widget is loaded
same-origin from `/propanes/widget/propanes.js` and posts to
`/propanes/api/v1/feedback`, so whatever serves `dist/web` must also proxy
`/propanes/` to a ProPanes server.

`serve.mjs` does both (static site + reverse proxy, WebSockets included) with no
dependencies, and `solidcraft-web.service` runs it under systemd. The hosted
instance is `https://propanes-vm-sc.myworkbench.ai` (VM port 3088, ProPanes on
the same VM at :3001).

Build and run:

```sh
cd apps/solidcraft-web && trunk build --release --public-url ./ && cd ../..
PORT=3088 node packaging/propanes/serve.mjs
```

The app key in the script tag identifies the "SolidCraft" application in that
ProPanes instance; change `data-app-key` to point the widget elsewhere.

## Publishing Play data with a model

Open the model in the staged web release, press Play, stop, then Save As a
`.sc` file. The design contains the cached physics data and can be opened
from disk or published on another host using the same build.

To publish a model on the Workbench, the Python 3 Playwright publisher runs
those steps in Chromium and transfers the resulting cache entries to the original
design archive. It writes the result atomically and preserves the source model's
other entries. The output may be the served model itself.

```sh
python packaging/propanes/bake-play.py http://localhost:3088/ /models/tracked-loader.sc dist/web/models/tracked-loader.sc
```

Assemblies with at least 16 moving bodies also save a table of the measured
volumes, centroids and inertia tensors in `cache/play-mass.bin`. On reopening,
Play validates the evaluated geometry and moving-body membership before it
restores the table. A matching table skips the measurement stage, including
encoding individual solids for lookup. An absent, stale or damaged table is
rebuilt during normal Play preparation.

The publisher also copies the checked initial world recipe from
`cache/play-world.bin`. Fresh sessions restore the saved mesh fits and collider
placements in batches. A change to model geometry, placement, gravity, contact
materials, or collision settings makes Play prepare a matching world again.

Rebake after updating the model or web build. Files without compatible data use
normal Play preparation. Older hosted designs can still use their matching
`.sc.play` file until their next save.
