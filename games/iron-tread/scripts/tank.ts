// Iron Tread: one tank, driven by the player or by the AI.
//
// The tank is a rig of objects whose pivots sit on the CAD assembly's joints (see
// games/tools/iron_tread_game.py): this behaviour turns the "Turret pivot" about the Turret yaw
// joint, the "Gun pivot" about the Gun pitch joint and every road wheel, idler and sprocket
// pivot about its axle, at the speed its side's track runs. Movement is kinematic: the hull
// slides over the ground at the throttle's speed and pushes itself out of obstacles, other
// tanks and the arena wall.
//
// With props.physics (what the game generator writes), the physics bridge moves the tank instead:
// the root is a dynamic body whose vehicle helper takes the throttle and steering (a speed and a
// turn rate, pushed up to the engine's force), and the turret pivot, gun pivot and every road
// wheel, idler and sprocket pivot is a body on a scene joint. This behaviour then only asks:
// physics.drive for the hull, physics.driveJoint for the turret and gun, and it reads the tank's
// place and joint angles back off the objects each step.
//
// props.control is "player" (keys, mouse, pad) or "ai" (patrol, then engage the player: aim the
// turret and gun by their joints, leading the target and lifting the gun for the drop, and fire
// when on target). Everything kept between steps lives on self.state.

type V3 = [number, number, number];
type Q4 = [number, number, number, number];

const Z: V3 = [0, 0, 1];
const Y: V3 = [0, 1, 0];
const NEG_Y: V3 = [0, -1, 0];
const G = 9.81;

function qAxis(axis: V3, angle: number): Q4 {
  const s = Math.sin(angle / 2);
  return [axis[0] * s, axis[1] * s, axis[2] * s, Math.cos(angle / 2)];
}

function wrap(a: number): number {
  while (a > Math.PI) a -= 2 * Math.PI;
  while (a < -Math.PI) a += 2 * Math.PI;
  return a;
}

function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}

function approach(v: number, target: number, step: number): number {
  return v < target ? Math.min(v + step, target) : Math.max(v - step, target);
}

// Turns a vector about +Z.
function rotZ(v: V3, a: number): V3 {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]];
}

// The rotation that points a camera (which looks along its local -Z, +Y up) along `dir`,
// keeping the world's +Z up.
function lookRotation(dir: V3): Q4 {
  const l = Math.hypot(dir[0], dir[1], dir[2]) || 1;
  const zc: V3 = [-dir[0] / l, -dir[1] / l, -dir[2] / l];
  let xc: V3 = [Z[1] * zc[2] - Z[2] * zc[1], Z[2] * zc[0] - Z[0] * zc[2], Z[0] * zc[1] - Z[1] * zc[0]];
  const xl = Math.hypot(xc[0], xc[1], xc[2]) || 1;
  xc = [xc[0] / xl, xc[1] / xl, xc[2] / xl];
  const yc: V3 = [zc[1] * xc[2] - zc[2] * xc[1], zc[2] * xc[0] - zc[0] * xc[2], zc[0] * xc[1] - zc[1] * xc[0]];
  // Matrix columns xc, yc, zc to a quaternion.
  const m00 = xc[0], m01 = yc[0], m02 = zc[0];
  const m10 = xc[1], m11 = yc[1], m12 = zc[1];
  const m20 = xc[2], m21 = yc[2], m22 = zc[2];
  const tr = m00 + m11 + m22;
  if (tr > 0) {
    const s = Math.sqrt(tr + 1) * 2;
    return [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s];
  }
  if (m00 > m11 && m00 > m22) {
    const s = Math.sqrt(1 + m00 - m11 - m22) * 2;
    return [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s];
  }
  if (m11 > m22) {
    const s = Math.sqrt(1 + m11 - m00 - m22) * 2;
    return [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s];
  }
  const s = Math.sqrt(1 + m22 - m00 - m11) * 2;
  return [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s];
}

