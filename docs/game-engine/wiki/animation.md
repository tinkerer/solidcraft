# Joints and animation

Workstream `animation-api` of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

Joints kept from CAD assemblies, driven by behaviours, and keyframed animation clips that move
objects, joints, material parameters and HUD text. It lives in `crates/game-core`
(`joint.rs`, `animation.rs`), with the TypeScript and Rust API in [scripting](scripting.md), the
nodes in [logic-graphs](logic-graphs.md), and the timeline bar and keys in the [player](player.md).

## Status

In review (2027-01-01) on branch `game/animation-api`: joints, clips, blending, events, seek and
the timeline bar work and are tested headless; the game renderer and the physics bridge still
have to read joint poses (see "Needs from others").

## Design

### Joints

- An object's joints are its `joints` custom component (`game_core::Joints`): one `Joint` per
  kept assembly joint, with the fixed data of the `BakedJoint` (name, kind, parent and child part
  paths, frame, limits) and the running state: `value`, `target`, `speed`, `velocity`.
- The joint frame is in the parent part's frame and its +Z is the axis. `revolute` and
  `cylindrical` joints turn the child about it (radians), `slider` joints move it along it
  (metres). `rigid`, `ball` and `planar` joints keep a value but move nothing.
- Values are clamped to the limits. `drive(target, speed)` moves the joint toward the target at
  `speed` per second (0: in one step) during `AnimationSystem`'s step; `set(value)` places it now
  and ends the drive. The drive is kinematic; the physics bridge may read `target` and `speed` and
  drive a motor instead.
- Where the joints come from: a game can write the component by hand, or the player gives every
  object whose `cad_model` has `keep_joints` the joints of its baked design
  (`AnimationSystem::with_joints(design, Joints::from_baked(model))`), spawned objects included.
- `Joints::part_transforms(model)` gives every baked part's placement for the current values,
  joints chained from the root (a barrel on a turret follows the turret). The player's frame
  extraction draws parts with it, so a turning turret shows in the Game View.

### Animation clips

An object's clips are its `animation` custom component (`game_core::Animation`):

```json
{
  "type": "animation",
  "autoplay": "open",
  "clips": [
    {
      "name": "open",
      "wrap": "once",
      "tracks": [
        {"property": "joint", "name": "lid", "keys": [{"t": 0, "v": 0}, {"t": 2, "v": 1.2, "event": "lid_open"}]},
        {"property": "position", "object": "Handle", "interpolation": "smooth",
         "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 1, "v": [0, 0, 0.05]}, {"t": 2, "v": [0, 0, 0.1]}]},
        {"property": "material", "object": "Lamp", "name": "emission", "interpolation": "step",
         "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 1.5, "v": [1, 0.5, 0]}]},
        {"property": "hud", "keys": [{"t": 0, "text": "Opening the lid"}, {"t": 2, "text": "Lid open"}]}
      ],
      "events": [{"t": 1, "name": "halfway", "data": {"step": 1}}]
    },
    {
      "name": "idle",
      "wrap": "ping_pong",
      "duration": 3,
      "tracks": [{"property": "euler", "keys": [{"t": 0, "v": [0, 0, -0.2]}, {"t": 3, "v": [0, 0, 0.2]}]}]
    }
  ]
}
```

- **Tracks.** `property` is `position`, `scale` (`[x, y, z]`), `rotation` (quaternion
  `[x, y, z, w]`, blended along the shorter arc), `euler` (radians about X, Y, Z, `qz·qy·qx`, the
  Logic Graph convention), `joint` (one number, `name` is the joint), `material` (1 to 16 numbers,
  `name` is the parameter) or `hud` (keys carry `text`; `name` is the HUD slot, default `animation`). `object` is empty for the clip's own
  object, else a child by name or path (`Turret/Barrel`), else the first object in the scene with
  that name. `interpolation` is `linear` (default), `step` or `smooth` (Catmull-Rom through the
  keys, easing at the first and last key). Keys are in time order.
- **Material parameters** are written into the target's `material_params` custom component
  (`{"emission": [1, 0.5, 0]}`); the renderer reads it over the object's material. The player's
  flat renderer reads `base_color` today.
- **HUD tracks** send a `hud` message (`{"slot", "text", "clip", "object"}`) when the text
  changes; the player's HUD overlay shows it in that slot (the track's `name`, default
  `animation`).
- **Wrap.** `once` holds the last pose and sends `animation_finished` (`{"clip", "object"}`);
  `loop` repeats; `ping_pong` goes back and forth. The length is `duration`, or the last key or
  event when `duration` is 0.
