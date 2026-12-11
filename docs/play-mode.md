# Play mode: gravity and solid-body contact

**Play** (ASSEMBLE › MOTION, `play.start`) plays an assembly as rigid bodies in
real time. Components that are not grounded fall under gravity, land on each
other and on the grounded parts, slide with friction and come to rest; joints
keep them together, joint limits stop them and motion links couple them. The
design does not change: **Stop** (or Esc, `play.stop`) shows it as it was.

`motion.simulate` integrates the same model exactly and without contact, and is
the one to ask for a run's numbers. Play is for watching a design move and for
moving it by hand.

## What moves and what it touches

- Each rigid group of components (the groups `assembly.mass_properties` lists)
  is one body, with the mass and inertia of its bodies' materials.
- Grounded components, components fixed to them and bodies in the root
  component do not move: they are the ground, and parts collide with their own
  triangles, hollows included.
- A moving part collides as convex pieces that follow its hollows (`shapes:
  "pieces"`, the default) or as its convex hull (`shapes: "hull"`, quicker to
  start).
- Parts that start deep in each other (a pin modelled in its hole) never touch
  during play; `play.start` lists them as `ignored_pairs`.
- With no grounded solid to land on, a floor is added under the lowest point of
  the design (`floor`).

## Collision materials

Pass `contact_materials` to `play.start` or `play.prepare` to set contact
properties for this run. Keys are the physical material names used by
`material.assign`. Each entry applies to moving and grounded bodies with
that material, including bodies within the same rigid group.

```json
{"command":"play.start","params":{"contact_materials":{"Steel":{"friction":0.3,"restitution":0.15}}}}
```

Both coefficients are dimensionless. Friction ranges from 0 (frictionless)
to 10. Restitution controls elasticity along the contact normal, from 0 (no
rebound) to 1 (return the closing speed). Each contact uses the arithmetic
mean of the two surfaces' friction values and of their restitution values.
Unlisted materials and the automatic floor use the run's top-level
`friction` and `restitution`, which default to 0.6 and 0.05.

## In the window

When you press **Play**, the preparation panel shows the current step and its
item count, including mass measurements and collider fits. **Cancel** or Esc
returns to editing. Once Play starts, Editor View shows the assembly's joint
symbols and origins as it moves. Press **Stop** to select and edit geometry again.