// Turns a vector by a quaternion.
function qRot(q: number[], v: V3): V3 {
  const [x, y, z, w] = q;
  const tx = 2 * (y * v[2] - z * v[1]), ty = 2 * (z * v[0] - x * v[2]), tz = 2 * (x * v[1] - y * v[0]);
  return [v[0] + w * tx + (y * tz - z * ty), v[1] + w * ty + (z * tx - x * tz), v[2] + w * tz + (x * ty - y * tx)];
}

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

// --- Rig ------------------------------------------------------------------------------------

// Finds the rig's objects through the prefab link on the root (prefab key -> scene id).
function bindRig(self: Self): boolean {
  const link = self.getComponent("prefab_instance");
  const objects = link && link.data && link.data.objects;
  const rig = self.props.rig as any;
  if (!objects || !rig) return false;
  const id = (key: string) => (typeof objects[key] === "number" ? objects[key] : -1);
  const s = self.state;
  s.turretId = id(rig.turret);
  s.gunId = id(rig.gun);
  s.muzzleId = id(rig.muzzle);
  s.meshes = (rig.meshes || ["2", "4", "6"]).map(id);
  s.wheels = (rig.wheels || []).map((w: any) => ({ id: id(w.key), side: w.side, r: num(w.radius, 0.3), a: 0 }));
  const tp = world.get(s.turretId as number);
  const gp = world.get(s.gunId as number);
  const mz = world.get(s.muzzleId as number);
  if (!tp || !gp || !mz) return false;
  s.turretAt = tp.position;
  s.gunAt = gp.position;
  s.muzzleAt = mz.position;
  return true;
}

// The muzzle in the scene and the barrel's direction, from the tank's pose and joint angles (or,
// under physics, from the muzzle marker itself).
function muzzle(s: any): { at: V3; dir: V3 } {
  if (s.phys) {
    const mz = world.get(s.muzzleId as number);
    if (mz) {
      const w = mz.worldTransform;
      return { at: w.translation as V3, dir: qRot(w.rotation, [1, 0, 0]) };
    }
  }
  const yaw = s.yaw as number;
  const tur = s.turret as number;
  const p = s.pitch as number;
  const dirGun: V3 = [Math.cos(p), 0, Math.sin(p)];
  const m = s.muzzleAt as V3;
  const inGun: V3 = [m[0] * dirGun[0], 0, m[0] * dirGun[2]];
  const ga = s.gunAt as V3;
  const inTurret: V3 = rotZ([ga[0] + inGun[0], ga[1] + inGun[1], ga[2] + inGun[2]], tur);
  const ta = s.turretAt as V3;
  const inTank = rotZ([ta[0] + inTurret[0], ta[1] + inTurret[1], ta[2] + inTurret[2]], yaw);
  return { at: [s.x + inTank[0], s.y + inTank[1], inTank[2]], dir: rotZ(rotZ(dirGun, tur), yaw) };
}

function setPaint(s: any, hull: string, gun: string) {
  const meshes = (s.meshes || []) as number[];
  meshes.forEach((id, i) => {
    const o = world.get(id);
    if (o) o.setComponent({ type: "material", id: i === 2 ? gun : hull });
  });
}

// --- Hooks ----------------------------------------------------------------------------------

export function onStart(self: Self) {
  const s = self.state;
  const t = self.transform;
  s.x = t.translation[0];
  s.y = t.translation[1];
  const q = t.rotation;
  s.yaw = 2 * Math.atan2(q[2], q[3]);
  s.speed = 0;
  s.turn = 0;
  s.turret = 0;
  s.pitch = 0;
  // AI tanks hold their first shot a moment, so a new wave does not fire the instant it rolls in.
  s.reload = num(self.props.first_shot, 1);
  s.armour = num(self.props.armour, 100);
  s.dead = false;
  s.cam = "chase";
  s.phys = self.props.physics === true;
  s.rig = bindRig(self);
  self.setProperty("dead", false);
  self.setProperty("armour", s.armour as number);
  // Obstacles do not move: remember where they are.
  const table = (self.props.obstacles || {}) as any;
  s.obs = world.findAll("obstacle").map((o) => {
    const tags = o.tags;
    const kind = tags.indexOf("bunker") >= 0 ? "bunker" : tags.indexOf("boulder") >= 0 ? "boulder" : "trap";
    const p = o.position;
    return { x: p[0], y: p[1], r: num(table[kind] && table[kind].radius, 1.5), tall: kind !== "trap" };
  });
  if (self.props.control === "ai") {
    s.mode = "patrol";
    s.alert = 0;
    s.aimJitter = [0, 0];
  }
}

