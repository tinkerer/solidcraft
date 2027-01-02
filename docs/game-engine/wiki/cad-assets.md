# CAD assets for the games

Workstream 11 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md) · games: [Brickyard](games/brickyard.md), [Iron Tread](games/iron-tread.md), [Foundry Front](games/foundry-front.md)

`games/*/models`: the real CAD designs (tanks, paddles, factories) built with SolidCraft itself.

## Status

Done for v0 (2027-01-01): 15 designs for the three games, built headlessly by `solidcraft-cli` from
committed command scripts, with materials, joints, measured mass properties and thumbnails. Every
design passes the build checks below. Branch `game/cad-assets`.

## Design

**Built by SolidCraft, from scripts.** Each design is a command script (`games/<game>/models/src/<name>.json`,
the `{"commands": [...]}` shape `solidcraft-cli run` and the MCP `batch` tool take), and the saved
design next to it (`games/<game>/models/<name>.sc`). The scripts are written by a small generator,
[`games/tools/`](../../../games/tools/) (Python, standard library only), which works out every world
point (wheel centres, track outline, trunnion, crane rails) from a handful of sizes and then runs the
CLI. No mesh is hand-made: hulls are profiles extruded and shelled to their armour thickness, turrets
are plan outlines chamfered and shelled, tracks are bands around the wheels, the cooling tower is a
hyperboloid wall revolved, rocks are lofts of irregular sections.

**Axes and units.** Millimetres, +X forward, +Y left, +Z up, the ground at Z = 0 (a vehicle's tracks or
tyres touch it). The Brickyard ball is centred on the origin; the other Brickyard parts stand on Z = 0.
`game-core` divides by `MM_PER_M` when it places a model in a scene.

**Materials are physical.** Every body has a SolidCraft material, so `assembly.mass_properties` gives real
masses: Steel 7.85, Aluminum 2.7 and Glass 2.5 g/cm³ are built in; the scripts define Rubber 1.15,
Concrete 2.4 and Granite 2.7 (`material.create`) where they use them. Each body also has an appearance
(colour and metal-roughness), which the material workstream can map to its PBR surfaces.

**Assemblies.** Moving parts are components joined by real joints; the base component is grounded.