- **Events** fire when the playhead passes them, as messages named after the event from the
  clip's object with `{"clip", "time", "data"}`: a clip's `events` list, and any key with an
  `event` name (its data is the key's value). Logic Graphs catch them with *When a message
  arrives*, scripts in `onMessage`. Crossing several loop cycles in one step fires each (bounded
  at 256 per step); playing backward fires them in reverse order.
- **Pure function of time.** A `Playhead { clip, anchor, local, speed, last, finished }` maps game
  time to clip time (`local + (now - anchor) · speed`), and `AnimationClip::sample(t)` gives the
  `Pose` at a clip time from the keys alone. Nothing accumulates step to step, so a pose after
  seeking to 1.5 s equals the pose after playing to 1.5 s (tested), and replays agree.
- **Blending.** `play(clip, {fade})` keeps the old playhead as a `Fade`; for `fade` seconds the
  pose is `Pose::blend(old, new, w)` with `w` rising from 0 to 1. Numbers blend linearly,
  rotations along the shorter arc, text switches halfway. `Pose::blend` is public, for layered
  use from Rust.
- **Seek and scrub.** `seek(t)` re-anchors the playhead so the clip is at `t` now, shows that
  pose at once (even while the player is paused) and fires no events for the jump.
  `seek_timeline(world, t)` seeks every object whose `timeline` is true (the default), and
  `timeline(world)` reports the time and length for a player's bar.
- **`AnimationSystem`** (`game_core::System`): each step it attaches joints from templates, steps
  joint drives, then shows every animated object's pose at the end of the step (after step *n* the
  world shows clip time *n·dt*), firing the events passed. A broken component is reported once as
  an `animation_error` message and in `errors()`; the rest of the game goes on. The player runs it
  by default.
- **Limits** (hostile files): 256 clips an object, 4096 tracks a clip, 100 000 keys a track,
  10 000 events a clip, 1 000 000 s long, 1024 joints an object, 16 numbers a key; times and values
  finite; keys in order. Breaking any is a load error for that component.

### Player: timeline bar and keys

When the scene has an object on the timeline, the web player shows a bar under the game: play or
pause, a slider to scrub (the game pauses while dragging, and resumes if it was playing) and the
time; HUD tracks show in the HUD overlay. The native window's title shows the time with F3. Keys
in both hosts (each only if the game does not bind it; the timeline keys only when the scene has
a timeline):

