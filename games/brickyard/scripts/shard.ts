// A glass shard: a broken glass brick's Logic Graph spawns a few; each flies out from where the
// brick stood, spinning and falling, and is gone after `life` seconds.
//
// Properties: life (seconds).

export function onStart(self: Self) {
  const a = random.range(0, 6.283);
  const v = random.range(0.25, 0.6);
  self.state.vx = v * Math.cos(a);
  self.state.vy = v * Math.sin(a);
  self.state.vz = random.range(0.4, 0.9);
  self.state.spin = random.range(-14, 14);
  self.state.turn = random.range(0, 6.283);
  self.state.age = 0;
}

export function onStep(self: Self, dt: number) {
  const life = typeof self.props.life === "number" ? self.props.life : 0.9;
  const age = (self.state.age as number) + dt;
  self.state.age = age;
  if (age >= life) {
    self.despawn();
    return;
  }
  const vz = (self.state.vz as number) - 9.81 * dt;
  self.state.vz = vz;
  const p = self.position;
  let z = p[2] + vz * dt;
  if (z < 0) {
    // Skitter along the floor.
    z = 0;
    self.state.vz = -vz * 0.3;
    self.state.vx = (self.state.vx as number) * 0.6;
    self.state.vy = (self.state.vy as number) * 0.6;
  }
  const turn = (self.state.turn as number) + (self.state.spin as number) * dt;
  self.state.turn = turn;
  self.transform = {
    translation: [p[0] + (self.state.vx as number) * dt, p[1] + (self.state.vy as number) * dt, z],
    rotation: [0, 0, Math.sin(turn / 2), Math.cos(turn / 2)],
    scale: [1, 1, 1],
  };
}