export function onStep(self: Self, dt: number) {
  const s = self.state;
  const p = self.props as any;
  if (!s.rig) return;
  if (s.dead) {
    s.deadFor = num(s.deadFor, 0) + dt;
    if (p.control === "ai" && (s.deadFor as number) > 5) self.despawn();
    if (s.phys) readPhysics(self, dt);
    return;
  }
  s.reload = Math.max(0, (s.reload as number) - dt);
  if (s.phys) readPhysics(self, dt);

  const c = p.control === "player" ? playerControls(self, dt) : aiControls(self, dt);
  drive(self, c, dt);
  aimJoints(self, c, dt);
  if (c.fire && (s.reload as number) <= 0) fire(self);
  if (p.control === "player") {
    camera(self, dt);
    gauges(self);
  }
}

export function onMessage(self: Self, name: string, data: any, from: GameObject | null) {
  const s = self.state;
  const p = self.props as any;
  if (name === "hit") {
    if (s.dead) return;
    s.armour = (s.armour as number) - num(data && data.damage, 40);
    self.setProperty("armour", Math.max(0, s.armour as number));
    if (p.control === "ai") {
      s.alert = 8;
    }
    if ((s.armour as number) <= 0) {
      s.dead = true;
      s.deadFor = 0;
      s.speed = 0;
      self.setProperty("dead", true);
      setPaint(s, "burnt", "burnt");
      if (p.control === "player") gauges(self);
      // The gun drops to its stop.
      if (s.phys) {
        physics.drive(self, 0, 0);
        physics.driveJoint(self, "Turret yaw", 0, 3.0e5);
        physics.holdJoint(self, "Gun pitch", num(p.gun_min, -0.1), 2.0e5);
      } else {
        s.pitch = num(p.gun_min, -0.1);
        const gp = world.get(s.gunId as number);
        if (gp) gp.rotation = qAxis(NEG_Y, s.pitch as number);
      }
      const b = world.spawn("Blast", { translation: [s.x as number, s.y as number, 1.5], rotation: [0, 0, 0, 1], scale: [1, 1, 1] });
      b.setProperty("size", 9);
      b.setProperty("life", 1.2);
      const report = { team: p.team, id: self.id, name: self.name, by: (data && data.team) || null };
      // To the rules by name (a message to one object always arrives), and to anyone listening.
      const rules = world.find("Rules");
      if (rules) world.send("knocked_out", report, rules);
      world.send("tank_destroyed", report);
    }
  } else if (name === "respawn" && p.control === "player") {
    const at = (data && data.at) || [s.x, s.y, 0];
    s.x = at[0];
    s.y = at[1];
    s.yaw = num(at[2], 0);
    s.speed = 0;
    if (s.phys) {
      // A teleport: the jointed turret, gun and wheels come along; the tank stops.
      self.transform = { translation: [s.x as number, s.y as number, 0], rotation: qAxis(Z, s.yaw as number), scale: [1, 1, 1] };
      physics.setVelocity(self, [0, 0, 0], [0, 0, 0]);
      physics.holdJoint(self, "Gun pitch", 0, 2.0e5);
      s.last = undefined;
    }
    s.turret = 0;
    s.pitch = 0;
    s.reload = 1;
    s.armour = num(p.armour, 100);
    s.dead = false;
    s.deadFor = 0;
    self.setProperty("dead", false);
    self.setProperty("armour", s.armour as number);
    setPaint(s, p.paint || "camo-forest", "gun-steel");
    gauges(self);
  }
}

// --- Controls -------------------------------------------------------------------------------

interface Controls {
  throttle: number;
  steer: number;
  turretRate: number; // -1..1 of the turret's top rate
  pitchRate: number; // -1..1 of the gun's top rate
  turretTo?: number; // or a target angle (AI)
  pitchTo?: number;
  fire: boolean;
}

