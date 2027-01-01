# Games built with SolidCraft

Three example games for the SolidCraft game engine ([GameEngine.md](../GameEngine.md)). Every
object in them is a real SolidCraft design: parametric, with physical materials, and for the
vehicles and buildings that move, an assembly with joints.

| Folder | Game |
|---|---|
| `brickyard/` | Brick-breaker: paddle, ball, bricks, arena |
| `iron-tread/` | Tank combat: heavy and light tank, boulder, bunker, tank trap |
| `foundry-front/` | Real-time strategy: harvester, light tank, factory with a crane, refinery, power plant, resource node |

Each game's `models/` holds:

- `<name>.sc`: the design, saved by SolidCraft
- `src/<name>.json`: the command script that builds it (`solidcraft-cli run src/<name>.json --save <name>.sc`)
- `thumbs/<name>.png`: an iso picture drawn by `solidcraft-cli snapshot`
- `manifest.json`: each design's mass, centre of mass, bounding box, materials, components and joints, as SolidCraft measured them

`tools/build_models.py` writes the scripts, builds the designs and checks them (closed bodies,
no interference, joint limits inside the free travel, drives that move what they should).
How to run it and the numbers: [docs/game-engine/wiki/cad-assets.md](../docs/game-engine/wiki/cad-assets.md).
