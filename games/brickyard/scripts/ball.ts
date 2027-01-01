// Brickyard ball: kinematic by default, or a physics body in the optional physics mode.
//
// The ball sits on the paddle until `launch` (Space, left mouse button, pad south). It then moves
// in straight lines on the table (+Z up, the paddle on the -Y side) and bounces off the side and
// back walls, the paddle and the bricks. The paddle sends it off at an angle that depends on
// where it hit (the centre straight up, the ends up to 60 degrees). A brick it hits gets one more
// `struck` on its behaviour: the brick's Logic Graph (graphs/brick.json) counts its hits and
// decides when it breaks. Past the paddle the ball is lost: `ball_lost` goes to the rules.
//
// Physics mode (props.physics, or B / pad north while the ball sits on the paddle): the ball is a
// dynamic body with no gravity (the table is level) and the physics bridge bounces it off the
// walls and bricks, with the restitution of the CAD materials (steel ball, concrete walls, clay,
// steel and glass bricks; restitutions combine by the larger). Bricks still count their hits from
// `struck`, set here when physics reports a collision; the paddle still aims the ball by where it
// hit; and the speed is kept within a band of the rules' speed, so a run of soft bounces does not
// stall the game.
//
// Properties: speed (m/s, the rules raise it as bricks break), radius (m), physics (bool).
// Messages in: `ball_reset` (back onto the paddle), `score` (the rules' phase: the ball serves
// only in `play`, so the press that starts a game on the title or after the end does not serve).

const ARENA_HALF_X = 0.4;
const ARENA_TOP_Y = 0.5;
const PADDLE_HALF = [0.06, 0.012];
const BRICK_HALF = [0.03, 0.012];
const LOST_BELOW = 0.1; // metres past the paddle
const MAX_BOUNCE = 1.047; // 60 degrees