function playerControls(self: Self, dt: number): Controls {
  const s = self.state;
  let turretRate = input.action("turret") + input.action("turret_axis");
  let pitchRate = input.action("barrel");
  // Mouse aiming: once the pointer has moved, its offset from the middle of the view turns the
  // turret and lifts the gun (a small dead zone in the middle holds them still).
  const ax = input.action("aim_x");
  const ay = input.action("aim_y");
  if (s.lastAim === undefined) s.lastAim = [ax, ay];
  const last = s.lastAim as number[];
  if (ax !== last[0] || ay !== last[1]) s.mouse = true;
  s.lastAim = [ax, ay];
  if (s.mouse && turretRate === 0 && pitchRate === 0) {
    const dz = (v: number) => (Math.abs(v) < 0.12 ? 0 : (v - Math.sign(v) * 0.12) / 0.38);
    turretRate = -clamp(dz(ax - 0.5), -1, 1);
    pitchRate = -clamp(dz(ay - 0.5), -1, 1);
  }
  if (input.pressed("camera")) {
    s.cam = s.cam === "chase" ? "gunner" : "chase";
    s.armourShown = -1; // redraw the armour line with the view's name
  }
  return {
    throttle: input.action("throttle"),
    steer: clamp(input.action("steer") + input.action("steer_axis"), -1, 1),
    turretRate: clamp(turretRate, -1, 1),
    pitchRate: clamp(pitchRate, -1, 1),
    fire: input.pressed("fire"),
  };
}

// The first living tank of the other side.
function enemyOf(self: Self): GameObject | null {
  const other = self.props.team === "player" ? "enemy" : "player";
  const all = world.findAll(other);
  for (const o of all) {
    if (o.getProperty("dead") !== true) return o;
  }
  return null;
}

function aiControls(self: Self, dt: number): Controls {
  const s = self.state;
  const p = self.props as any;
  const c: Controls = { throttle: 0, steer: 0, turretRate: 0, pitchRate: 0, fire: false };
  const target = enemyOf(self);
  s.alert = Math.max(0, num(s.alert, 0) - dt);

  let tx = 0, ty = 0, tz = 1.2, dist = 1e9;
  if (target) {
    const tp = target.position;
    tx = tp[0];
    ty = tp[1];
    dist = Math.hypot(tx - (s.x as number), ty - (s.y as number));
    // The target's velocity, smoothed, for the lead.
    const lt = s.lastTarget as number[] | undefined;
    if (lt && dt > 0) {
      const vx = (tx - lt[0]) / dt, vy = (ty - lt[1]) / dt;
      const tv = (s.targetVel as number[]) || [0, 0];
      const k = Math.min(1, dt * 4);
      s.targetVel = [tv[0] + (vx - tv[0]) * k, tv[1] + (vy - tv[1]) * k];
    }
    s.lastTarget = [tx, ty];
  }
  const sees = target != null && dist < num(p.sight, 90) && clearLine(s, s.x as number, s.y as number, tx, ty);
  if (sees && (dist < num(p.engage, 70) || (s.alert as number) > 0)) s.mode = "engage";
  else if (s.mode === "engage" && (!target || dist > num(p.sight, 90) * 1.2)) s.mode = "patrol";

  // --- Hull: patrol between random waypoints, or hold a stand-off and circle the target.
  let heading = s.yaw as number;
  let throttle = 0;
  if (s.mode === "engage" && target) {
    const bearing = Math.atan2(ty - (s.y as number), tx - (s.x as number));
    const standoff = num(p.standoff, 35);
    if (dist > standoff + 12) {
      heading = bearing;
      throttle = 0.7;
    } else if (dist < standoff - 12) {
      heading = bearing + Math.PI;
      throttle = 0.6;
    } else {
      if (s.circle === undefined) s.circle = random.next() < 0.5 ? 1 : -1;
      heading = bearing + (s.circle as number) * Math.PI / 2;
      throttle = 0.45;
    }
  } else {
    let wp = s.wp as number[] | undefined;
    if (!wp || Math.hypot(wp[0] - (s.x as number), wp[1] - (s.y as number)) < 6 || num(s.wpTime, 0) > 30) {
      wp = pickWaypoint(self);
      s.wp = wp;
      s.wpTime = 0;
    }
    s.wpTime = num(s.wpTime, 0) + dt;
    heading = Math.atan2(wp[1] - (s.y as number), wp[0] - (s.x as number));
    throttle = 0.55;
  }
  heading += avoid(self, heading);
  const err = wrap(heading - (s.yaw as number));
  c.steer = clamp(err * 2, -1, 1);
  c.throttle = Math.abs(err) > 1.2 ? 0.15 : throttle;

  // --- Gun: lead the target and lift for the drop.
  if (s.mode === "engage" && target) {
    const m = muzzle(s);
    const v = num(p.muzzle_speed, 150);
    const tv = (s.targetVel as number[]) || [0, 0];
    let t = dist / v;
    let ax = tx, ay = ty;
    for (let i = 0; i < 3; i++) {
      ax = tx + tv[0] * t;
      ay = ty + tv[1] * t;
      t = Math.hypot(ax - m.at[0], ay - m.at[1]) / v;
    }
    const jit = (s.aimJitter as number[]) || [0, 0];
    const horiz = Math.hypot(ax - m.at[0], ay - m.at[1]);
    const dz = tz - m.at[2];
    // The low solution of the ballistic arc; straight at it if out of reach.
    const disc = v * v * v * v - G * (G * horiz * horiz + 2 * dz * v * v);
    const elev = disc >= 0 ? Math.atan((v * v - Math.sqrt(disc)) / (G * horiz)) : Math.atan2(dz, horiz);
    c.turretTo = wrap(Math.atan2(ay - m.at[1], ax - m.at[0]) - (s.yaw as number) + jit[0]);
    c.pitchTo = elev + jit[1];
    const yawErr = Math.abs(wrap((c.turretTo as number) - (s.turret as number)));
    const pitchErr = Math.abs((c.pitchTo as number) - (s.pitch as number));
    const tol = num(p.aim_tolerance, 0.025);
    c.fire = sees && yawErr < tol && pitchErr < tol * 2 && dist < num(p.engage, 70) + 15;
  } else {
    // Patrol: the turret looks ahead and sweeps slowly.
    c.turretTo = 0.5 * Math.sin(time.now * 0.3 + self.id);
    c.pitchTo = 0;
  }
  return c;
}

