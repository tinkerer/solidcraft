# Shared session and windows

Workstream 6 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-session` (`solidcraft-game-session`, layer 2): one session for the Scene Editor,
GameObject Editor and Game View windows.

## Status

In review: session model, edit ops with undo, the host/replica protocol, the in-process and
BroadcastChannel transports and 22 tests are on branch `game/session`. It builds for wasm. Nothing
in the app uses it yet; [editor-integration](editor-integration.md) wires it in.

## Design

Three parts, each its own module:

- **The session** (`session.rs`). A `Session` holds everything the windows share: the
  `game_core::Game`, the active scene, the open prefab (GameObject Editor), the `Selection`,
  the `PlayState` (Editing / Playing / Paused, time scale, a Play generation counter, the
  single steps asked for), each window's role and `SceneCamera`, and the undo and redo
  stacks. It changes only through `Session::apply(window, Change)`. The function is deterministic,
  so every window that applies the same changes in the same order holds an equal session, undo
  stacks included. That is what makes undo work across windows and lets a replica take over
  as host.
- **Edit operations** (`ops.rs`). `EditOp` is an undoable change: add, remove, insert
  (restore), move, rename, reparent, activate and tag objects; add, remove and set components; add
  and remove scenes and prefabs; scene settings, start scene, input map; and `Batch`, which is
  all-or-nothing and rolled back on the first failure. An op addresses objects in a `Target`,
  `Scene(name)` or `Prefab(name)`, so the GameObject Editor edits prefabs with the same ops.
  `ops::apply(game, op)` checks first, leaves the game unchanged on any error and returns the
  inverse op. Undo applies the inverse and keeps what that returns as the redo. Removing an object
  takes its subtree; undo puts every object back at its old list position.
- **The protocol** (`protocol.rs`, `peer.rs`). Windows exchange JSON `Envelope`s:
  `{v, session, from, msg}`. The version is read first, and a frame of another version, another
  session, over 32 MiB or malformed is refused with an error and counted. Messages are
  `Hello {role, host}`, `Snapshot {to, session}`, `Request {id, request}` (Edit, Undo, Redo,
  Select, PlayControl, OpenPrefab, SetActiveScene, SetCamera), `Sequenced {seq, origin, id,
  change}`, `Rejected {to, id, reason, rejoin}`, `Resync`, `GameViewStats {stats}` and `Bye`.

  One window is the **host**. It checks each request against its session and applies it. If
  that works, it numbers the change (`seq`) and broadcasts it as `Sequenced`; if not, it answers
  `Rejected`. **Replicas** never apply their own requests directly. They apply `Sequenced`
  changes from the host strictly in `seq` order, so when two windows edit the same thing at once,
  the last change the host ordered wins in every window. A replica that joins late, or sees a gap
  in `seq` (lost frames, a flooded queue), or fails to apply a change, asks for a `Snapshot` and
  replays whatever arrived after it. Requests are numbered per window, and the host drops repeats.
  A replica resends unanswered requests after a snapshot or a host change, so none is lost or
  done twice.

  **Host hand-over.** When the host says `Bye`, the remaining window with the smallest id
  promotes itself. It numbers `HostChanged` and then the old host's `Left`, and carries on from the same
  `seq`. The other replicas resend their unanswered requests to it. If two hosts ever run one
  session (a race), the smaller id keeps it and the other demotes itself and resyncs.

  **Stats** (`GameViewStats`: fps, frame time, steps, simulated time, objects, draw calls,
  triangles) are broadcast and kept per window. They are not part of the history.

  **Play** never changes the authored game: while the mode is not Editing, edits, undo, redo
  and scene switches are refused (stop to edit). A Game View builds a fresh world when
  `play.generation` changes. While paused, it runs `play.steps_requested` minus the steps it has
  already done, so single steps come out the same however often each window polls.
- **Transports** (`transport.rs`). `trait Transport { send(&str), try_recv() -> Option<String> }`
  with broadcast semantics: every other window receives a frame, in the order its sender sent
  frames, and the sender does not get it back. `LocalBus` / `LocalTransport` implement it inside
  one process for the native app's egui viewports (and the tests); queues are bounded
  (`MAX_QUEUED_FRAMES`) and drop the oldest, which replicas notice as a gap and resync.
  `BroadcastTransport` (wasm only, `web_sys::BroadcastChannel` named
  `solidcraft-game-<session>`) connects browser windows of the same origin; it ignores non-string
  and oversized messages.
- **Scene camera** (`view.rs`). `SceneCamera` holds a pivot, yaw, pitch, distance, projection
  (perspective or orthographic, `game_core::Projection`) and navigation mode (orbit about the
  pivot or fly from the eye). It provides `turn`, `pan`, `zoom`, `fly`, `frame(min, max)`,
  `toggle_projection` and `view_matrix`. Scenes are Z-up, and the trigonometry is
  `cad_geom::det`. Each window's camera is in the session, so the Scene Editor can show where the
  GameObject Editor is looking.

### The edit-op adapter

`game-core` is adding its own edit operations ([core](core.md)). Until it has them, `EditOp`
is defined here, and the rest of this crate only calls `ops::apply` and `EditOp::label`,
`target` and `check_shape`. When the core ops land, `ops.rs` becomes a thin wrapper that
converts to or delegates to them, and nothing else in the crate changes. The wire format of
`EditOp` (`{"op": "set_transform", "target": {"in": "scene", "name": "Level"}, ...}`) may
change then. It is covered by `PROTOCOL_VERSION`, because windows of one session always run
the same build.

## API

```rust
use solidcraft_game_session::*;

