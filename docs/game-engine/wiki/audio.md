# Audio

Audio workstream of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md) · used by the [standalone player](player.md)

`crates/game-audio`: the `audio_source` component made audible. It covers procedural sounds for CAD games, 3D panning from the listening camera, a software mixer for native and headless runs, and WebAudio in the browser. Behaviours control it through the TypeScript `audio` API and the Logic Graph sound nodes.

## Status

In progress (branch `game/audio`): the crate, the script API, the Logic Graph nodes, the player's headless mixer, native output (cpal, optional feature) and WebAudio are written and tested. Iron Tread and Brickyard use them.

## Design

```
behaviours ──audio.play / audio.stop / audio.set messages──┐
audio_source components (play_on_start, spawns, despawns) ─┤
                                                            ▼
                         AudioDirector (crates/game-audio)  ── reads World + the frame's events
                                                            │  AudioCommand: Play / Update / Stop / StopAll / Master
                            ┌───────────────────────────────┴──────────────────────────┐
                 Mixer (software, native + headless)                     WebAudio (web player)
        cpal device (feature native-audio) / WAV file      AudioBufferSourceNode → Gain → StereoPanner
```

- **One director, two backends.** The `AudioDirector` decides what plays, how loud, where it is panned and at what pitch. It sends the decision to a backend as `AudioCommand`s. The native mixer and WebAudio both carry out the same commands with the same equal-power pan law, so a game sounds the same in both.
- **The director runs once per frame, not per step.** The player hands it the events drained that frame (`Player::audio_commands(elapsed)`). Sound never changes the simulation, so lockstep and replays are unaffected.
- **Clips.** An `audio_source.clip` (or a `clip` option) is one of:
  - `synth:<kind>?name=value&...`: a procedural sound written inline;
  - `sounds/<name>.synth.json` (or just `<name>.synth.json`): the same as JSON, `{"synth": "impact", "hardness": 0.9}`;
  - `sounds/<name>.wav`: PCM 8/16/24/32-bit or float, mono or stereo, at most 600 s;
  - any other file in `sounds/` (Ogg, MP3, ...): decoded by the browser. The native mixer skips these and counts them as `clips_missing`.
- **Procedural sounds** (`synth.rs`) are made from a few numbers, with seeded noise and recursive oscillators, so no sample files are needed. They come out the same on every platform.

  | kind | parameters (default) | sound |
  |---|---|---|
  | `engine` | `rpm` 900, `cylinders` 4, `load` 0.5, `roughness` 0.3, `seconds` 1 | a four-stroke engine's firing pulses through a resonant block, plus exhaust noise; loops seamlessly on whole firing cycles |
  | `impact` | `hardness` 0.5, `size` 0.2 m, `ring` 0.3 | the damped bending modes of a struck body (1 : 2.76 : 5.40 : 8.93) and a contact click; bigger is lower, harder rings longer |
  | `click` | `freq` 2000, `seconds` 0.03 | a short UI or mechanism click |
  | `shatter` | `size` 0.3, `shards` 24, `seconds` 0.8 | a bright crack, then many short high pings |
  | `boom` | `size` 1, `crack` 0.6, `seconds` 1.5 | a crack, a falling low thump and a rumbling tail (cannons, explosions) |
  | `tone` | `freq` 440, `seconds` 0.25, `wave` 0 (sine, 1 square, 2 saw, 3 triangle), `attack`, `release` | beeps and notes |

  Every kind also takes `seed` and `gain` (peak level, default 0.8). Values outside a parameter's range are clamped. Unknown names and non-numbers are refused.