// A clear line of fire over low cover (tank traps are lower than the guns).
function clearLine(s: any, x0: number, y0: number, x1: number, y1: number): boolean {
  const dx = x1 - x0, dy = y1 - y0;
  const len2 = dx * dx + dy * dy || 1;
  for (const o of (s.obs || []) as any[]) {
    if (!o.tall) continue;
    const t = clamp(((o.x - x0) * dx + (o.y - y0) * dy) / len2, 0, 1);
    const px = x0 + dx * t - o.x, py = y0 + dy * t - o.y;
    if (px * px + py * py < o.r * o.r * 0.5) return false;
  }
  return true;
}

// A point in the open, away from obstacles and the wall.
function pickWaypoint(self: Self): number[] {
  const s = self.state;
  const half = num(self.props.arena_half, 80) - 12;
  for (let i = 0; i < 12; i++) {
    const x = random.range(-half * 0.2, half);
    const y = random.range(-half, half);
    let ok = true;
    for (const o of (s.obs || []) as any[]) {
      if (Math.hypot(o.x - x, o.y - y) < o.r + 8) ok = false;
    }
    if (ok) return [x, y];
  }
  return [0, 0];
}

// A steering correction away from whatever lies ahead.
function avoid(self: Self, heading: number): number {
  const s = self.state;
  const r = num(self.props.radius, 3.5);
  const look = 6 + Math.abs(s.speed as number) * 1.2;
  const ax = (s.x as number) + Math.cos(heading) * look, ay = (s.y as number) + Math.sin(heading) * look;
  let turn = 0;
  const push = (ox: number, oy: number, or: number) => {
    const d = Math.hypot(ax - ox, ay - oy);
    if (d < or + r + 1) {
      const side = Math.cos(heading) * (oy - (s.y as number)) - Math.sin(heading) * (ox - (s.x as number));
      turn += (side > 0 ? -1 : 1) * 0.9;
    }
  };
  for (const o of (s.obs || []) as any[]) push(o.x, o.y, o.r);
  const half = num(self.props.arena_half, 80) - r - 2;
  if (Math.abs(ax) > half || Math.abs(ay) > half) turn += wrap(Math.atan2(-(s.y as number), -(s.x as number)) - heading) > 0 ? 1.2 : -1.2;
  return clamp(turn, -1.5, 1.5);
}