function num(v: Json | undefined, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

function serve(self: Self, paddle: GameObject | null) {
  const r = num(self.props.radius, 0.008);
  const p = paddle ? paddle.position : [0, -0.42, 0];
  self.position = [p[0], p[1] + PADDLE_HALF[1] + r + 0.006, r + 0.002];
}

// Switches the ball between a kinematic body (moved by this script) and a dynamic one.
function setPhysics(self: Self, on: boolean) {
  const r = num(self.props.radius, 0.008);
  self.state.physics = on;
  if (on) {
    self.setComponent({ type: "rigid_body", kind: "dynamic", mass: 0.017, gravity_scale: 0, linear_damping: 0, angular_damping: 0 });
    // Restitution left unset: it comes from the ball's material (CAD Steel); no friction, so the
    // ball does not pick up spin from the walls.
    self.setComponent({ type: "collider", shape: { shape: "sphere", radius: r }, friction: 0 });
  } else {
    self.setComponent({ type: "rigid_body", kind: "kinematic" });
    self.setComponent({ type: "collider", shape: { shape: "sphere", radius: r }, restitution: 1, friction: 0 });
  }
  world.send("hud", { slot: "mode", text: on ? "Ball: physics (B: kinematic)" : "Ball: kinematic (B: physics)" });
}

export function onStart(self: Self) {
  setPhysics(self, self.props.physics === true);
  self.state.attached = true;
  self.state.vx = 0;
  self.state.vy = 0;
  self.state.bounces = 0;
  serve(self, world.find("Paddle"));
}

export function onMessage(self: Self, name: string, data: Json) {
  if (name === "score" && data !== null && typeof data === "object" && !Array.isArray(data)) {
    const phase = (data as { [k: string]: Json }).phase;
    if (typeof phase === "string") self.state.phase = phase;
  } else if (name === "ball_reset") {
    self.state.attached = true;
    self.state.vx = 0;
    self.state.vy = 0;
    serve(self, world.find("Paddle"));
    if (self.state.physics) physics.setVelocity(self, [0, 0, 0], [0, 0, 0]);
  }
}

// Physics mode: what the ball touched.
export function onCollision(self: Self, other: GameObject) {
  if (!self.state.physics || self.state.attached) return;
  const speed = num(self.props.speed, 0.6);
  if (other.hasTag("brick")) {
    if (other.alive) other.setProperty("struck", num(other.getProperty("struck"), 0) + 1);
  } else if (other.hasTag("paddle")) {
    // The paddle aims the ball as in kinematic mode: by where it hit.
    const pp = other.position;
    const r = num(self.props.radius, 0.008);
    const t = Math.max(-1, Math.min(1, (self.position[0] - pp[0]) / (PADDLE_HALF[0] + r)));
    const a = t * MAX_BOUNCE;
    physics.setVelocity(self, [speed * Math.sin(a), speed * Math.cos(a), 0], [0, 0, 0]);
    self.state.bounces = num(self.state.bounces, 0) + 1;
  }
}

// Physics mode, in flight: keep it on the table and near the rules' speed, and see it lost.
function stepPhysics(self: Self, paddle: GameObject | null, dt: number) {
  const speed = num(self.props.speed, 0.6);
  const r = num(self.props.radius, 0.008);
  const p = self.position;
  const last = self.state.last as number[] | undefined;
  self.state.last = [p[0], p[1], p[2]];
  const py = paddle ? paddle.position[1] : -0.42;
  if (p[1] < py - LOST_BELOW || Math.abs(p[0]) > ARENA_HALF_X + 0.1 || p[1] > ARENA_TOP_Y + 0.1) {
    self.state.attached = true;
    serve(self, paddle);
    physics.setVelocity(self, [0, 0, 0], [0, 0, 0]);
    world.send("ball_lost", null);
    return;
  }
  if (!last || dt <= 0) return;
  let vx = (p[0] - last[0]) / dt;
  let vy = (p[1] - last[1]) / dt;
  const len = Math.sqrt(vx * vx + vy * vy);
  const flat = Math.abs(vy) < speed * 0.2;
  const drift = Math.abs(p[2] - (r + 0.002)) > 0.002;
  if (len < speed * 0.7 || len > speed * 1.4 || flat || drift) {
    if (len < 1e-6) {
      vx = 0;
      vy = speed;
    }
    const k = speed / Math.max(len, 1e-6);
    vx *= k;
    vy *= k;
    if (Math.abs(vy) < speed * 0.34) {
      vy = (vy < 0 ? -1 : 1) * speed * 0.34;
      vx = (vx < 0 ? -1 : 1) * Math.sqrt(Math.max(0, speed * speed - vy * vy));
    }
    physics.setVelocity(self, [vx, vy, (r + 0.002 - p[2]) * 10], [0, 0, 0]);
  }
}

// Where a circle of radius r at (x, y) overlaps a box (centre c, half size h): the push that gets
// it out along the shallower axis, or null.
function overlap(x: number, y: number, r: number, c: number[], h: number[]): number[] | null {
  const dx = x - c[0];
  const dy = y - c[1];
  const px = h[0] + r - Math.abs(dx);
  const py = h[1] + r - Math.abs(dy);
  if (px <= 0 || py <= 0) return null;
  return px < py ? [dx < 0 ? -px : px, 0] : [0, dy < 0 ? -py : py];
}

export function onStep(self: Self, dt: number) {
  const paddle = world.find("Paddle");
  const speed = num(self.props.speed, 0.6);
  const r = num(self.props.radius, 0.008);
  if (self.state.attached) {
    serve(self, paddle);
    if (input.pressed("physics_mode")) setPhysics(self, !self.state.physics);
    const phase = self.state.phase;
    if (input.pressed("launch") && (phase === undefined || phase === "play")) {
      // Off at a slight random angle, so no two serves are the same.
      const a = random.range(-0.35, 0.35);
      self.state.vx = speed * Math.sin(a);
      self.state.vy = speed * Math.cos(a);
      self.state.attached = false;
      self.state.last = undefined;
      if (self.state.physics) physics.setVelocity(self, [self.state.vx as number, self.state.vy as number, 0], [0, 0, 0]);
      world.send("ball_served", null);
    }
    return;
  }
  if (self.state.physics) {
    stepPhysics(self, paddle, dt);
    return;
  }
  let vx = num(self.state.vx, 0);
  let vy = num(self.state.vy, speed);
  // Keep the speed the rules ask for, whatever the direction.
  const len = Math.sqrt(vx * vx + vy * vy);
  if (len > 1e-9) {
    vx = (vx / len) * speed;
    vy = (vy / len) * speed;
  } else {
    vx = 0;
    vy = speed;
  }
  const bricks = world.findAll("brick").map((b) => ({ obj: b, at: b.worldTransform.translation }));
  const p = self.position;
  let x = p[0];
  let y = p[1];
  // Sub-steps no longer than a quarter of the ball, so it never skips through a brick.
  const travel = speed * dt;
  const n = Math.max(1, Math.min(16, Math.ceil(travel / (r * 0.5))));
  const h = dt / n;
  const hit = new Set<number>();
  for (let i = 0; i < n; i++) {
    x += vx * h;
    y += vy * h;
    if (x < -ARENA_HALF_X + r) {
      x = -ARENA_HALF_X + r;
      vx = Math.abs(vx);
    } else if (x > ARENA_HALF_X - r) {
      x = ARENA_HALF_X - r;
      vx = -Math.abs(vx);
    }
    if (y > ARENA_TOP_Y - r) {
      y = ARENA_TOP_Y - r;
      vy = -Math.abs(vy);
    }
    if (paddle && vy < 0) {
      const pp = paddle.position;
      if (overlap(x, y, r, pp, PADDLE_HALF)) {
        const t = Math.max(-1, Math.min(1, (x - pp[0]) / (PADDLE_HALF[0] + r)));
        const a = t * MAX_BOUNCE;
        vx = speed * Math.sin(a);
        vy = speed * Math.cos(a);
        y = pp[1] + PADDLE_HALF[1] + r;
        self.state.bounces = num(self.state.bounces, 0) + 1;
      }
    }
    for (const b of bricks) {
      if (hit.has(b.obj.id)) continue;
      const push = overlap(x, y, r, b.at, BRICK_HALF);
      if (!push) continue;
      x += push[0];
      y += push[1];
      if (push[0] !== 0) vx = push[0] > 0 ? Math.abs(vx) : -Math.abs(vx);
      if (push[1] !== 0) vy = push[1] > 0 ? Math.abs(vy) : -Math.abs(vy);
      hit.add(b.obj.id);
      if (b.obj.alive) b.obj.setProperty("struck", num(b.obj.getProperty("struck"), 0) + 1);
      break;
    }
    const py = paddle ? paddle.position[1] : -0.42;
    if (y < py - LOST_BELOW) {
      self.state.attached = true;
      self.state.vx = 0;
      self.state.vy = 0;
      serve(self, paddle);
      world.send("ball_lost", null);
      return;
    }
  }
  // A nearly flat path would crawl across the table: keep at least 20 degrees off the wall line.
  const minVy = speed * 0.34;
  if (Math.abs(vy) < minVy) {
    vy = vy < 0 ? -minVy : minVy;
    vx = (vx < 0 ? -1 : 1) * Math.sqrt(Math.max(0, speed * speed - vy * vy));
  }
  self.state.vx = vx;
  self.state.vy = vy;
  self.position = [x, y, p[2]];
}
