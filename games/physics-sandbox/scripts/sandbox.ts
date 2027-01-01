// Physics sandbox rules: counts what the physics bridge reports, for the HUD and for headless
// checks: crates knocked over (a crate that has tipped or dropped from where it stood) and hits.
// C steps the camera between the yard, the crane and the trebuchet.

type V3 = [number, number, number];

const VIEWS: [V3, V3][] = [
  [[-16, -24, 12], [-2, -2, 2]],
  [[14, -11, 8], [5, 1, 2]],
  [[2, -27, 7], [-10, -12, 3]],
];

// The rotation that points a camera (looking along its -Z, +Y up) from eye at target.
function lookAt(eye: V3, target: V3): number[] {
  const n = (v: V3): V3 => {
    const l = Math.hypot(v[0], v[1], v[2]) || 1;
    return [v[0] / l, v[1] / l, v[2] / l];
  };
  const z = n([eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]]);
  const x = n([-z[1], z[0], 0]);
  const y: V3 = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
  const tr = x[0] + y[1] + z[2];
  if (tr > 0) {
    const s = Math.sqrt(tr + 1) * 2;
    return [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s];
  }
  if (x[0] > y[1] && x[0] > z[2]) {
    const s = Math.sqrt(1 + x[0] - y[1] - z[2]) * 2;
    return [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s];
  }
  if (y[1] > z[2]) {
    const s = Math.sqrt(1 + y[1] - x[0] - z[2]) * 2;
    return [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s];
  }
  const s = Math.sqrt(1 + z[2] - x[0] - y[1]) * 2;
  return [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s];
}

export function onStart(self: Self) {
  self.state.hits = 0;
  self.state.down = 0;
  self.state.view = 0;
  self.state.start = world.findAll("crate").map((c) => [c.id, c.position[2]]);
  world.send("hud", { slot: "a_title", text: "Physics sandbox   C: camera" });
}

export function onMessage(self: Self, name: string) {
  if (name === "stone_hit") self.state.hits = (self.state.hits as number) + 1;
}

export function onStep(self: Self) {
  if (input.pressed("camera")) {
    const v = ((self.state.view as number) + 1) % VIEWS.length || 0;
    self.state.view = v;
    const cam = world.find("Camera");
    const [eye, at] = VIEWS[v];
    if (cam) cam.transform = { translation: eye, rotation: lookAt(eye, at), scale: [1, 1, 1] };
  }
  if (time.frame % 30 !== 0) return;
  let down = 0;
  for (const [id, z] of self.state.start as number[][]) {
    const c = world.get(id);
    if (c && c.position[2] < z - 0.2) down++;
  }
  if (down !== self.state.down) {
    self.state.down = down;
    world.send("crates_down", { count: down });
    world.send("hud", { slot: "crates", text: "Crates knocked down: " + down });
  }
}