// --- Motion ---------------------------------------------------------------------------------

// Under physics: the tank's place, speed, turn and joint angles, read back off the objects.
function readPhysics(self: Self, dt: number) {
  const s = self.state;
  const t = self.transform;
  const fwd = qRot(t.rotation, [1, 0, 0]);
  const x = t.translation[0], y = t.translation[1];
  const yaw = Math.atan2(fwd[1], fwd[0]);
  const last = s.last as number[] | undefined;
  if (last && dt > 0) {
    const vx = (x - last[0]) / dt, vy = (y - last[1]) / dt;
    s.vel = [vx, vy, 0];
    s.speed = vx * Math.cos(yaw) + vy * Math.sin(yaw);
    s.turn = wrap(yaw - last[2]) / dt;
  }
  s.last = [x, y, yaw];
  s.x = x;
  s.y = y;
  s.yaw = yaw;
  const tp = world.get(s.turretId as number);
  const gp = world.get(s.gunId as number);
  if (tp) s.turret = wrap(2 * Math.atan2(tp.rotation[2], tp.rotation[3]));
  if (gp) s.pitch = -2 * Math.atan2(gp.rotation[1], gp.rotation[3]);
}

function drive(self: Self, c: Controls, dt: number) {
  const s = self.state;
  const p = self.props as any;
  if (s.phys) {
    // The vehicle helper holds a speed (throttle x top speed) and a turn rate; steering is
    // gentler at speed, and its +1 turns right where this tank's +1 turns left.
    const max = num(p.max_speed, 9);
    const speedFrac = max > 0 ? Math.min(1, Math.abs(s.speed as number) / max) : 0;
    const steer = clamp(c.steer * (1 - 0.35 * speedFrac), -1, 1);
    const want = [c.throttle, steer];
    const had = s.driving as number[] | undefined;
    if (!had || had[0] !== want[0] || had[1] !== want[1]) {
      physics.drive(self, c.throttle, -steer);
      s.driving = want;
    }
    return;
  }
  const max = num(p.max_speed, 9), rev = num(p.reverse_speed, 4), acc = num(p.accel, 4);
  const want = c.throttle >= 0 ? c.throttle * max : c.throttle * rev;
  const braking = want * (s.speed as number) < 0 || Math.abs(want) < Math.abs(s.speed as number);
  s.speed = approach(s.speed as number, want, (braking ? acc * 2 : acc) * dt);
  // Steering is slower at speed, and a tracked hull can pivot on the spot.
  const speedFrac = max > 0 ? Math.min(1, Math.abs(s.speed as number) / max) : 0;
  s.turn = c.steer * num(p.turn_rate, 0.6) * (1 - 0.35 * speedFrac);
  s.yaw = wrap((s.yaw as number) + (s.turn as number) * dt);
  const yaw = s.yaw as number;
  let x = (s.x as number) + Math.cos(yaw) * (s.speed as number) * dt;
  let y = (s.y as number) + Math.sin(yaw) * (s.speed as number) * dt;

  // Push out of obstacles, other tanks and the wall; scrub speed on contact.
  const r = num(p.radius, 3.5);
  let bumped = false;
  const out = (ox: number, oy: number, or: number) => {
    const dx = x - ox, dy = y - oy;
    const d = Math.hypot(dx, dy);
    const min = or + r * 0.8;
    if (d < min && d > 1e-6) {
      x = ox + (dx / d) * min;
      y = oy + (dy / d) * min;
      bumped = true;
    }
  };
  for (const o of (s.obs || []) as any[]) out(o.x, o.y, o.r * 0.8);
  for (const t of world.findAll("tank")) {
    if (t.id === self.id) continue;
    const tp = t.position;
    out(tp[0], tp[1], 3.0);
  }
  const half = num(p.arena_half, 80) - r * 0.6;
  if (Math.abs(x) > half || Math.abs(y) > half) bumped = true;
  x = clamp(x, -half, half);
  y = clamp(y, -half, half);
  if (bumped) s.speed = (s.speed as number) * 0.6;
  s.x = x;
  s.y = y;
  self.transform = { translation: [x, y, 0], rotation: qAxis(Z, yaw), scale: [1, 1, 1] };

  // The running gear: each side's wheels turn at that side's track speed.
  const half_track = num(p.track_half, 1.4);
  const vL = (s.speed as number) - (s.turn as number) * half_track;
  const vR = (s.speed as number) + (s.turn as number) * half_track;
  if (Math.abs(vL) + Math.abs(vR) > 1e-4) {
    for (const w of (s.wheels || []) as any[]) {
      w.a = wrap(w.a + ((w.side === "L" ? vL : vR) / w.r) * dt);
      const o = world.get(w.id);
      if (o) o.rotation = qAxis(Y, w.a);
    }
  }
}

