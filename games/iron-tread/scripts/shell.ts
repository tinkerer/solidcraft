// Iron Tread: a shell in flight, and the blast where it lands.
//
// kind "shell": flies from the muzzle at props.velocity (set by the tank that fired it), falls
// under gravity, and each step tests the segment it just flew against every tank's hull and
// turret boxes, every obstacle's box, the ground and the arena wall (a ray test, so a fast
// shell cannot skip through a thin target). On a tank of the other side it sends that tank
// "hit" {damage, team, shooter}; whatever it hits, it broadcasts "shell_hit" and leaves a blast.
//
// With props.physics (the default the game generator writes), the shell is a physics body
// instead: the physics bridge flies it under gravity (the tank sets its starting velocity) and
// reports the first thing it touches as a collision (onCollision), and the same rules apply.
//
// kind "blast": grows to props.size metres across over props.life seconds, then goes.

type V3 = [number, number, number];
type Q4 = [number, number, number, number];

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

function qAxis(axis: V3, angle: number): Q4 {
  const s = Math.sin(angle / 2);
  return [axis[0] * s, axis[1] * s, axis[2] * s, Math.cos(angle / 2)];
}

function qMul(a: Q4, b: Q4): Q4 {
  return [
    a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
    a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
    a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
    a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
  ];
}

// Where along p0 -> p1 (0..1) the segment enters the box, or -1. The points are in the box's frame.
function segmentBox(p0: V3, p1: V3, lo: number[], hi: number[]): number {
  let t0 = 0;
  let t1 = 1;
  for (let i = 0; i < 3; i++) {
    const d = p1[i] - p0[i];
    if (Math.abs(d) < 1e-9) {
      if (p0[i] < lo[i] || p0[i] > hi[i]) return -1;
      continue;
    }
    let a = (lo[i] - p0[i]) / d;
    let b = (hi[i] - p0[i]) / d;
    if (a > b) {
      const t = a;
      a = b;
      b = t;
    }
    t0 = Math.max(t0, a);
    t1 = Math.min(t1, b);
    if (t0 > t1) return -1;
  }
  return t0;
}

// A point into the frame of something at (x, y) turned by yaw about +Z.
function toLocal(p: V3, x: number, y: number, yaw: number): V3 {
  const dx = p[0] - x, dy = p[1] - y;
  const c = Math.cos(yaw), s = Math.sin(yaw);
  return [c * dx + s * dy, -s * dx + c * dy, p[2]];
}

function yawOf(q: number[]): number {
  return 2 * Math.atan2(q[2], q[3]);
}

export function onStart(self: Self) {
  const s = self.state;
  s.age = 0;
  if (self.props.kind !== "shell") return;
  const table = (self.props.obstacles || {}) as any;
  s.obs = world.findAll("obstacle").map((o) => {
    const tags = o.tags;
    const kind = tags.indexOf("bunker") >= 0 ? "bunker" : tags.indexOf("boulder") >= 0 ? "boulder" : "trap";
    const t = o.transform;
    const b = table[kind] || { min: [-1, -1, 0], max: [1, 1, 1], radius: 1.5 };
    return { x: t.translation[0], y: t.translation[1], yaw: yawOf(t.rotation), min: b.min, max: b.max, r: num(b.radius, 1.5) };
  });
}

export function onStep(self: Self, dt: number) {
  const s = self.state;
  s.age = (s.age as number) + dt;
  if (self.props.kind === "blast") {
    const life = num(self.getProperty("life"), 0.6);
    const size = num(self.getProperty("size"), 5);
    const f = Math.min(1, (s.age as number) / life);
    const k = Math.max(0.05, size * (0.25 + 0.75 * Math.sqrt(f)));
    const t = self.transform;
    self.transform = { translation: t.translation, rotation: t.rotation, scale: [k, k, k * 0.8] };
    if ((s.age as number) >= life) self.despawn();
    return;
  }
  if (self.props.physics) {
    readShell(self);
    if ((s.age as number) > num(self.props.life, 4)) self.despawn();
    return;
  }
  flyShell(self, dt);
}

function readShell(self: Self) {
  const s = self.state;
  if (s.team !== undefined) return;
  s.shooter = num(self.getProperty("shooter"), -1);
  s.team = (self.getProperty("team") as string) || "";
  s.damage = num(self.getProperty("damage"), 40);
}

// The tank an object belongs to: the tank itself, or one whose prefab link lists the object
// (its hull collider, turret, gun).
function tankOf(id: number): GameObject | null {
  for (const t of world.findAll("tank")) {
    if (t.id === id) return t;
    const link = t.getComponent("prefab_instance") as any;
    const objects = link && link.data && link.data.objects;
    if (!objects) continue;
    for (const key in objects) {
      if (objects[key] === id) return t;
    }
  }
  return null;
}