Once Play starts in the web editor, use **Save** or **Save As** to keep the
preparation inside the `.sc` design. The file carries mass and inertia
measurements, fitted moving colliders, welded ground collision meshes, and the
pairs of bodies that overlap in the starting pose. A matching browser build
can reuse them on another computer. It restores collider geometry in short
slices while the CAD model opens. Changing geometry, starting poses, or physics
options invalidates the affected results. The simulation clock starts fresh.
A host can prepare the downloadable design ahead of time using the
[hosting guide](../packaging/propanes/README.md#publishing-play-data-with-a-model).

The full web editor also keeps mass measurements and fitted moving colliders
in browser storage. These survive a reload even if you haven't saved the design.
Clearing site data removes this browser copy. Embedded views and browsers
without storage can compute missing results as needed.

While playing, a panel at the top of the view pauses, restarts and stops
play and lists the joints:

- **Drag a part** to pull it by a spring at the point you took. An off-center grab damps spin while held. Release lets the part move freely.
- **Shift+drag a part**: its held joints reach for the pointer together, the
  way dragging a jointed part does in Assemble mode, and their motors take them
  there against gravity and contact.
- **Hold** powers a joint where it is; **Free** lets it go. Hold **+** or **−**
  to drive it while the button is down.

The joints a design's motion studies key start held, so a machine stands as
designed until you drive it (`powered`).

## Game View

In Game View, right-drag to orbit the camera about its target, middle-drag to
pan, and scroll to zoom. Left-drag still grabs a part. **Joint controls** opens
the full joint list. On the tracked loader, hold a key to drive the corresponding
joint and release it to hold its position.

| Keys | Loader control |
|---|---|
| W / S | Travel forward / backward along the design's rail, with the two sprockets following the saved Travel study |
| A / D | Slew the upper carriage |
| I / K | Extend / retract the boom cylinders |
| J / L | Extend / retract the stick cylinder |
| U / O | Extend / retract the tilt cylinder |
| R / F | Extend / retract the grapple cylinder |

Game View lights the saved body colours, metallic finishes and roughness with
the studio environment. **Use simple shading** selects the lighter shader.
For mapped parts, bind surfaces in a render setup named **Game**. Play uses
32 × 32 previews of the saved base colour, roughness, metallic and normal maps
with each occurrence's planar projection. The projection moves with its part.
Embed images in the design with `render.surface.import` for the standard web build.
Built-in surface maps require a build with the bundled render library.
Safe graphics uses simple shading. While the simulation runs, Game View draws
at canvas resolution and uses the moving camera's ambient occlusion sample count.

Choose **Game View** while Play prepares, or press **Game View** in the Play panel. Scripts can open the full viewport directly with `play.start {"game":true}`. Press and drag a
visible moving part to pull it from the point under the pointer. Shift-drag
to articulate its powered joints. A grounded surface can occlude a moving part.
Dragging empty space leaves the selection alone. **Editor View** brings the
workspace back with the simulation still running.

The LOD button sets the allowed screen-space error for repeated meshes. Smaller values keep more
detail. Larger values use coarser geometry sooner. The renderer groups body
spans by motion and spatial extent so it can skip offscreen or subpixel groups.

**Contact pressure** displays the peak nominal pressure at sampled contact
locations. Hover a marker for the body, occurrence ID, local coordinates, peak
normal force, pressure and time. The scale runs from zero to the largest peak
in the current run. Pause to inspect a moving part. The samples move with it.

```json
{"command":"play.view","params":{"game":true,"lod_px":2.0,"contact_map":true}}
```

## From a script or an agent

```json
{"command":"play.start","params":{}}
{"command":"play.step","params":{"seconds":0.016}}
{"command":"play.drive","params":{"joint":"Boom","rate":20}}
{"command":"play.grab","params":{"occurrence":"Log","point":[0,0,120]}}
{"command":"play.drag","params":{"to":[200,0,300]}}
{"command":"play.release","params":{}}
{"command":"play.reach","params":{"occurrence":"Grapple","point":[900,0,400],"to":[700,150,250]}}
{"command":"play.state","params":{}}
{"command":"play.stop","params":{}}
```

For a large design, call `play.prepare` with the same settings as `play.start`.
It measures bodies, builds collision shapes and installs colliders over multiple
calls. When it returns `ready: true`, `play.start` reuses that work. The Play
panel shows progress and accepts cancellation between preparation steps. A
single expensive geometry operation can still delay the next frame.

Angles are degrees, distances millimetres, efforts N·m and N. `play.state`
answers each group's frame and each joint's values, and which parts touch.

## Try the collision samples

Open **Falling Shapes** or **Concave Shapes** on the Start page, then press
**Play**. Turn on **Contact pressure** in the Play panel and hover over a
marker to read the load on that part. Pause to inspect a collision, or let the
parts settle and inspect their peak loads afterwards. Press **Stop** to return
the parts to their starting positions.

| Sample | What to watch |
| --- | --- |
| Falling Shapes | The lower blue cube lands flat. The offset yellow cube hits it and tips. The spheres roll away until the walls catch them. Each moving shape has a convex exterior. |
| Concave Shapes | Each orange or yellow ring falls around a peg. The blue, purple and pink balls enter the green cup and load its inner floor. The rings and cup are moving colliders with hollows. |

### Replay an impact and read the force

Run these commands from the repository root. They build the same designs as
the gallery and record two seconds of play with 2 ms solver steps.

```sh
cargo build --release -p solidcraft-cli
cli=target/release/solidcraft-cli
"$cli" run examples/play-falling-shapes.json --save target/falling.sc --quiet
"$cli" run examples/play-concave-shapes.json --save target/cup.sc --quiet
"$cli" run examples/play-convex-contacts.json --in target/falling.sc --results --json-out target/falling-contacts.json --quiet
"$cli" run examples/play-concave-contacts.json --in target/cup.sc --results --json-out target/cup-contacts.json --quiet
```

Each replay calls `play.state` with `{"contacts":true}` at 0.1 s and 2.0 s.
The first reading catches the convex solids in free fall. The second reading
retains the peak loads from their earlier impacts. To inspect the five
highest loads in the second reading, run

```sh
jq '.[4].contacts | sort_by(-.peak_n) | .[:5] |
    map({occurrence, body, local_mm, world_mm, peak_time, peak_n, current_n, peak_mpa})' target/falling-contacts.json
```

For each sample on a solid, `local_mm` locates the loaded region on that
object and `world_mm` locates that point at the object’s current pose. `peak_n` is the highest normal
force recorded there. Play obtains the force by dividing normal impulse by
the solver step, so keep the step fixed when comparing impacts.
`peak_time` is the simulation time of the peak in seconds and
`current_n` is the most recent load. For a joint panel, `play.state` accepts `{"compact":true}` to omit
body poses and touching pairs. It can still return contact samples.
The map estimates contact pressure in
MPa by distributing the load over a nominal 100 mm² patch. Its values describe
surface loading. Calculating internal stress requires a material and
deformation model. Play keeps up to 2,048 loaded regions per run. A true
`contacts_truncated` flag means more regions were struck after the map filled.

### Compare a single hull with convex pieces

Repeat the cup replay using the *same design* with the convex-hull recipe.

```sh
"$cli" run examples/play-convex-contacts.json --in target/cup.sc --results --json-out target/cup-hull.json --quiet
jq '.[4].touching' target/cup-contacts.json target/cup-hull.json
```

With convex pieces, the rings descend around the 130 mm pegs and the balls
rest inside the 80 mm cup. Their centres are around 26 mm above the ground
because the cup floor is 10 mm thick and each ball has a 16 mm radius. With
one hull per moving solid, a ball hits the surface spanning the rim and can
roll off onto the slab. Compare the `local_mm` coordinates of the cup's peak
loads to see which surfaces carried the impact.

Decomposition uses a grid 48 cells across the part. Thin walls can close over
in the collider. This sample uses 25 mm walls on its 140 mm cup.

## Limits

Contact is solved by [Rapier](https://rapier.rs) (Apache-2.0) in single
precision at a fixed step, fast enough to play and not a substitute for
`motion.simulate`'s tolerances. Bodies are rigid; scaled or mirrored occurrences
touch nothing; springs, dampers and joint friction set for `motion.simulate` are
not applied yet.

During startup the viewport shows the current preparation stage and item count. Cancel returns to the editor. Grounded groups still collide, and only moving groups require mass and inertia measurements. Identical collision meshes share a fitted shape.

For an assembly with at least 16 moving bodies, start Play once, stop, and save
the design as a binary `.sc` file. Reopening it restores the assembly’s mass
and inertia table when the evaluated geometry and moving bodies still match.
The binary design also stores an initial physics world in `cache/play-world.bin`.
A matching world restores cooked collision shapes, collider placements, body and
joint definitions, and the contact exclusions for the starting pose. The editor
reconnects these to the current design and allocates session-local physics handles.
A missing or incompatible world takes the normal preparation path. Stop and Save
As writes the bake without saving the vehicle’s driven position.