function aimJoints(self: Self, c: Controls, dt: number) {
  const s = self.state;
  const p = self.props as any;
  if (s.phys) {
    // Joint motors at the turret's and gun's own rates; the gun's CAD limits hold in physics.
    const tRate = num(p.turret_rate, 0.6), pRate = num(p.pitch_rate, 0.3);
    const yawRate = c.turretTo !== undefined ? clamp(wrap(c.turretTo - (s.turret as number)) * 6, -1, 1) * tRate : c.turretRate * tRate;
    const pitchRate = c.pitchTo !== undefined ? clamp(((c.pitchTo as number) - (s.pitch as number)) * 6, -1, 1) * pRate : c.pitchRate * pRate;
    const had = s.aiming as number[] | undefined;
    if (!had || Math.abs(had[0] - yawRate) > 1e-4) physics.driveJoint(self, "Turret yaw", yawRate, 3.0e5);
    if (!had || Math.abs(had[1] - pitchRate) > 1e-4) physics.driveJoint(self, "Gun pitch", pitchRate, 2.0e5);
    s.aiming = [yawRate, pitchRate];
    return;
  }
  const tr = num(p.turret_rate, 0.6) * dt, pr = num(p.pitch_rate, 0.3) * dt;
  const before = [s.turret, s.pitch];
  if (c.turretTo !== undefined) {
    const e = wrap(c.turretTo - (s.turret as number));
    s.turret = wrap((s.turret as number) + clamp(e, -tr, tr));
  } else {
    s.turret = wrap((s.turret as number) + c.turretRate * tr);
  }
  const pitchTo = c.pitchTo !== undefined ? c.pitchTo : (s.pitch as number) + c.pitchRate * pr;
  s.pitch = clamp(approach(s.pitch as number, pitchTo, pr), num(p.gun_min, -0.14), num(p.gun_max, 0.35));
  if (before[0] !== s.turret) {
    const tp = world.get(s.turretId as number);
    if (tp) tp.rotation = qAxis(Z, s.turret as number);
  }
  if (before[1] !== s.pitch) {
    const gp = world.get(s.gunId as number);
    if (gp) gp.rotation = qAxis(NEG_Y, s.pitch as number);
  }
}

