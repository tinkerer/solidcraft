// Brickyard rules: score, lives, levels and the ball's speed.
//
// Phases: `title` (the legend shows what each brick takes; launch starts level 1), `play`,
// `over` (no lives left) and `won` (level 3 cleared); launch in `over` or `won` starts again.
//
// - Each `brick_broken` (from a brick's Logic Graph, data: its points) scores points times the
//   level, and speeds the ball up: level base speed plus `speed_step` per brick, up to
//   `speed_max`. Each `brick_dented` (a steel or clay brick that took a hit and stands) scores 1.
// - `ball_lost` (from the ball) costs a life.
// - When no `brick` is left the next level's layout prefab (`Layout 2`, `Layout 3`) is placed in
//   this scene and the ball goes back onto the paddle.
// - The score (four digits), the lives (three balls) and the level (one digit) read out on CAD
//   objects: a digit's segments switch between the `segment-lit` and `segment-dark` materials.
// - Every change is announced as a `score` message ({score, lives, level, phase}) for the
//   headless player's report, and written to the player's HUD as `hud` messages (slot
//   `score`: score, lives and level; slot `status`: what to press on the title and at the end).
//
// Properties: level (the scene's level, 1..3), mode ("title" or "play"), lives.
// Sounds (procedural, in sounds/): a falling tone when the ball is lost, a bright one for a
// cleared level (higher still when the game is won).

const LEVELS = 3;
const BASE_SPEED = [0.6, 0.7, 0.8];
const SPEED_STEP = 0.012;
const SPEED_MAX = 1.25;
const SEGMENTS = ["a", "b", "c", "d", "e", "f", "g"];
const DIGITS = ["abcdef", "bc", "abdeg", "abcdg", "bcfg", "acdfg", "acdefg", "abc", "abcdefg", "abcdfg"];

const STATUS: { [phase: string]: string } = {
  title: "Brickyard: Left/Right or A/D moves, Space or a click serves",
  over: "Game over. Space plays again",
  won: "All three levels cleared! Space plays again",
};

function num(v: Json | undefined, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

function ball(): GameObject | null {
  return world.find("Ball");
}

function setSpeed(level: number, broken: number) {
  const b = ball();
  if (!b) return;
  const base = BASE_SPEED[Math.max(0, Math.min(LEVELS - 1, level - 1))];
  b.setProperty("speed", Math.min(SPEED_MAX, base + broken * SPEED_STEP));
}

function light(obj: GameObject | null, on: boolean) {
  if (!obj) return;
  const want = on ? "segment-lit" : "segment-dark";
  const m = obj.getComponent("material");
  if (m && m.id === want) return;
  obj.setComponent({ type: "material", id: want, face_overrides: [] });
}

function showDigit(label: string, value: number) {
  const lit = DIGITS[Math.max(0, Math.min(9, Math.floor(value)))];
  for (const s of SEGMENTS) light(world.find(label + " " + s), lit.indexOf(s) >= 0);
}

function show(self: Self) {
  const score = num(self.state.score, 0);
  const lives = num(self.state.lives, 0);
  const level = num(self.state.level, 1);
  let rest = Math.min(9999, score);
  for (let i = 0; i < 4; i++) {
    showDigit("Score " + i, rest % 10);
    rest = Math.floor(rest / 10);
  }
  for (let i = 1; i <= 3; i++) {
    const life = world.find("Life " + i);
    if (life) {
      const want = i <= lives ? "ball-bearing" : "segment-dark";
      const m = life.getComponent("material");
      if (!m || m.id !== want) life.setComponent({ type: "material", id: want, face_overrides: [] });
    }
  }
  showDigit("Level 0", level);
  const phase = self.state.phase as string;
  world.send("score", { score, lives, level, phase });
  world.send("hud", { slot: "score", text: "Score " + score + "   Lives " + lives + "   Level " + level });
  world.send("hud", { slot: "status", text: STATUS[phase] ?? "" });
}

function clearBoard() {
  for (const o of world.findAll("brick")) o.despawn();
  for (const o of world.findAll("layout")) o.despawn();
  for (const o of world.findAll("legend")) o.despawn();
  for (const o of world.findAll("shard")) o.despawn();
}

function startLevel(self: Self, level: number, placeLayout: boolean) {
  self.state.level = level;
  self.state.broken = 0;
  self.state.phase = "play";
  if (placeLayout) {
    clearBoard();
    world.spawn("Layout " + level, [0, 0, 0]);
  }
  const b = ball();
  if (b) world.send("ball_reset", null, b);
  setSpeed(level, 0);
  show(self);
}

function newGame(self: Self) {
  self.state.score = 0;
  self.state.lives = num(self.props.lives, 3);
  startLevel(self, 1, true);
}

export function onStart(self: Self) {
  self.state.score = 0;
  self.state.lives = num(self.props.lives, 3);
  self.state.level = Math.max(1, Math.min(LEVELS, num(self.props.level, 1)));
  self.state.broken = 0;
  self.state.phase = self.props.mode === "title" ? "title" : "play";
  self.state.checkBoard = false;
  setSpeed(self.state.level as number, 0);
  show(self);
}

export function onMessage(self: Self, name: string, data: Json) {
  const phase = self.state.phase;
  if (phase !== "play") return;
  const level = num(self.state.level, 1);
  if (name === "brick_broken") {
    self.state.score = num(self.state.score, 0) + num(data, 10) * level;
    self.state.broken = num(self.state.broken, 0) + 1;
    setSpeed(level, self.state.broken as number);
    // The brick is removed at the end of the step it sent this; count what is left next step.
    self.state.checkBoard = true;
    show(self);
  } else if (name === "brick_dented") {
    self.state.score = num(self.state.score, 0) + 1;
    show(self);
  } else if (name === "ball_lost") {
    audio.play(self, { clip: "sounds/lost.synth.json" });
    const lives = num(self.state.lives, 0) - 1;
    self.state.lives = lives;
    if (lives <= 0) {
      self.state.lives = 0;
      self.state.phase = "over";
      world.send("game_over", { score: self.state.score as number });
    }
    show(self);
  }
}

export function onStep(self: Self) {
  const phase = self.state.phase;
  if (phase === "title") {
    if (input.pressed("launch")) newGame(self);
    return;
  }
  if (phase === "over" || phase === "won") {
    if (input.pressed("launch")) newGame(self);
    return;
  }
  if (self.state.checkBoard && world.findAll("brick").length === 0) {
    self.state.checkBoard = false;
    const level = num(self.state.level, 1);
    audio.play(self, { clip: "sounds/level.synth.json", pitch: level >= LEVELS ? 1.5 : 1 });
    if (level >= LEVELS) {
      self.state.phase = "won";
      world.send("game_won", { score: self.state.score as number });
      const b = ball();
      if (b) world.send("ball_reset", null, b);
      show(self);
    } else {
      startLevel(self, level + 1, true);
    }
  }
}
