// Physics sandbox: the jib crane, on its root object.
//
// The crane is a rig of pivots on the CAD joints (Slew, Luff, Hoist), each a body on a scene
// joint; this behaviour only runs their joint motors: J / L slew, I / K luff the jib, U / O lower
// and raise the hook. G grabs the crate under the hook (a fixed joint from the crate to the hook
// block, switched on with setComponent) and lets it go again.
//
// Properties: slew_rate, luff_rate (rad/s), hoist_rate (m/s), slew_force, luff_force (N·m),
// hoist_force (N), reach (m: how far from the hook plate a crate may be to be grabbed).

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

// A vector turned by a quaternion.
function rot(q: number[], v: number[]): number[] {
  const [x, y, z, w] = q;
  const tx = 2 * (y * v[2] - z * v[1]), ty = 2 * (z * v[0] - x * v[2]), tz = 2 * (x * v[1] - y * v[0]);
  return [v[0] + w * tx + (y * tz - z * ty), v[1] + w * ty + (z * tx - x * tz), v[2] + w * tz + (x * ty - y * tx)];
}

// The bottom of the hook plate, in the scene.
function hookPoint(): number[] | null {
  const hook = world.find("Hoist pivot");
  if (!hook) return null;
  const w = hook.worldTransform;
  const d = rot(w.rotation, [0, 0, -0.47]);
  return [w.translation[0] + d[0], w.translation[1] + d[1], w.translation[2] + d[2]];
}

export function onStart(self: Self) {
  self.state.rates = [0, 0, 0];
  self.state.holding = -1;
  world.send("hud", { slot: "crane", text: "Crane: J/L slew, I/K luff, U/O hoist, G grab" });
}

export function onStep(self: Self) {
  const p = self.props as any;
  const want = [
    input.action("slew") * num(p.slew_rate, 0.35),
    input.action("luff") * num(p.luff_rate, 0.15),
    input.action("hoist") * num(p.hoist_rate, 0.8),
  ];
  const had = self.state.rates as number[];
  const names = ["Slew", "Luff", "Hoist"];
  const forces = [num(p.slew_force, 4e6), num(p.luff_force, 1.2e7), num(p.hoist_force, 2e5)];
  for (let i = 0; i < 3; i++) {
    // A rate of 0 holds the joint where it is (the motor brakes it).
    if (!had || had[i] !== want[i] || time.frame < 2) physics.driveJoint(self, names[i], want[i], forces[i]);
  }
  self.state.rates = want;
  if (input.pressed("grab")) grab(self);
}

function grab(self: Self) {
  const held = self.state.holding as number;
  if (held >= 0) {
    const c = world.get(held);
    if (c) c.setComponent({ type: "custom", kind: "joint", data: { name: "Grab", kind: "fixed", enabled: false } });
    self.state.holding = -1;
    world.send("crate_released", { crate: held });
    world.send("hud", { slot: "grab", text: "Let go" });
    return;
  }
  const at = hookPoint();
  const hook = world.find("Hoist pivot");
  if (!at || !hook) return;
  const reach = num(self.props.reach, 0.9);
  let best: GameObject | null = null;
  let bestD = reach;
  for (const c of world.findAll("crate")) {
    const q = c.position;
    const d = Math.hypot(q[0] - at[0], q[1] - at[1], q[2] + 0.25 - at[2]);
    if (d < bestD) {
      bestD = d;
      best = c;
    }
  }
  if (!best) {
    world.send("hud", { slot: "grab", text: "Nothing under the hook" });
    return;
  }
  best.setComponent({ type: "custom", kind: "joint", data: { name: "Grab", kind: "fixed", connected: hook.id, collide: false } });
  self.state.holding = best.id;
  world.send("crate_grabbed", { crate: best.id });
  world.send("hud", { slot: "grab", text: "Holding " + best.name });
}
