// The boulder: WASD / arrow keys / left stick roll it about the turntable, kept inside a ring.
// It also writes the HUD (see docs/game-engine/wiki/player.md, "HUD").

interface MoverState { moved: number; boosts: number }

export function onStart(self: Self) {
  self.state.moved = 0;
  self.state.boosts = 0;
  world.send("hud", { slot: "a-title", text: "SolidCraft Player demo: a CAD tank turned by a Logic Graph, a boulder moved by TypeScript" });
  world.send("hud", { slot: "b-help", text: "WASD / arrows move the boulder · Space spins the turntable faster · P pause · [ ] time scale" });
}

export function onStep(self: Self, dt: number) {
  const s = self.state as any as MoverState;
  const speed = (self.props.speed as number) ?? 2;
  const limit = (self.props.limit as number) ?? 4;
  const dx = input.action("move_x") * speed * dt;
  const dy = input.action("move_y") * speed * dt;
  const p = self.position;
  let x = p[0] + dx;
  let y = p[1] + dy;
  const r = Math.hypot(x, y);
  if (r > limit) {
    x = (x / r) * limit;
    y = (y / r) * limit;
  }
  self.position = [x, y, p[2]];
  s.moved += Math.hypot(dx, dy);
  if (input.pressed("boost")) {
    s.boosts += 1;
  }
  if (time.frame % 6 === 0) {
    world.send("hud", {
      slot: "c-status",
      text: `boulder at (${x.toFixed(2)}, ${y.toFixed(2)}) m · rolled ${s.moved.toFixed(2)} m · boosts ${s.boosts} · t = ${time.now.toFixed(1)} s`,
    });
  }
}
