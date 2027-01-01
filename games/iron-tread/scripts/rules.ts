// Iron Tread: waves, score and the end of the game.
//
// Each wave of enemy tanks comes in from the far side of the arena. Knock them all out and the
// next, bigger wave rolls in (heavy tanks join from props.heavy_from_wave). Each kill scores
// props.score_per_kill times the wave number. When the player's tank is knocked out the game is
// over: Enter (or Space, after a moment) clears the field and starts again at wave 1.
//
// Messages heard: "knocked_out" {team, id, by}, which tank.ts sends to this object. Broadcast:
// "score" {score, kills, wave, phase} whenever one changes, "wave" {wave, tanks},
// "game_over" {score, wave}, and "hud" text for the player's overlay (score and status).

function num(v: any, fallback: number): number {
  return typeof v === "number" && isFinite(v) ? v : fallback;
}

const HELP = "W/S drive  A/D steer  Q/E or mouse: turret  R/F: gun  Space: fire  C: camera";

function qz(a: number): number[] {
  return [0, 0, Math.sin(a / 2), Math.cos(a / 2)];
}

export function onStart(self: Self) {
  const s = self.state;
  s.phase = "play";
  s.score = 0;
  s.kills = 0;
  s.wave = 1;
  s.nextWaveIn = -1;
  s.changed = true;
}

export function onMessage(self: Self, name: string, data: any, from: GameObject | null) {
  const s = self.state;
  if (name !== "knocked_out" || !data) return;
  if (data.team === "enemy") {
    if (s.phase === "play" && data.by === "player") {
      s.kills = (s.kills as number) + 1;
      s.score = (s.score as number) + num(self.props.score_per_kill, 100) * (s.wave as number);
    }
    s.check = true;
  } else if (data.team === "player" && s.phase === "play") {
    s.phase = "over";
    s.overFor = 0;
    world.send("game_over", { score: s.score, wave: s.wave });
  }
  s.changed = true;
}

export function onStep(self: Self, dt: number) {
  const s = self.state;
  if (s.check) {
    s.check = false;
    if (s.phase === "play" && livingEnemies().length === 0 && (s.nextWaveIn as number) < 0) s.nextWaveIn = 3;
  }
  if ((s.nextWaveIn as number) >= 0) {
    s.nextWaveIn = (s.nextWaveIn as number) - dt;
    if ((s.nextWaveIn as number) < 0 && s.phase === "play") {
      s.wave = (s.wave as number) + 1;
      spawnWave(self, s.wave as number);
      s.changed = true;
      world.send("hud", { slot: "c_status", text: "Wave " + s.wave + " rolls in." });
    }
  }
  if (s.phase === "over") {
    s.overFor = num(s.overFor, 0) + dt;
    if (input.pressed("restart") || (input.pressed("fire") && (s.overFor as number) > 2)) restart(self);
  }
  if (s.changed) {
    s.changed = false;
    world.send("score", { score: s.score, kills: s.kills, wave: s.wave, phase: s.phase });
    // The player's text overlay (hud slots are shown sorted by name).
    world.send("hud", { slot: "a_score", text: "Score " + s.score + "   Kills " + s.kills + "   Wave " + s.wave });
    world.send("hud", { slot: "c_status", text: s.phase === "over" ? "Knocked out. Press Enter to play again." : HELP });
    const g = world.find("Score gauge");
    if (g) {
      const t = g.transform;
      const len = Math.max(0.001, Math.min(0.9, (s.kills as number) * 0.045));
      g.transform = { translation: t.translation, rotation: t.rotation, scale: [len, t.scale[1], t.scale[2]] };
    }
  }
}

function livingEnemies(): GameObject[] {
  return world.findAll("enemy").filter((o) => o.getProperty("dead") !== true);
}

// The wave's tanks at the spawn points farthest from the player, facing into the arena.
function spawnWave(self: Self, wave: number) {
  const p = self.props as any;
  const sizes = (p.wave_size || [2, 3, 4]) as number[];
  const count = sizes[Math.min(wave - 1, sizes.length - 1)];
  const player = world.findAll("player")[0];
  const pp = player ? player.position : [0, 0, 0];
  const spawns = ((p.spawns || []) as number[][]).slice();
  spawns.sort((a, b) => Math.hypot(b[0] - pp[0], b[1] - pp[1]) - Math.hypot(a[0] - pp[0], a[1] - pp[1]));
  const heavyFrom = num(p.heavy_from_wave, 3);
  for (let i = 0; i < count && i < spawns.length; i++) {
    const sp = spawns[i];
    const prefab = wave >= heavyFrom && i % 2 === 1 ? "Heavy tank" : "Light tank";
    world.spawn(prefab, { translation: [sp[0], sp[1], 0], rotation: qz(sp[2]), scale: [1, 1, 1] });
  }
  world.send("wave", { wave, tanks: count });
}

function restart(self: Self) {
  const s = self.state;
  const p = self.props as any;
  for (const o of world.findAll("enemy")) o.despawn();
  for (const o of world.findAll("shell")) o.despawn();
  const player = world.findAll("player")[0];
  const start = (p.player_start || [-55, 0, 0]) as number[];
  if (player) world.send("respawn", { at: start }, player);
  s.phase = "play";
  s.score = 0;
  s.kills = 0;
  s.wave = 1;
  s.nextWaveIn = -1;
  s.changed = true;
  spawnWave(self, 1);
}
