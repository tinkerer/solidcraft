// Physics sandbox: the trebuchet, on its root object.
//
// Its arm (the "Arm pivot" joint) is held cocked by a joint motor with the stone ball in its
// tray. T (or Space) lets the arm go: the counterweight, hanging on its own hinge, drops and
// swings the arm up until the joint's limit stops it, and the stone flies on. R takes the arm
// back to level, puts the stone back in the tray and cocks it again.
//
// Properties: cocked (rad), tray (the tray's middle in the arm's design frame, m), arm_force
// (N·m), stone (the stone's object name).

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

function rot(q: number[], v: number[]): number[] {
  const [x, y, z, w] = q;
  const tx = 2 * (y * v[2] - z * v[1]), ty = 2 * (z * v[0] - x * v[2]), tz = 2 * (x * v[1] - y * v[0]);
  return [v[0] + w * tx + (y * tz - z * ty), v[1] + w * ty + (z * tx - x * tz), v[2] + w * tz + (x * ty - y * tx)];
}

// The arm's angle: its pivot's turn about -Y (positive raises the tray end).
function armAngle(): number {
  const arm = world.find("Arm pivot");
  if (!arm) return 0;
  const q = arm.rotation;
  return -2 * Math.atan2(q[1], q[3]);
}

export function onStart(self: Self) {
  self.state.phase = "cocking";
  self.state.t = 0;
  world.send("hud", { slot: "trebuchet", text: "Trebuchet: T throw, R reload" });
}

export function onStep(self: Self, dt: number) {
  const s = self.state;
  const p = self.props as any;
  const force = num(p.arm_force, 6e4);
  s.t = num(s.t, 0) + dt;
  const angle = armAngle();
  if (s.phase === "cocking" || s.phase === "levelling") {
    // Walk the arm to its target at 0.1 to 0.5 rad/s, so the stone stays in the tray.
    const target = s.phase === "cocking" ? num(p.cocked, -0.33) : 0;
    const err = target - angle;
    const rate = Math.sign(err) * Math.min(0.5, Math.max(0.1, Math.abs(err) * 3));
    physics.driveJoint(self, "Arm pivot", rate, force);
    if (Math.abs(target - angle) < 0.01) {
      if (s.phase === "levelling") {
        placeStone(self);
        s.phase = "cocking";
      } else {
        s.phase = "ready";
        physics.driveJoint(self, "Arm pivot", 0, force);
        world.send("trebuchet_ready", null);
      }
    }
  } else if (s.phase === "ready" && input.pressed("fire")) {
    physics.freeJoint(self, "Arm pivot");
    s.phase = "thrown";
    s.t = 0;
    world.send("trebuchet_fired", null);
  }
  if (input.pressed("reload") && s.phase === "thrown") {
    s.phase = "levelling";
  }
}

// Puts the stone back in the tray, still.
function placeStone(self: Self) {
  const stone = world.find(String(self.props.stone || "Stone"));
  const arm = world.find("Arm pivot");
  if (!stone || !arm) return;
  const tray = (self.props.tray as number[]) || [4.25, 0, 3.3];
  // The arm pivot sits at the joint origin (0, 0, 3) of the design's frame.
  const w = arm.worldTransform;
  const d = rot(w.rotation, [tray[0], tray[1], tray[2] - 3.0]);
  stone.position = [w.translation[0] + d[0], w.translation[1] + d[1], w.translation[2] + d[2]];
  physics.setVelocity(stone, [0, 0, 0], [0, 0, 0]);
}
