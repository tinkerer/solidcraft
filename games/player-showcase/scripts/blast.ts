// A blast: grows to props.size over props.life seconds, then goes.
export function onStart(self: Self) {
  self.state.t = 0;
}

export function onStep(self: Self, dt: number) {
  const life = (self.props.life as number) ?? 0.6;
  const size = (self.props.size as number) ?? 2.5;
  const t = (self.state.t as number) + dt;
  self.state.t = t;
  const s = 0.2 + (size - 0.2) * Math.min(1, t / life);
  const tr = self.transform;
  self.transform = { translation: tr.translation, rotation: tr.rotation, scale: [s, s, s] };
  if (t >= life) self.despawn();
}
