// The turret drill: the tank's pose is a pure function of the game time (time.now), so the
// player seeks this scene exactly ("seek": "pure" in game.json) and the timeline can be
// scrubbed both ways. Nothing is kept between steps.
//
//  0–2 s  ready          2–4 s  traverse left   4.5 s  fire
//  6–8 s  traverse right 8–9.5 s elevate        10.5 s fire      11–12 s back to rest

type V3 = [number, number, number];

const PIVOT: V3 = [-0.1, 0, 1.4]; // the turret pivot in the tank's frame
const GUN: V3 = [1.0656, 0, 0.265]; // the gun pivot in the turret pivot's frame
const MUZZLE = 3.716; // the muzzle along the gun
const SHOTS = [4.5, 10.5];
const SPEED = 90;

function ease(a: number, b: number, t0: number, t1: number, t: number): number {
  if (t <= t0) return a;
  if (t >= t1) return b;
  const s = (t - t0) / (t1 - t0);
  return a + (b - a) * s * s * (3 - 2 * s);
}

function yaw(t: number): number {
  if (t < 6) return ease(0, 0.9, 2, 4, t);
  if (t < 11) return ease(0.9, -0.7, 6, 8, t);
  return ease(-0.7, 0, 11, 12, t);
}

function elevation(t: number): number {
  if (t < 8) return 0.05;
  if (t < 11) return ease(0.05, 0.22, 8, 9.5, t);
  return ease(0.22, 0.05, 11, 12, t);
}

function muzzle(t: number): { at: V3; dir: V3 } {
  const y = yaw(t);
  const e = elevation(t);
  const cy = Math.cos(y), sy = Math.sin(y), ce = Math.cos(e), se = Math.sin(e);
  const dir: V3 = [ce * cy, ce * sy, se];
  const g: V3 = [PIVOT[0] + GUN[0] * cy, PIVOT[1] + GUN[0] * sy, PIVOT[2] + GUN[2]];
  return { at: [g[0] + dir[0] * MUZZLE, g[1] + dir[1] * MUZZLE, g[2] + dir[2] * MUZZLE], dir };
}

export function onStart(self: Self) {
  world.send("hud", { slot: "a-title", text: "Turret drill · scrub the timeline, it is a pure function of time" });
}

export function onStep(self: Self, dt: number) {
  const t = time.now;
  const turret = world.find("Turret pivot");
  const gun = world.find("Gun pivot");
  const y = yaw(t);
  const e = elevation(t);
  if (turret) turret.rotation = [0, 0, Math.sin(y / 2), Math.cos(y / 2)];
  // Elevation turns the gun about -Y (its muzzle goes up).
  if (gun) gun.rotation = [0, -Math.sin(e / 2), 0, Math.cos(e / 2)];
  // The shell in flight, if one is: where a shell fired at the shot time is now.
  const shell = world.find("Drill shell");
  if (shell) {
    let at: V3 = [0, 0, -50];
    for (const s of SHOTS) {
      const f = t - s;
      if (f >= 0 && f < 1.6) {
        const m = muzzle(s);
        at = [m.at[0] + m.dir[0] * SPEED * f, m.at[1] + m.dir[1] * SPEED * f, m.at[2] + m.dir[2] * SPEED * f - 4.905 * f * f];
        const q = [0, -Math.sin(elevation(s) / 2), Math.sin(yaw(s) / 2), 1];
        const n = Math.hypot(q[0], q[1], q[2], q[3]);
        shell.rotation = [q[0] / n, q[1] / n, q[2] / n, q[3] / n];
      }
    }
    shell.position = at;
  }
}