| Key | Does |
|---|---|
| P | pause or play |
| `.` | one step forward while paused |
| `,` | one step back (seeks the timeline back one fixed step and pauses) |
| Page Up / Page Down | seek one second back / forward |
| Home / End | seek to the start / end |
| `[` / `]` / `\` | time scale (the player's own keys, unchanged) |

`Player::seek(t)` and `Player::timeline()` are the same for any host.

## API

Rust (`game_core`):

| Item | What |
|---|---|
| `Joint` | `from_baked`, `baked`, `motion`, `clamp`, `set`, `drive`, `step`, `motion_transform`, `offset` |
| `Joints` (`joints` component) | `from_baked`, `read`, `write`, `validate`, `get`, `get_mut`, `names`, `step`, `part_transforms` |
| `joint::` | `joint`, `joint_names`, `set_joint`, `drive_joint`, `stop_joint`, `edit_joint`, `step_joints` |
| `AnimationClip` | `validate`, `length`, `wrap_time`, `sample`, `events_between` |
| `Animation` (`animation` component) | `read`, `write`, `clip`, `evaluate`, `state`, `play`, `stop`, `set_speed`, `seek` |
| `animation::` | `play`, `stop`, `set_speed`, `seek`, `state`, `clip_names`, `animate_object`, `timeline`, `seek_timeline`, `edit_animation` |
| `Pose` | `blend`, `get`, `number` |
| `AnimationSystem` | `new`, `with_joints`, `errors`; implements `System` |

TypeScript (`game.d.ts`): `obj.joint(name)` gives a `Joint` handle (`value` read and write,
`target`, `velocity`, `limits`, `kind`, `driveTo(target, speed?)`, `stop()`, `baked`),
`obj.joints()`, `obj.bakedJoint(name)`, and `obj.animation` (`play(clip, {fade, speed, from})`,
`stop()`, `seek(t)`, `pause()`, `resume()`, `speed`, `state`, `clips()`). Rust behaviours get the
same through `BehaviourCtx` (`joint`, `joint_names`, `baked_joint`, `set_joint`, `drive_joint`,
`stop_joint`, `play_clip`, `stop_clip`, `seek_clip`, `set_clip_speed`, `animation_state`,
`clip_names`). See [scripting](scripting.md#joints-and-animation).

Logic Graph nodes (category Animation): Joint, Set joint, Drive joint, Kept joint, Play clip,
Stop clip, Seek clip, Clip state. See [logic-graphs](logic-graphs.md#joints-and-animation).

## Converting the factory's timeline behaviours

The factory teardown timelines are private and not in this repository; this describes the
mapping only. A timeline behaviour there is a list of timed steps, each naming a part, an
operation (move, turn, show or hide, highlight, caption) and a start and end time. To convert one:

1. Make one object (the "director") carry an `animation` component with one clip per timeline,
   `wrap: "once"`, `autoplay` set to the timeline that opens the scene, `timeline: true`.
2. For each step, add keys to the track of its part and property: a key at the step's start
   holding the previous value and one at its end holding the new value (`linear`, or `smooth` for
   eased moves). Moves become `position` keys in metres (divide millimetres by 1000), turns about
   a joint become `joint` keys (radians), free turns become `euler` keys; parts are named by
   their object path under the director (`object`).
3. Show and hide become `scale` keys with `step` interpolation (`[0, 0, 0]` hides), or a
   `material` track on `opacity` once the renderer reads it. Highlights become `material`
   `emission` keys.
4. Captions become one `hud` track: a key per caption at its start time. A step that waits for
   the viewer becomes an event key (`"event": "await_next"`); a behaviour pauses the clip with
   `animation.pause()` in `onMessage` and resumes it on input.
5. The converted timeline seeks by construction: every value is a key, so the player's
   timeline bar and keys scrub it without replaying the steps before.

A converter script reads the private format and writes the component JSON above; it belongs with
the factory files, not here.

## How to try it

```
export CARGO_TARGET_DIR=...            # your own
cargo test -p solidcraft-game-core animation    # clips, events, blending, seek, hostile files
cargo test -p solidcraft-game-core joints       # set, clamp, drive, parts following joints
cargo test -p solidcraft-game-script joint      # TypeScript and Rust behaviours on joints and clips
cargo test -p solidcraft-game-logic joint       # the Logic Graph nodes
cargo test -p solidcraft-player timeline        # the player's seek and timeline
```

In a built game, add the `animation` component above to an object and open the web player: the
timeline bar appears under the game; drag it, or use `,`, Page Up, Page Down, Home and End.

## Progress log

### 2027-01-02

- Merged the updated `feat/game-engine` (the player's TypeScript and Logic Graph providers, its
  HUD and time-scale keys). Animation now steps after the behaviours and graphs and only when the
  game has clips or joints; HUD tracks write a HUD slot; the timeline keys moved to `,`, Page Up,
  Page Down, Home and End because `[` and `]` are the time scale. New tests sit mid-file so they
  merge cleanly with the scene-cameras and audio branches.

### 2027-01-01

- Joints (`joint.rs`) and animation clips (`animation.rs`) in `game-core`; `AnimationSystem` in
  the player's default systems, with joint templates from the bundle's baked models; parts drawn
  at their joint poses; seek, timeline bar and keys in the player; the joint and animation API in
  `game.d.ts`, the prelude and `BehaviourCtx`; eight Logic Graph nodes.
- Checked: `cargo test -p solidcraft-game-core` (35 tests, 5 new: joints set/clamp/drive and
  parts following a chain of joints; clips sampled as a pure function of time with step, linear
  and smooth keys, wrap modes, events forward, backward and across loops, blending; the system
  playing, firing events, finishing, seeking and cross-fading; seek equals play-through; hostile
  components), `-p solidcraft-game-logic` (17), `-p solidcraft-game-script` (21) and
  `-p solidcraft-player` (30, new `timeline_seeks_scrubs_and_draws_joint_poses`).

## Needs from others

- **rendering**: read `material_params` over the object's material (`base_color`, `emission`,
  `roughness`, `metallic`, `opacity`), and draw each baked part at
  `Joints::part_transforms(model)` when the object has joints.
- **physics**: `game-physics` already simulates kept joints of rigid bodies and takes
  `physics.joint` requests (velocity, position, free). The `joints` component here is the
  kinematic path (animation, scripted drives, objects without a rigid body). Next: have the
  physics bridge write its simulated joint values into the `joints` component each step, and
  turn a `joints` drive on a simulated body into a `physics.joint` position request.
- **editor**: a clip editor (tracks and keys on a timeline, scrub with `animation::seek`), and the
  `joints` component in the inspector.
- **session**: seeking in the Game View window sends the time; the host calls
  `animation::seek_timeline`.
