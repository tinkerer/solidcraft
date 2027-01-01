// Iron Tread showroom: the light tank you can use. Its controls (the "usable" component in
// game.json) arrive here as onUse; the turret and gun jogs move their pivots in the player
// directly (the controls' "drive"), so this script only fires, drives and stops.
// See docs/game-engine/wiki/player.md ("Controls").

type V3 = [number, number, number];

const WHEELS = [
  "Sprocket L pivot", "Idler L pivot", "Sprocket R pivot", "Idler R pivot",
  "Road wheel L1 pivot", "Road wheel L2 pivot", "Road wheel L3 pivot", "Road wheel L4 pivot", "Road wheel L5 pivot",
  "Road wheel R1 pivot", "Road wheel R2 pivot", "Road wheel R3 pivot", "Road wheel R4 pivot", "Road wheel R5 pivot",
];
const WHEEL_RADIUS = 0.36;
const TRAVEL = 9;
const RECOIL_S = 0.35;

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

function status(self: Self) {
  const engine = num(self.control("engine"), 0) >= 0.5 ? "engine on" : "engine off";
  const dir = num(self.control("direction"), 0) === 0 ? "forward" : "reverse";
  const speed = num(self.control("speed"), 0).toFixed(1);
  world.send("hud", { slot: "b-status", text: `${engine} · ${dir} ${speed} m/s · shots ${num(self.state.shots, 0)}` });
}

export function onStart(self: Self) {
  self.state.x = self.position[0];
  self.state.wheel = 0;
  self.state.shots = 0;
  self.state.fired = -10;
  const gun = world.find("Gun");
  self.state.gunX = gun ? gun.position[0] : 0;
  world.send("hud", { slot: "a-title", text: "Iron Tread showroom · click the tank to use it" });
  status(self);
}

function fire(self: Self) {
  const muzzle = world.find("Muzzle");
  if (!muzzle) return;
  const t = muzzle.worldTransform;
  world.spawn("Shell", { translation: t.translation, rotation: t.rotation });
  self.state.shots = num(self.state.shots, 0) + 1;
  self.state.fired = time.now;
  world.send("timeline.mark", "Shot " + self.state.shots);
}

export function onUse(self: Self, control: string, value: number) {
  if (control === "fire") fire(self);
  if (control === "e_stop") {
    self.setControl("engine", 0);
    self.setControl("speed", 0);
    world.send("hud", { slot: "c-alert", text: "Emergency stop" });
  } else if (control === "engine" && value >= 0.5) {
    world.send("hud", { slot: "c-alert", text: "" });
  }
  status(self);
}

export function onStep(self: Self, dt: number) {
  const on = num(self.control("engine"), 0) >= 0.5;
  const dir = num(self.control("direction"), 0) === 0 ? 1 : -1;
  const v = on ? num(self.control("speed"), 0) * dir : 0;
  let x = num(self.state.x, 0) + v * dt;
  x = Math.max(-TRAVEL, Math.min(TRAVEL, x));
  const moved = x - num(self.state.x, 0);
  self.state.x = x;
  const p = self.position;
  self.position = [x, p[1], p[2]];
  // The wheels roll with the distance.
  const a = num(self.state.wheel, 0) + moved / WHEEL_RADIUS;
  self.state.wheel = a;
  for (const name of WHEELS) {
    const w = world.find(name);
    if (w) w.rotation = [0, Math.sin(a / 2), 0, Math.cos(a / 2)];
  }
  // Recoil: the gun slides back in its cradle and returns.
  const gun = world.find("Gun");
  if (gun) {
    const s = (time.now - num(self.state.fired, -10)) / RECOIL_S;
    const back = s >= 0 && s < 1 ? 0.28 * Math.sin(Math.PI * s) : 0;
    const g = gun.position;
    gun.position = [num(self.state.gunX, 0) - back, g[1], g[2]];
  }
  if (time.frame % 15 === 0) status(self);
}
