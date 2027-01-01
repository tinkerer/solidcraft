// Physics sandbox: the trebuchet's stone ball. Reports what it hits (the physics bridge's
// collision events) and how far it flew.

export function onStart(self: Self) {
  self.state.from = self.position;
  self.state.best = 0;
}

export function onCollision(self: Self, other: GameObject, impulse: number) {
  if (other.hasTag("crate")) world.send("stone_hit", { crate: other.name, impulse });
  else if (other.hasTag("ground")) {
    const a = self.state.from as number[];
    const p = self.position;
    const d = Math.hypot(p[0] - a[0], p[1] - a[1]);
    if (d > 2) {
      world.send("stone_landed", { distance: d });
      world.send("hud", { slot: "throw", text: "Thrown " + d.toFixed(1) + " m" });
    }
  }
}
