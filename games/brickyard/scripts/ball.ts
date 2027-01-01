// Brickyard ball: kinematic, so the game plays before the physics bridge exists.
//
// The ball sits on the paddle until `launch` (Space, left mouse button, pad south). It then moves
// in straight lines on the table (+Z up, the paddle on the -Y side) and bounces off the side and
// back walls, the paddle and the bricks. The paddle sends it off at an angle that depends on
// where it hit (the centre straight up, the ends up to 60 degrees). A brick it hits gets one more
// `struck` on its behaviour: the brick's Logic Graph (graphs/brick.json) counts its hits and
// decides when it breaks. Past the paddle the ball is lost: `ball_lost` goes to the rules.
//
// Properties: speed (m/s, the rules raise it as bricks break), radius (m), and its sounds:
// wall_sound (its audio source: a click off the walls), paddle_sound and serve_sound.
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

export function onStart(self: Self) {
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
    const phase = self.state.phase;
    if (input.pressed("launch") && (phase === undefined || phase === "play")) {
      // Off at a slight random angle, so no two serves are the same.
      const a = random.range(-0.35, 0.35);
      self.state.vx = speed * Math.sin(a);
      self.state.vy = speed * Math.cos(a);
      self.state.attached = false;
      audio.play(self, { clip: self.props.serve_sound as string });
      world.send("ball_served", null);
    }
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
  let wall = false;
  let bat = false;
  for (let i = 0; i < n; i++) {
    x += vx * h;
    y += vy * h;
    if (x < -ARENA_HALF_X + r) {
      x = -ARENA_HALF_X + r;
      vx = Math.abs(vx);
      wall = true;
    } else if (x > ARENA_HALF_X - r) {
      x = ARENA_HALF_X - r;
      vx = -Math.abs(vx);
      wall = true;
    }
    if (y > ARENA_TOP_Y - r) {
      y = ARENA_TOP_Y - r;
      vy = -Math.abs(vy);
      wall = true;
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
        bat = true;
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
  // Bounces are heard from where they happen; a faster ball hits a little harder and higher.
  const lift = 0.85 + 0.25 * Math.min(1, speed / 1.2);
  if (wall) audio.play(self, { pitch: lift * random.range(0.95, 1.05) });
  if (bat) audio.play(self, { clip: self.props.paddle_sound as string, pitch: lift, volume: lift });
}
