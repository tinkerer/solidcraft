// SolidCraft game behaviours: the API a TypeScript behaviour module sees.
//
// A behaviour is a module in the game's `scripts/` folder that exports any of the hooks below.
// Each hook gets `self`, the object the behaviour sits on. Keep what must last between steps on
// `self.state` (any JSON value): the module's top level runs again every step, so top-level
// variables start afresh each time.
//
//     export function onStep(self: Self, dt: number) {
//       const speed = self.props.speed ?? 2;
//       const p = self.position;
//       self.position = [p[0] + input.action("move_x") * speed * dt, p[1], p[2]];
//     }
//
// Units are metres, kilograms and seconds; rotations are unit quaternions [x, y, z, w].

/** A point or direction in metres. */
type Vec3 = [number, number, number];
/** A unit quaternion [x, y, z, w]. */
type Quat = [number, number, number, number];
/** Any value that survives JSON. */
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

/** Where an object sits relative to its parent. */
interface Transform {
  translation: Vec3;
  rotation: Quat;
  scale: Vec3;
}

/** A component as JSON, tagged by `type` (`camera`, `rigid_body`, `behaviour`, a custom kind, ...). */
interface ComponentData {
  type: string;
  [field: string]: Json | undefined;
}

/** Any object in the running scene. A handle stays valid until the object is despawned. */
interface GameObject {
  /** The object's id, unique in the scene. */
  readonly id: number;
  readonly name: string;
  readonly tags: string[];
  /** Whether the object is still in the scene. */
  readonly alive: boolean;
  /** The transform relative to the parent; assigning it moves the object. */
  transform: Transform;
  /** `transform.translation`, read and written on its own. */
  position: Vec3;
  /** `transform.rotation`, read and written on its own. */
  rotation: Quat;
  /** The transform in scene space (the parents' transforms applied). */
  readonly worldTransform: Transform;
  /** The first component of a kind, as JSON, or null. */
  getComponent(kind: string): ComponentData | null;
  /** Replaces the first component of `value.type` (or adds one). Refused if it isn't a valid component. */
  setComponent(value: ComponentData): void;
  /** A behaviour property (the values the inspector edits) of the first behaviour that has it. */
  getProperty(name: string): Json | undefined;
  /** Sets a behaviour property on the first behaviour that has it (or the first behaviour). */
  setProperty(name: string, value: Json): void;
  hasTag(tag: string): boolean;
  /** Sends this object a message: its behaviours' `onMessage` runs next step. */
  send(name: string, data?: Json): void;
  /** Removes the object and its children at the end of the step. */
  despawn(): void;
  /** One of the object's joints (kept from its CAD assembly), or null if it has none by that name. */
  joint(name: string): Joint | null;
  /** The names of the object's joints. */
  joints(): string[];
  /** The fixed data of a kept joint, as the build baked it, or null. */
  bakedJoint(name: string): BakedJoint | null;
  /** The object's animation clips (its `animation` component). Calls throw if it has none. */
  readonly animation: Animator;
}

/** A joint as the build kept it from the design's assembly. */
interface BakedJoint {
  readonly name: string;
  /** `revolute`, `slider`, `cylindrical`, `rigid`, `ball`, `planar`. */
  readonly kind: string;
  /** The baked part paths it joins. */
  readonly parent: string;
  readonly child: string;
  /** The joint frame in the parent part's frame; its +Z is the axis. */
  readonly frame: Transform;
  /** Lower and upper value (radians or metres), or null. */
  readonly limits: [number, number] | null;
}

/** A joint of an object. Values are radians (revolute, cylindrical) or metres (slider). */
interface Joint {
  readonly name: string;
  readonly kind: string;
  /** Where the joint is; assigning places it now (clamped to the limits) and ends a drive. */
  value: number;
  /** Where a drive is taking it, or null. */
  readonly target: number | null;
  /** The drive's speed per second. */
  readonly speed: number;
  /** How fast it moved in the last step. */
  readonly velocity: number;
  readonly limits: [number, number] | null;
  /** The fixed data, as baked. */
  readonly baked: BakedJoint;
  /** Moves toward `target` (clamped) at `speed` per second from the next step; 0 or no speed: in one step. */
  driveTo(target: number, speed?: number): void;
  /** Ends the drive where the joint is. */
  stop(): void;
}

interface PlayOptions {
  /** Seconds to cross-fade from the clip playing now (default 0: cut). */
  fade?: number;
  /** Clip seconds per game second (default 1; negative plays backward). */
  speed?: number;
  /** Clip time to start at (default 0). */
  from?: number;
}

interface AnimationState {
  /** The clip playing ("" if none). */
  readonly clip: string;
  /** Its time, 0..length. */
  readonly time: number;
  readonly length: number;
  readonly speed: number;
  /** Playing and moving (not paused, not a finished `once` clip). */
  readonly playing: boolean;
  readonly finished: boolean;
  /** How far a cross-fade has come (1: none). */
  readonly blend: number;
}

/**
 * An object's animation clips. Clips are a pure function of time: seeking shows the exact pose at
 * once. Events in a clip arrive as messages (`onMessage`) named after the event; a `once` clip
 * that ends sends `animation_finished`, and HUD tracks send `hud`.
 */
interface Animator {
  play(clip: string, options?: PlayOptions): void;
  stop(): void;
  /** Puts the clip at time `t` now (no events fire for the jump). */
  seek(t: number): void;
  pause(): void;
  resume(speed?: number): void;
  speed: number;
  readonly state: AnimationState;
  /** The names of the object's clips. */
  clips(): string[];
}