// Native: one bus per session, one transport per window.
let bus = LocalBus::new();
let mut scene = Peer::host("s1", WindowId(1), WindowRole::Scene, game, bus.connect())?;
let mut object = Peer::join("s1", WindowId(2), WindowRole::Object, bus.connect())?;
let mut view = Peer::join("s1", WindowId(3), WindowRole::Game, bus.connect())?;

// Every UI frame, in every window:
for event in scene.poll() { /* SessionEvent::Changed / Rejected / Synced / Stats / BecameHost / … */ }
let s: &Session = scene.session(); // game, selection, open_prefab, play, windows, undo/redo

// Asking for things (host: applied at once; replica: answered by a later poll):
object.edit(EditOp::SetTransform { target: Target::Scene("Level".into()), id, transform })?;
view.undo()?;                                  // undoes the newest edit from any window
scene.select(Selection::single(target, id))?;
view.play(PlayControl::Play)?;                 // Pause, Resume, Stop, Step { steps }, SetTimeScale { scale }
object.request(Request::OpenPrefab { prefab: Some("Brick".into()) })?;
scene.set_camera(camera)?;
view.report_stats(GameViewStats { fps: 60.0, ..Default::default() });
```

On the web (wasm32 only):

```rust
let launch = launch_from_location();           // ?window=scene|object|game&session=<id>
let me = WindowId(random_u64());
let peer = match &launch.session {
    Some(id) => Peer::join(id, me, launch.role, BroadcastTransport::open(id)?)?,
    None => {
        let id = format!("{:016x}", random_u64());
        Peer::host(&id, me, launch.role, game, BroadcastTransport::open(&id)?)?
        // open the other windows at Launch::query(WindowRole::Game, &id)
    }
};
```

Limits (constants, all checked, never a panic): `MAX_FRAME_BYTES` 32 MiB, `MAX_UNDO` 512,
`MAX_WINDOWS` 64, `MAX_SELECTION` 100 000, `MAX_STEPS` 10 000 per request, `MAX_TIME_SCALE` 64,
`ops::MAX_BATCH_OPS` 4096, `ops::MAX_BATCH_DEPTH` 4, `ops::MAX_NAME_CHARS` 256, `ops::MAX_TAGS` 64,
`ops::MAX_SCENES` 1024, `MAX_FRAMES_PER_POLL` 4096, `MAX_EARLY` 4096, `MAX_EVENTS` 16 384.

## How to try it

```bash
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/session
cargo test -p solidcraft-game-session          # 22 tests
cargo check -p solidcraft-game-session --target wasm32-unknown-unknown
```

The tests are in `crates/game-session/src/tests.rs`. They cover:

- Every op undone exactly by its inverse, and redone.
- A subtree removal restored in order.
- Batch rollback, and bad ops (NaN, loops, duplicates, oversized or deep batches) refused with the
  game unchanged.
- A host and two replicas converging over 300 interleaved random edits.
- The last move the host orders winning in every window.
- A late window's snapshot, history and undo.
- Undo and redo across windows.
- Selection, prefab and camera sharing and tidying.
- Play, pause, step and stop.
- Stats kept out of the history.
- Host hand-over with a request still in flight.
- Catching up after lost frames, and after a flood of 65 546 edits.
- A window that opens before its host.
- Hostile frames: another version, not JSON, 100 000-deep nesting, over 32 MiB, spoofed
  sequenced changes and snapshots, unknown windows, out-of-range values.
- Two hosts settling on one.
- URL query parsing and scene camera maths.

## Progress log

### 2027-01-01

- Landed on `game/session`: the `Session` model, `EditOp` with inverses, the `Peer` host/replica
  protocol with snapshots, resync, request de-duplication and host hand-over, `LocalBus`,
  `BroadcastTransport` (wasm), `Launch` query parsing and `SceneCamera`.
- Checked: `cargo fmt`; `cargo clippy -p solidcraft-game-session --all-targets -D warnings`
  (native) and `--target wasm32-unknown-unknown -D warnings`; `cargo test -p solidcraft-game-session`
  (22 passed).
- Next: the integration in [editor-integration](editor-integration.md) (the egui viewports on
  `LocalBus`, browser windows on `BroadcastTransport`). Then a heartbeat, so a host that
  vanishes without `Bye` (a crashed tab) is noticed. Then moving `EditOp` onto the core ops.

## Needs from others

- [core](core.md): when `game_core` gets edit ops, they should return their inverse and leave
  the game unchanged on error, like `ops::apply`. Then `ops.rs` can delegate to them. It would help
  if `Prefab` had the `Scene` helpers (`get`, `add`, `remove`, `set_parent`, `validate`);
  for now this crate lends a prefab's objects to a temporary `Scene` to check them.
- [editor](editor.md) and [editor-integration](editor-integration.md): the panels should
  call `Peer::request` and its helpers for every change, never mutate the game directly, and
  call `poll` once per frame. The Game View reads `session().play` and reports
  `GameViewStats`. Scene and GameObject Editors send `set_camera` when their camera stops
  moving; sending it every drag frame works but floods the history counter.
- [player](player.md): the standalone player does not need this crate.

## Open questions

- Undo is one stack for the whole session, so any window undoes the newest edit from any
  window. Should each window also get its own undo (its own edits only)?
- Should edits during Play be allowed as live tweaks, thrown away on Stop, as some engines do?
  For now they are refused.
- Replicas wait for the host before showing their own edit. Over `BroadcastChannel` that is
  under a frame, but a slow host would be noticeable. Optimistic apply with rollback could come
  later.
- Any same-origin window can claim to be host (`HostChanged`). That is fine for one user's
  windows. A networked multi-user session would need authentication.