// Physics mode: the shell has touched something.
export function onCollision(self: Self, other: GameObject, impulse: number) {
  const s = self.state;
  if (self.props.kind !== "shell" || !self.props.physics || s.done) return;
  readShell(self);
  const tank = tankOf(other.id);
  // Its own gun, as it leaves the muzzle: not a hit.
  if (tank && tank.id === s.shooter) return;
  s.done = true;
  const p = self.position;
  const at: V3 = [p[0], p[1], Math.max(0.2, p[2])];
  const blast = world.spawn("Blast", { translation: at, rotation: [0, 0, 0, 1], scale: [0.5, 0.5, 0.5] });
  blast.setProperty("size", tank ? 4.5 : 3);
  blast.setProperty("life", tank ? 0.7 : 0.5);
  let target: number | null = null;
  if (tank && tank.getProperty("team") !== s.team && tank.getProperty("dead") !== true) {
    target = tank.id;
    world.send("hit", { damage: s.damage, team: s.team, shooter: s.shooter }, tank);
  }
  world.send("shell_hit", { target, team: s.team, shooter: s.shooter, at, object: other.id, impulse });
  self.despawn();
}

function flyShell(self: Self, dt: number) {
  const s = self.state;
  const p = self.props as any;
  if (s.v === undefined) {
    const v = self.getProperty("velocity");
    if (!Array.isArray(v)) {
      self.despawn();
      return;
    }
    s.v = v as number[];
    s.shooter = num(self.getProperty("shooter"), -1);
    s.team = (self.getProperty("team") as string) || "";
    s.damage = num(self.getProperty("damage"), 40);
  }
  const v = s.v as number[];
  const t = self.transform;
  const p0 = t.translation as V3;
  v[2] -= num(p.gravity, 9.81) * dt;
  const p1: V3 = [p0[0] + v[0] * dt, p0[1] + v[1] * dt, p0[2] + v[2] * dt];

  // The nearest thing the segment enters.
  let best = 2;
  let hitTank: GameObject | null = null;
  for (const o of world.findAll("tank")) {
    if (o.id === s.shooter) continue;
    const ot = o.transform;
    const ox = ot.translation[0], oy = ot.translation[1];
    // Far from this step's path: skip.
    const mx = (p0[0] + p1[0]) / 2 - ox, my = (p0[1] + p1[1]) / 2 - oy;
    const reach = 7 + Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) / 2;
    if (mx * mx + my * my > reach * reach) continue;
    const yaw = yawOf(ot.rotation);
    const a = toLocal(p0, ox, oy, yaw), b = toLocal(p1, ox, oy, yaw);
    for (const box of [o.getProperty("hull_box"), o.getProperty("turret_box")] as any[]) {
      if (!box || !box.min || !box.max) continue;
      const h = segmentBox(a, b, box.min, box.max);
      if (h >= 0 && h < best) {
        best = h;
        hitTank = o;
      }
    }
  }
  for (const o of (s.obs || []) as any[]) {
    const a = toLocal(p0, o.x, o.y, o.yaw), b = toLocal(p1, o.x, o.y, o.yaw);
    const h = segmentBox(a, b, o.min, o.max);
    if (h >= 0 && h < best) {
      best = h;
      hitTank = null;
    }
  }
  // The ground and the wall.
  if (p1[2] <= 0 && p0[2] > 0) {
    const h = p0[2] / (p0[2] - p1[2]);
    if (h < best) {
      best = h;
      hitTank = null;
    }
  }
  const half = num(p.arena_half, 80);
  if (best > 1 && (Math.abs(p1[0]) > half || Math.abs(p1[1]) > half)) best = 1;

  if (best <= 1) {
    const at: V3 = [p0[0] + (p1[0] - p0[0]) * best, p0[1] + (p1[1] - p0[1]) * best, Math.max(0.2, p0[2] + (p1[2] - p0[2]) * best)];
    const blast = world.spawn("Blast", { translation: at, rotation: [0, 0, 0, 1], scale: [0.5, 0.5, 0.5] });
    blast.setProperty("size", hitTank ? 4.5 : 3);
    blast.setProperty("life", hitTank ? 0.7 : 0.5);
    let target: number | null = null;
    if (hitTank && hitTank.getProperty("team") !== s.team && hitTank.getProperty("dead") !== true) {
      target = hitTank.id;
      world.send("hit", { damage: s.damage, team: s.team, shooter: s.shooter }, hitTank);
    }
    world.send("shell_hit", { target, team: s.team, shooter: s.shooter, at });
    self.despawn();
    return;
  }
  if ((s.age as number) > num(p.life, 4)) {
    self.despawn();
    return;
  }
  // Nose along the flight path.
  const horiz = Math.hypot(v[0], v[1]);
  const rot = qMul(qAxis([0, 0, 1], Math.atan2(v[1], v[0])), qAxis([0, 1, 0], -Math.atan2(v[2], horiz)));
  self.transform = { translation: p1, rotation: rot, scale: t.scale };
}