/** The object a behaviour sits on, as its hooks see it. */
interface Self extends GameObject {
  /** This behaviour's properties, as set in the inspector (read-only; use setProperty). */
  readonly props: { readonly [name: string]: Json };
  /** What the behaviour keeps between steps. Starts as {}; must stay JSON. */
  state: { [key: string]: Json };
  /** Sets one of this behaviour's own properties. */
  setProperty(name: string, value: Json): void;
}

interface World {
  /** The first object with this name, or null. */
  find(name: string): GameObject | null;
  /** Every object with this tag, in scene order. */
  findAll(tag: string): GameObject[];
  /** The object with this id, or null. */
  get(id: number): GameObject | null;
  /** Places a copy of a prefab; `at` defaults to the scene origin. Returns the new root. */
  spawn(prefab: string, at?: Partial<Transform> | Vec3, parent?: GameObject | number): GameObject;
  /** Removes an object (and its children) at the end of the step. */
  despawn(object: GameObject | number): void;
  /**
   * Sends a message. With `to`, only that object's behaviours get it; without, every behaviour,
   * Logic Graph and listener does. Delivered next step. Names starting `physics.` or `script.`
   * belong to the engine.
   */
  send(name: string, data?: Json, to?: GameObject | number): void;
}

interface Input {
  /** An action's value this step, -1..1 (0 when released or unknown). */
  action(name: string): number;
  /** Whether an action went down this step. */
  pressed(name: string): boolean;
}

/** What a raycast met: the answer message's `hit` (null when the ray met nothing). */
interface RayHit {
  /** The object whose collider was hit. */
  object: number;
  /** The object that owns the body the collider is on (the same, or an ancestor with the rigid body). */
  body: number;
  point: Vec3;
  normal: Vec3;
  distance: number;
}

interface RaycastOptions {
  /** Metres (default 1000). */
  maxDistance?: number;
  /** An object whose colliders the ray passes through (default: the caller). */
  exclude?: GameObject | number;
  /** The answer's message name (default "raycast_hit"). */
  reply?: string;
  /** Any JSON, handed back in the answer to tell raycasts apart. */
  tag?: Json;
}

/**
 * Requests to the physics bridge. They act when physics next steps (the same step when it runs
 * after behaviours); every vector is in scene axes and SI units.
 */
interface Physics {
  /** Pushes a body: an impulse in newton-seconds, at a point in scene space (default: its centre of mass). */
  applyImpulse(object: GameObject | number, impulse: Vec3, point?: Vec3): void;
  /** Twists a body: an angular impulse in N·m·s. */
  applyTorqueImpulse(object: GameObject | number, torque: Vec3): void;
  /** A force in newtons for the next step only (call it every step to keep pushing). */
  addForce(object: GameObject | number, force: Vec3, point?: Vec3): void;
  /** Sets a body's velocity (m/s) and, if given, its angular velocity (rad/s); null keeps one as it is. */
  setVelocity(object: GameObject | number, velocity?: Vec3 | null, angular?: Vec3 | null): void;
  /** Runs a joint the object's design kept at a rate (rad/s, or m/s for a slider), with at most `maxForce` (N·m or N). */
  driveJoint(object: GameObject | number, joint: string, rate: number, maxForce?: number): void;
  /** Takes a kept joint to a value (rad or m) and holds it there. */
  holdJoint(object: GameObject | number, joint: string, value: number, maxForce?: number): void;
  /** Lets a kept joint move freely (its limits still hold). */
  freeJoint(object: GameObject | number, joint: string): void;
  /** A vehicle's inputs, -1..1 each; `steer` +1 turns right. They stay until changed. */
  drive(vehicle: GameObject | number, drive: number, steer: number): void;
  /**
   * Casts a ray after the next physics step. The answer comes as a message (`onMessage`) named
   * `options.reply` (default "raycast_hit") with data `{ for: caller id, tag, hit: RayHit | null }`.
   */
  raycast(origin: Vec3, direction: Vec3, options?: RaycastOptions): void;
}

interface Time {
  /** Seconds of one step. */
  readonly dt: number;
  /** Seconds of game time since the scene started. */
  readonly now: number;
  /** Steps since the scene started. */
  readonly frame: number;
}

/** A seeded random stream: the same game with the same seed plays the same way everywhere. */
interface Random {
  /** 0 <= x < 1. */
  next(): number;
  /** lo <= x < hi. */
  range(lo: number, hi: number): number;
  /** An integer lo <= n <= hi. */
  int(lo: number, hi: number): number;
}

declare const world: World;
declare const input: Input;
declare const physics: Physics;
declare const time: Time;
declare const random: Random;

/** The hooks a behaviour module may export. Every one is optional. */
interface BehaviourHooks {
  /** Once, on the first step the behaviour runs. */
  onStart?(self: Self): void;
  /** Every fixed step, after the events of that step. */
  onStep?(self: Self, dt: number): void;
  /** This object's collider started touching another. */
  onCollision?(self: Self, other: GameObject, impulse: number): void;
  /** Another collider entered this trigger (or this object entered another's trigger). */
  onTrigger?(self: Self, other: GameObject): void;
  /** A message sent to everyone or to this object. `from` is the sender, when an object sent it. */
  onMessage?(self: Self, name: string, data: Json, from: GameObject | null): void;
}