- *Tanks* (heavy, light, and Foundry Front's light tank): Hull (grounded; hull, track guards),
  Turret on **Turret yaw** (revolute about +Z, free), Gun on **Gun pitch** (revolute about -Y so a positive
  angle raises the muzzle; heavy -8 to 20 deg, light -10 to 20 deg), per side a Track (rigid to the hull),
  a toothed drive Sprocket, an Idler and 6 (heavy) or 5 (light) Road wheels (steel disc and rubber tyre),
  each on a revolute about +Y. Motion links tie every road wheel and the idler to its side's sprocket at
  the ratio of their radii, so driving `Sprocket L` turns the whole left running gear at one track speed.
  The light tank is the same builder at other sizes (`tanks.LIGHT`: shorter hull, 5 wheels, 30 mm
  aluminium armour, 76 mm gun).
- *Harvester*: Chassis (grounded; frame, cab, glass, drum arms), Hopper on **Hopper tip** (revolute about
  -Y at its rear lower edge, 0 to 50 deg, tips to the rear), Collector drum on **Drum spin**, 6 wheels on
  revolutes, all linked 1:1 to `Wheel L1`.
- *Factory*: Building (grounded; slab, hall, crane rails), Crane bridge on **Bridge travel** (slider along X),
  Crane trolley on **Trolley travel** (slider along Y, on the bridge), Crane hook on **Hook lift** (slider
  along Z). The hook hangs free: no rope is modelled, the game can draw one.

**Bills of materials.** The assemblies' component trees are what the ERP workstream reads (`assembly.bom`):
`assembly.bom` on the heavy tank gives 21 rows (hull, turret, gun, 2 tracks, 2 sprockets, 2 idlers, 12 road wheels), a
harvester 9.

**Checks.** `build_models.py --build` runs, for every design: `assembly.mass_properties`, `joint.list`,
`inspect.measure`, the full `inspect.interference`, `joint.find_limits` for every joint with limits, and a
drive test (`joint.drive` then `joint.list`). It stops with what failed unless every body is closed, no two
bodies interfere (and the check is complete), there are no joint conflicts, every limit lies inside the
free travel, every driven joint reads back the value it was driven to, every linked joint equals ratio x
driver, and, for the assemblies, the counts of joints, links and components are the planned ones.

## API

What other workstreams read:

- `games/<game>/models/<name>.sc`: the design. In `game_core::CadModel`, `design` is relative to the game
  folder (`models/heavy-tank.sc`), `part` can name one component (`Turret`, `Gun`) and `keep_joints: true`
  keeps the joints below as game joints.
- `games/<game>/models/manifest.json`: per design `mass_kg`, `center_of_mass_mm`, `bbox_mm`, `size_mm`,
  `bodies`, `mass_by_material_kg`, `components` (name, mass, bodies), `joints` (name, type, the two
  occurrences, origin, axis, limits and unit), `motion_links` (driver, driven, ratio), `fixed`,
  `free_travel` and `drive_test`. Units: mm and kg. The joint names are the ones to bind game input to:
  `Turret yaw`, `Gun pitch`, `Sprocket L`/`Sprocket R` (tracks), `Hopper tip`, `Drum spin`, `Bridge travel`,
  `Trolley travel`, `Hook lift`.
- `games/<game>/models/thumbs/<name>.png`: 480 x 320 iso pictures (`solidcraft-cli snapshot`), for menus
  and the editor's asset browser.

## How to try it

```sh
# rebuild every design, its checks, thumbnail and manifest (about 12 minutes on a debug CLI here)
export SOLIDCRAFT_CLI=/path/to/solidcraft-cli        # or have solidcraft-cli on PATH
python3 games/tools/build_models.py --build
python3 games/tools/build_models.py --build --only iron-tread/heavy-tank   # one design
python3 games/tools/build_models.py                  # only write the scripts
python3 games/tools/build_models.py --table          # the tables below, from the manifests

# one design by hand
solidcraft-cli run games/iron-tread/models/src/heavy-tank.json --save /tmp/tank.sc
solidcraft-cli snapshot --in games/iron-tread/models/heavy-tank.sc --out /tmp/tank.png --view iso

# Brickyard parts are parametric in the design itself: other sizes without the generator
solidcraft-cli run --in games/brickyard/models/brick.sc --param BL=90 --save /tmp/brick-long.sc
solidcraft-cli eval --in games/brickyard/models/paddle.sc --param PL=160
```

Parameters: paddle `PL PW PH PE PR` (length, depth, height, corner radius, rim round); ball `BD`; brick
`BL BW BH BC` (length, depth, height, chamfer); arena `AW AD WT WH FT`. A changed brick keeps its chamfers
(BL = 90: 14 faces, 102.3 g) and a changed paddle its rounds (PL = 160: 160.4 g). The assemblies are
parametric through the generator (`games/tools/tanks.py` `HEAVY`, `LIGHT`, `SCOUT`; the builders in
`iron_tread.py` and `foundry_front.py`), because their joint origins are world points.

## Measured

Mass, size and materials as SolidCraft measured them (from the manifests; regenerate with `--table`).

### brickyard

| Design | Mass | Size X x Y x Z (mm) | Bodies | Materials (kg) | Joints | Thumbnail |
|---|---|---|---|---|---|---|
| [arena](../../../games/brickyard/models/arena.sc) | 29.5 kg | 860 x 1,030 x 50 | 4 | Concrete 30 | none | ![arena](../../../games/brickyard/models/thumbs/arena.png) |
| [ball](../../../games/brickyard/models/ball.sc) | 17.0 g | 16 x 16 x 16 | 1 | Steel 0.0 g | none | ![ball](../../../games/brickyard/models/thumbs/ball.png) |
| [brick](../../../games/brickyard/models/brick.sc) | 68.0 g | 60 x 24 x 20 | 1 | Concrete 100.0 g | none | ![brick](../../../games/brickyard/models/thumbs/brick.png) |
| [paddle](../../../games/brickyard/models/paddle.sc) | 119.0 g | 120 x 24 x 16 | 1 | Aluminum 100.0 g | none | ![paddle](../../../games/brickyard/models/thumbs/paddle.png) |

### iron-tread

| Design | Mass | Size X x Y x Z (mm) | Bodies | Materials (kg) | Joints | Thumbnail |
|---|---|---|---|---|---|---|
| [boulder](../../../games/iron-tread/models/boulder.sc) | 10.81 t | 2,524 x 2,148 x 1,500 | 1 | Granite 10,809 | none | ![boulder](../../../games/iron-tread/models/thumbs/boulder.png) |
| [bunker](../../../games/iron-tread/models/bunker.sc) | 45.65 t | 5,000 x 4,000 x 2,200 | 1 | Concrete 45,651 | none | ![bunker](../../../games/iron-tread/models/thumbs/bunker.png) |
| [heavy-tank](../../../games/iron-tread/models/heavy-tank.sc) | 46.92 t | 10,158 x 3,660 x 2,520 | 36 | Rubber 343, Steel 46,577 | 18 moving, 2 rigid, 14 links | ![heavy-tank](../../../games/iron-tread/models/thumbs/heavy-tank.png) |
| [light-tank](../../../games/iron-tread/models/light-tank.sc) | 11.98 t | 7,366 x 2,800 x 1,920 | 32 | Aluminum 2,679, Rubber 159, Steel 9,147 | 16 moving, 2 rigid, 12 links | ![light-tank](../../../games/iron-tread/models/thumbs/light-tank.png) |
| [tank-trap](../../../games/iron-tread/models/tank-trap.sc) | 1.28 t | 1,562 x 1,562 x 1,247 | 1 | Steel 1,282 | none | ![tank-trap](../../../games/iron-tread/models/thumbs/tank-trap.png) |

iron-tread/heavy-tank joints (origin and axis in the design's frame, mm; free travel from `joint.find_limits`):

| Joint | Type | Parts | Origin | Axis | Limits | Free travel |
|---|---|---|---|---|---|---|
| Turret yaw | revolute | Hull / Turret | [-250.0, 0.0, 1620.0] | [0.0, 0.0, 1.0] | free |  |
| Gun pitch | revolute | Turret / Gun | [1230.0, 0.0, 1950.0] | [0.0, -1.0, 0.0] | -8 to 20 deg | -21.7 to 23.01 |
| Sprocket L | revolute | Hull / Sprocket L | [-3224.0, 1490.0, 667.8] | [0.0, 1.0, 0.0] | free |  |
| Idler L | revolute | Hull / Idler L | [3235.0, 1490.0, 623.8] | [0.0, 1.0, 0.0] | free |  |
| Road wheel L1 (and 5 more, along X) | revolute | Hull / Road wheel L1 | [-2400.0, 1490.0, 443.8] | [0.0, 1.0, 0.0] | free |  |
| Sprocket R | revolute | Hull / Sprocket R | [-3224.0, -1490.0, 667.8] | [0.0, 1.0, 0.0] | free |  |
| Idler R | revolute | Hull / Idler R | [3235.0, -1490.0, 623.8] | [0.0, 1.0, 0.0] | free |  |
| Road wheel R1 (and 5 more, along X) | revolute | Hull / Road wheel R1 | [-2400.0, -1490.0, 443.8] | [0.0, 1.0, 0.0] | free |  |

iron-tread/light-tank joints (origin and axis in the design's frame, mm; free travel from `joint.find_limits`):

| Joint | Type | Parts | Origin | Axis | Limits | Free travel |
|---|---|---|---|---|---|---|
| Turret yaw | revolute | Hull / Turret | [-100.0, 0.0, 1400.0] | [0.0, 0.0, 1.0] | free |  |
| Gun pitch | revolute | Turret / Gun | [965.6, 0.0, 1665.0] | [0.0, -1.0, 0.0] | -10 to 20 deg | -23.01 to 23.01 |
| Sprocket L | revolute | Hull / Sprocket L | [-2351.5, 1150.0, 552.1] | [0.0, 1.0, 0.0] | free |  |
| Idler L | revolute | Hull / Idler L | [2362.5, 1150.0, 513.1] | [0.0, 1.0, 0.0] | free |  |
| Road wheel L1 (and 4 more, along X) | revolute | Hull / Road wheel L1 | [-1750.0, 1150.0, 363.1] | [0.0, 1.0, 0.0] | free |  |
| Sprocket R | revolute | Hull / Sprocket R | [-2351.5, -1150.0, 552.1] | [0.0, 1.0, 0.0] | free |  |
| Idler R | revolute | Hull / Idler R | [2362.5, -1150.0, 513.1] | [0.0, 1.0, 0.0] | free |  |
| Road wheel R1 (and 4 more, along X) | revolute | Hull / Road wheel R1 | [-1750.0, -1150.0, 363.1] | [0.0, 1.0, 0.0] | free |  |

### foundry-front

| Design | Mass | Size X x Y x Z (mm) | Bodies | Materials (kg) | Joints | Thumbnail |
|---|---|---|---|---|---|---|
| [factory](../../../games/foundry-front/models/factory.sc) | 1,245.79 t | 26,000 x 18,000 x 9,300 | 7 | Concrete 1,061,323, Steel 184,467 | 3 moving, 0 rigid, 0 links | ![factory](../../../games/foundry-front/models/thumbs/factory.png) |
| [harvester](../../../games/foundry-front/models/harvester.sc) | 14.16 t | 8,990 x 2,800 x 3,200 | 19 | Aluminum 296, Glass 154, Rubber 2,185, Steel 11,522 | 8 moving, 0 rigid, 5 links | ![harvester](../../../games/foundry-front/models/thumbs/harvester.png) |
| [light-tank](../../../games/foundry-front/models/light-tank.sc) | 11.98 t | 7,366 x 2,800 x 1,920 | 32 | Aluminum 2,679, Rubber 159, Steel 9,147 | 16 moving, 2 rigid, 12 links | ![light-tank](../../../games/foundry-front/models/thumbs/light-tank.png) |
| [power-plant](../../../games/foundry-front/models/power-plant.sc) | 4,008.35 t | 30,000 x 20,000 x 30,300 | 8 | Concrete 3,809,398, Steel 198,950 | none | ![power-plant](../../../games/foundry-front/models/thumbs/power-plant.png) |
| [refinery](../../../games/foundry-front/models/refinery.sc) | 616.93 t | 22,000 x 16,000 x 20,300 | 10 | Concrete 383,040, Steel 233,890 | none | ![refinery](../../../games/foundry-front/models/thumbs/refinery.png) |
| [resource-node](../../../games/foundry-front/models/resource-node.sc) | 18.79 t | 4,280 x 3,575 x 3,300 | 8 | Glass 2,003, Granite 16,790 | none | ![resource-node](../../../games/foundry-front/models/thumbs/resource-node.png) |

foundry-front/factory joints (origin and axis in the design's frame, mm; free travel from `joint.find_limits`):

| Joint | Type | Parts | Origin | Axis | Limits | Free travel |
|---|---|---|---|---|---|---|
| Bridge travel | slider | Building / Crane bridge | [0.0, 0.0, 6400.0] | [1.0, 0.0, 0.0] | -10300 to 10300 mm | -10399.99 to 10399.99 |
| Trolley travel | slider | Crane bridge / Crane trolley | [0.0, 0.0, 7300.0] | [0.0, 1.0, 0.0] | -6350 to 6350 mm | -6899.96 to 6899.96 |
| Hook lift | slider | Crane trolley / Crane hook | [0.0, 0.0, 3200.0] | [0.0, 0.0, 1.0] | -3000 to 2200 mm | -3199.96 to 3199.96 |

foundry-front/harvester joints (origin and axis in the design's frame, mm; free travel from `joint.find_limits`):

| Joint | Type | Parts | Origin | Axis | Limits | Free travel |
|---|---|---|---|---|---|---|
| Hopper tip | revolute | Chassis / Hopper | [-3300.0, 0.0, 1400.0] | [0.0, -1.0, 0.0] | 0 to 50 deg | -0.0 to 206.49 |
| Drum spin | revolute | Chassis / Collector drum | [5200.0, 0.0, 600.0] | [0.0, 1.0, 0.0] | free |  |
| Wheel L1 (and 2 more, along X) | revolute | Chassis / Wheel L1 | [2700.0, 1150.0, 650.0] | [0.0, 1.0, 0.0] | free |  |
| Wheel R1 (and 2 more, along X) | revolute | Chassis / Wheel R1 | [2700.0, -1150.0, 650.0] | [0.0, 1.0, 0.0] | free |  |

Foundry Front's light tank has the same joints as Iron Tread's light tank.

Checks passed by every design in the last full run (2027-01-01): all bodies closed, 0 interferences
with a complete check, no joint conflicts, limits inside free travel, drives and links read back exactly
(heavy tank: `Sprocket L` 90 deg turns road wheels L1-L6 to 80 deg and `Idler L` to 96 deg; harvester:
`Wheel L1` 90 deg turns all six wheels 90 deg).

## Progress log

- 2027-01-01: Added the generator (`games/tools/`), the 15 command scripts and their designs, thumbnails
  and manifests; checks for closed bodies, interference, joint conflicts, limits against
  `joint.find_limits`, drives and motion links. Fixed what the checks found on the way: the factory's crane
  trolley cut into the roof (crane lowered 800 mm), harvester drum arms overlapped the bumper, refinery pipes
  touching tank walls defeated the interference boolean (now 50 mm clear), the power plant's boiler house
  overlapped the turbine hall, the harvester weighed 99 t with solid blocks (now shelled plate, 14 t), motion
  link ratios were rounded to 3 digits (wheels drifted 0.01 deg per 90).

## Needs from others

- **build** ([build.md](build.md)): bake these `.sc` files; the manifest lists the moving components and
  joint names a baked prefab needs. The tanks have 36 and 32 bodies; their tracks are single bands meant to
  be drawn with a scrolling texture, not simulated link by link.
- **physics** ([physics.md](physics.md)): the joints are plain revolutes and sliders with limits in degrees
  and millimetres; the track bands are rigid to the hull, so a tank drives on its track colliders
  (sprocket speed gives the track speed).
- **materials** ([materials.md](materials.md)): Rubber, Concrete and Granite are design-local materials
  (`material.create`), not built-in ones; map them by name.
- **erp** ([erp.md](erp.md)): read the BOM from each unit's components (`assembly.bom`).

## Open questions

- Should SolidCraft ship Rubber, Concrete and Granite as built-in materials? The games define them per design.
- The tank tracks are one solid band per side (5.8 t each on the heavy tank, about right for steel track).
  A linked track (one component per shoe on a path) would look better in close-ups but costs about 90
  bodies per side.
- Thumbnails leave out the Game View's lighting; a path-traced render (`solidcraft-cli render`) would look
  better in menus but takes minutes per design on this VM.