- **Voices.** A looping sound replaces the one on its object's channel. One-shots layer. At most 64 voices play at once, and the oldest one-shot gives way to a new sound. When an object is despawned, its loops stop and its one-shots play out where it was.
- **Spatial sounds** follow their object. The listener is the highest-priority active camera, whose right is its local +X. Gain is 1 within `min_distance`, then falls as `min/d`, eased to 0 at `max_distance`. Pan is the direction's component along the listener's right (equal-power; it eases in over the first `min_distance` so a sound passing through the listener does not flip sides).
- **The mixer** reads each voice at `pitch × clip rate / output rate` with linear interpolation. Gain, pan and pitch changes glide over 256 frames, and a stopped voice fades out in the same time, so nothing clicks. The sum goes through a soft limiter that leaves samples unchanged up to 0.8 and bends towards 1 above it.
- **WebAudio.** The web player creates an `AudioContext`, which starts suspended until the first key press, click or tap. Each voice is `AudioBufferSourceNode → GainNode → StereoPannerNode → master`. The gain is scaled by √2 so that centred mono matches the mixer. Updates use `setTargetAtTime` glides. Compressed clips are decoded by `decodeAudioData`, and a play that arrives while its clip decodes starts once the clip is ready, if that takes under a second.
- **Native output.** `solidcraft-player` built with `--features native-audio` opens the default output device through cpal (Apache-2.0) and pulls the mixer on the device thread. The feature is off by default because on Linux cpal needs the ALSA development files and `pkg-config` to build, and this VM's build machines do not have them. Without the feature the native window runs silent. Headless runs always mix, and they can save what they heard.
- **Hostile input.** WAV chunk walks are bounded, declared sizes are not trusted, non-finite samples become silence, and volumes, pitches and distances are clamped. A bad request is refused, counted in `stats.refused` and noted in `problems` (the last 64). It never stops the game.

### Message protocol

Behaviours normally use the script API or the graph nodes. Underneath, these are world messages from the calling object. Their `audio.` prefix belongs to the engine, so `world.send("audio.…")` is refused and `onMessage` never sees them.

| message | data |
|---|---|
| `audio.play` | `{"object"?, "clip"?, "volume"?, "pitch"?, "loop"?, "channel"?}`: the object (default: the sender) plays its `audio_source`, or `clip` with the source's placement. `{"clip", "at": [x,y,z]}` plays a one-shot at a point. |
| `audio.stop` | `{"object"?, "channel"?}` |
| `audio.set` | `{"object"?, "param", "value", "channel"?}`: `volume` and `pitch` replace the voice's own; an `engine` sound also takes `rpm` (pitch relative to the rpm it was made with) and `load` (loudness) |
| `audio.stop_all` | stops everything |
| `audio.master` | `{"volume"}` 0..4 |

## API

```rust
// crates/game-audio
AudioDirector::new(files: impl IntoIterator<Item = (&str, &[u8])>)    // only sounds/* is kept
director.update(&World, &[GameEvent], elapsed_real_seconds) -> Vec<AudioCommand>
director.clip(ClipId) -> Option<&ClipData>        // Pcm(Arc<Clip>) | Encoded(Arc<[u8]>)
director.set_clip_duration(ClipId, seconds)       // a backend that decoded an encoded clip
director.stats / problems / voice_count() / listener()
Mixer::new(rate) · mixer.add_clip(ClipId, Arc<Clip>) · apply(&AudioCommand) · render(&mut [f32] /* stereo */) · stats
SynthSpec::parse_uri("synth:impact?hardness=0.9") / from_json(&Value) / set(name, v) / render() -> Clip
decode_wav(&[u8]) -> Result<Clip, AudioError> · encode_wav(rate, channels, &[f32]) -> Vec<u8>
spatialize(&Listener, at, min, max) -> (gain, pan) · distance_gain(d, min, max) · pan_gains(pan) -> (l, r)

// crates/game-script: Rust behaviours (BehaviourCtx)
ctx.play_sound(target: Option<ObjectId>, options: Json) · ctx.play_sound_at(clip, at, options)
ctx.stop_sound(target, channel: Option<&str>) · ctx.set_sound_param(target, param, value, channel)

// apps/solidcraft-player
player.audio (AudioDirector) · player.audio_commands(elapsed) -> Vec<AudioCommand>
audio::MixerBackend / OfflineAudio / DeviceAudio · web_audio::WebAudio (wasm)
headless::run_with_audio(bundle, scene, frames, holds, record) -> (Report /* .audio */, Option<wav bytes>)
```

TypeScript (`game.d.ts`):

```ts
audio.play(self);                                             // the object's audio_source
audio.play(self, { clip: "synth:impact?hardness=0.9", volume: 0.6, pitch: 1.2 });
audio.play(self, { clip: "engine.synth.json", loop: true, channel: "engine" });
audio.setParam(self, "rpm", 2400, "engine");
audio.playAt("synth:shatter?size=0.4", [x, y, z]);
audio.stop(self, "engine");
```

