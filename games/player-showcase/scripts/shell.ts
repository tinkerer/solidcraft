// A shell from the showroom tank: flies along its +X at props.speed m/s, falls, and leaves a
// blast where it lands (or after props.life seconds).

type V3 = [number, number, number];

function rotate(q: number[], v: V3): V3 {
  const [x, y, z, w] = q;
  const ix = w * v[0] + y * v[2] - z * v[1];
  const iy = w * v[1] + z * v[0] - x * v[2];
  const iz = w * v[2] + x * v[1] - y * v[0];
  const iw = -x * v[0] - y * v[1] - z * v[2];
  return [ix * w + iw * -x + iy * -z - iz * -y, iy * w + iw * -y + iz * -x - ix * -z, iz * w + iw * -z + ix * -y - iy * -x];
}

export function onStart(self: Self) {
  const speed = (self.props.speed as number) ?? 90;
  self.state.v = rotate(self.rotation, [speed, 0, 0]);
  self.state.t = 0;
}

export function onStep(self: Self, dt: number) {
  const v = self.state.v as V3;
  const p = self.position;
  const next: V3 = [p[0] + v[0] * dt, p[1] + v[1] * dt, p[2] + v[2] * dt];
  self.state.v = [v[0], v[1], v[2] - 9.81 * dt];
  self.state.t = (self.state.t as number) + dt;
  self.position = next;
  if (next[2] <= 0.05 || (self.state.t as number) > ((self.props.life as number) ?? 2.5)) {
    world.spawn("Blast", [next[0], next[1], Math.max(next[2], 0)]);
    self.despawn();
  }
}
