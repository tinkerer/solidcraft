# Physics sandbox (demo)

[Physics bridge](../physics.md) · [wiki home](../Home.md)

`games/physics-sandbox`: a yard where two CAD assemblies run on physics joints, with loose crates to knock over. It is a demo of the [physics bridge](../physics.md) in the player, not a game with a score.

## Status

First version (2027-01-01), on branch `game/physics-games`. Every part is a real SolidCraft design built from command scripts (`games/tools/physics_sandbox.py`), and its joints come from the designs' CAD joints. Headless tests in the player drive the crane, lift a crate, fire the trebuchet and check that the stacks stand. It has not been played in a browser yet: the branch has not been through a web build.

## How to play

| Key | Does |
|---|---|
| J / L (or Left / Right) | Slew the crane |
| I / K (or Up / Down) | Luff the jib up and down |
| U / O | Lower and raise the hook |
| G | Grab the crate under the hook, or let it go |
| T (or Space) | Let the trebuchet's arm go |
| R | Reload the trebuchet: it levels the arm, puts the stone back and cocks again |
| C | Change camera: the yard, the crane, the trebuchet |

## Design

### Files

- `games/tools/physics_sandbox.py`: the five designs as SolidCraft command scripts. These are the crane (4 components, joints Slew, Luff and Hoist), the trebuchet (3 components, joints Arm pivot and Counterweight hinge), a 0.5 m crate, a 0.3 m stone ball and the yard slab. Built by `games/tools/build_models.py --only physics-sandbox/...` into `models/*.sc`, with `models/manifest.json` and thumbnails.
- `games/tools/physics_sandbox_game.py`: writes `game.json` and `materials/*.json`. It reads every joint's origin, axis and limits from the manifest, so moving a joint in the design moves it in the game.
- `scripts/crane.ts`, `scripts/trebuchet.ts`, `scripts/stone.ts`, `scripts/sandbox.ts`: the behaviours.

### Assemblies as pivots on scene joints

Each assembly is built as a rig of objects, the same way as [Iron Tread's](iron-tread.md) tanks:
- The root holds a static body.
- Under it, a **pivot object** sits on each CAD joint's origin. The pivot has a dynamic body and a `joint` component (see [scene joints](../physics.md#scene-joints)) with the CAD joint's kind, axis and limits.
- The part's mesh hangs under its pivot, offset by minus the joint origin.
- The colliders are boxes. For these shapes they are exact, and they need no bake.

The physics bridge links each pivot to the nearest body above it (the crane's jib to its tower, the hook to the jib), so the chain is the assembly's joint tree.

- **Crane**: `crane.ts` runs the three joints as velocity motors (`physics.driveJoint`). A held key sets a rate. Rate 0 brakes the motor, which holds the joint against gravity.
  - Grab: G adds a `fixed` joint from the nearest crate (within 0.9 m of the hook plate) to the hook pivot, with `setComponent`. Pressing G again sets `enabled: false`.
- **Trebuchet**: `trebuchet.ts` walks the arm to its cocked angle (-0.33 rad) with a joint motor, at most 0.5 rad/s, so the stone stays in its tray. T frees the joint (`physics.freeJoint`). The 813 kg counterweight then drops on its own hinge, the arm swings up to its 75° limit, and the stone, a free dynamic body, flies on. Nothing in the script throws it.
- **Crates**: dynamic boxes stacked 10 mm apart, so they settle onto each other without overlapping.
  - Four towers stand round the crane.
  - A staggered wall stands 16 m behind the trebuchet, in its line of fire: the arm throws toward -X, over its own frame.
- `stone.ts` reports `stone_hit` (crates) and `stone_landed` (the ground, with the distance) from the bridge's collision events.
- `sandbox.ts` counts crates that have come down and moves the camera.

Masses come from the designs (manifest `mass_kg`). Friction and restitution come from each object's game material's `cad_material`: Steel, Concrete, Pine and Granite.

## How to try it

```
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/p2
# Rebuild the designs (needs a solidcraft-cli with the game commands), then the game
SOLIDCRAFT_CLI=/home/azureuser/sc-bin/solidcraft-cli-game python3 games/tools/build_models.py --build --only physics-sandbox/crane
python3 games/tools/physics_sandbox_game.py           # --check: fail if stale
# Headless: stacks stand, crane joints, a crate lifted and dropped, the trebuchet's throw
cargo test -p solidcraft-player physics_sandbox
# Play natively
cargo run -p solidcraft-player -- games/physics-sandbox
```

## Progress log

### 2027-01-01

- Added the five designs, the game generator, the four behaviours and the materials.
- Added three headless tests in `apps/solidcraft-player/src/tests.rs`:
  - `physics_sandbox_stacks_stand_and_the_crane_runs_on_joint_motors`;
  - `physics_sandbox_crane_lifts_a_crate`;
  - `physics_sandbox_trebuchet_throws_the_stone_into_the_wall`.

## Open questions

- The crane's hoist is a slider, not a rope, so the load cannot swing. A rope would be a chain of short bodies, or a distance joint, which the bridge does not have yet.
- The trebuchet's sling is missing: the stone leaves the tray when the arm stops. A real sling would need a rope.