Logic Graph nodes (palette category **Audio**): **Play sound** (`audio.play`: object, clip, volume, pitch, channel), **Play sound at** (`audio.play_at`: clip, position, volume, pitch), **Stop sound** (`audio.stop`: object, channel) and **Set sound** (`audio.set`: object, setting `volume|pitch|rpm|load`, value, channel).

## How to try it

From a checkout of `game/audio` (or `game/staging` after the build manager merges it):

```sh
# The crate's tests: WAV, synth, spatial maths, mixer, director, hostile input
cargo test -p solidcraft-game-audio

# Hear a game without a sound card: run headless and save the mix
solidcraft-player games/iron-tread --headless --frames 600 --hold key:Space@60..61 --audio-wav /tmp/iron-tread.wav
# The report's "audio" block counts plays, voices and the peak level.

# Native sound (needs libasound2-dev and pkg-config on Linux)
cargo run -p solidcraft-player --features native-audio -- games/brickyard

# Web: the player page makes sound after the first click or key press. The canvas carries
# data-audio (running/suspended), data-voices and data-sounds-played.
```

Sounds you can paste into any `audio_source.clip`: `synth:engine?rpm=900&cylinders=8&load=0.7`, `synth:impact?hardness=0.9&size=0.3&ring=0.6`, `synth:shatter`, `synth:boom?size=2`, `synth:click?freq=3000`, `synth:tone?freq=660&seconds=0.1`.

## Progress log

### 2027-01-01

- Landed on `game/audio`:
  - game-core `AudioSource` gets `pitch`, `min_distance` and `max_distance`, and its default volume is 1 (a missing volume used to read as silent).
  - `crates/game-audio`: WAV reader and writer, six procedural sound kinds, spatial maths, the mixer and the director.
  - The `audio` API in game-script (TypeScript and Rust) and four Logic Graph sound nodes.
  - Player: headless mixing with `--audio-wav`, optional cpal output and WebAudio.
- Checked: the crate's unit tests for mixer maths (levels, pitch and rate, interpolation, pan power, glides, limiter) and hostile input (truncated and random WAVs, bad synth parameters, NaN everywhere, request floods); the game-script and game-logic tests for the new API.
- Games: Brickyard's ball clicks off the walls and knocks off the paddle, bricks ring or thud by material and glass shatters where it breaks (a Logic Graph Play sound at node), and lost balls and cleared levels have tones. Iron Tread's tanks have looping engines whose rpm and load follow speed and throttle, a cannon boom at the muzzle, shell hits on armour or ground, and a blast when a tank is knocked out. Every sound is procedural (`sounds/*.synth.json`, written by the games' generators).
- Checked (`cargo test`): game-audio 22 tests, game-logic, game-script and the player (36 tests, among them `iron_tread_sounds_its_engines_cannon_and_shells`, which drives, fires and checks that the mixer played every engine, the cannon and the shell landing, with no refused request and the peak under 1).
- Merged `feat/game-engine` and `game/native-packaging` in, as the build manager's staging merge had conflicted with them. The player now keeps `audio.*` requests out of its 64 recent events (they are still counted).
- Listen: `SOLIDCRAFT_AUDIO_WAV=/tmp/it.wav cargo test -p solidcraft-player iron_tread_mix -- --ignored` writes eight seconds of Iron Tread.
- Next: hear the web build in a browser (the page needs a click first); type-check the cpal path on a machine with ALSA headers.

## Needs from others

- [editor](editor.md): the inspector could offer the synth kinds and a play button for an `audio_source`.
- [session](session.md) / [editor-integration](editor-integration.md): the editor's Game View can call `Player::audio_commands` and reuse `web_audio::WebAudio` (web) or `audio::DeviceAudio` (desktop).
- [physics](physics.md): once collisions are physics events, an `audio_source` option to play on `Collision` with the impulse as volume would save each game from writing it.

## Open questions

- Native sound by default: cpal needs system ALSA headers on Linux CI. Either install `libasound2-dev` in CI and turn `native-audio` on, or load `libasound.so.2` at run time (that would need `unsafe`, which is on the crash-safety allowlist only).
- Reverb and occlusion (walls between the listener and a source) are not modelled.