function fire(self: Self) {
  const s = self.state;
  const p = self.props as any;
  const m = muzzle(s);
  const v = num(p.muzzle_speed, 150);
  const yaw = s.yaw as number;
  const sp = s.speed as number;
  const vel: V3 = [m.dir[0] * v + Math.cos(yaw) * sp, m.dir[1] * v + Math.sin(yaw) * sp, m.dir[2] * v];
  const horiz = Math.hypot(m.dir[0], m.dir[1]);
  const rot = qMul(qAxis(Z, Math.atan2(m.dir[1], m.dir[0])), qAxis(Y, -Math.atan2(m.dir[2], horiz)));
  // Under physics the round leaves a little ahead of the muzzle, clear of the gun's collider,
  // and starts at the muzzle velocity as its body's initial velocity.
  const from: V3 = s.phys ? [m.at[0] + m.dir[0] * 0.8, m.at[1] + m.dir[1] * 0.8, m.at[2] + m.dir[2] * 0.8] : m.at;
  const shell = world.spawn("Shell", { translation: from, rotation: rot, scale: [4, 4, 4] });
  if (s.phys) shell.setComponent({ type: "rigid_body", kind: "dynamic", mass: 20, initial_velocity: vel });
  shell.setProperty("velocity", vel);
  shell.setProperty("shooter", self.id);
  shell.setProperty("team", p.team);
  shell.setProperty("damage", num(p.damage, 40) + random.int(0, 15));
  const flash = world.spawn("Blast", { translation: m.at, rotation: [0, 0, 0, 1], scale: [0.3, 0.3, 0.3] });
  flash.setProperty("size", 2.2);
  flash.setProperty("life", 0.18);
  s.reload = num(p.reload, 3);
  if (p.control === "ai") {
    const acc = num(p.accuracy, 0.012);
    s.aimJitter = [random.range(-acc, acc), random.range(-acc, acc)];
  }
  world.send("fired", { team: p.team, id: self.id });
}

function qMul(a: Q4, b: Q4): Q4 {
  return [
    a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
    a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
    a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
    a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
  ];
}

// --- Player's view --------------------------------------------------------------------------

// Chase: behind and above, looking where the turret points. Gunner: at the sight beside the
// gun, looking down the barrel.
function camera(self: Self, dt: number) {
  const s = self.state;
  const cam = world.find("Camera");
  if (!cam) return;
  const look = (s.yaw as number) + (s.turret as number);
  let at: V3;
  let dir: V3;
  if (s.cam === "gunner") {
    // The sight sits beside the mantlet, above the bore: in the turret's frame, off the gun pivot.
    const ga = s.gunAt as V3;
    const ta = s.turretAt as V3;
    const local = rotZ([ga[0] + 0.2, ga[1] + 0.55, ga[2] + 0.45], s.turret as number);
    const inTank = rotZ([ta[0] + local[0], ta[1] + local[1], ta[2] + local[2]], s.yaw as number);
    at = [(s.x as number) + inTank[0], (s.y as number) + inTank[1], inTank[2]];
    dir = muzzle(s).dir;
    s.camAt = at;
  } else {
    const want: V3 = [(s.x as number) - Math.cos(look) * 16, (s.y as number) - Math.sin(look) * 16, 6.5];
    const prev = (s.camAt as V3) || want;
    const k = Math.min(1, dt * 5);
    at = [prev[0] + (want[0] - prev[0]) * k, prev[1] + (want[1] - prev[1]) * k, prev[2] + (want[2] - prev[2]) * k];
    s.camAt = at;
    const target: V3 = [(s.x as number) + Math.cos(look) * 10, (s.y as number) + Math.sin(look) * 10, 1.8];
    dir = [target[0] - at[0], target[1] - at[1], target[2] - at[2]];
  }
  cam.transform = { translation: at, rotation: lookRotation(dir), scale: [1, 1, 1] };
}

// The armour and reload gauges in front of the lens (the score gauge is the rules').
function gauges(self: Self) {
  const s = self.state;
  const p = self.props as any;
  const len = 0.5;
  const set = (name: string, frac: number) => {
    const g = world.find(name);
    if (!g) return;
    const t = g.transform;
    const want = Math.max(0.001, len * clamp(frac, 0, 1));
    if (Math.abs(t.scale[0] - want) > 1e-4) g.transform = { translation: t.translation, rotation: t.rotation, scale: [want, t.scale[1], t.scale[2]] };
  };
  set("Armour gauge", (s.armour as number) / num(p.armour, 100));
  const shown = Math.max(0, Math.round(s.armour as number));
  if (s.armourShown !== shown) {
    s.armourShown = shown;
    world.send("hud", { slot: "b_armour", text: "Armour " + shown + " / " + num(p.armour, 100) + (s.cam === "gunner" ? "   [gunner's sight]" : "") });
  }
  set("Reload gauge", 1 - (s.reload as number) / num(p.reload, 3));
}
