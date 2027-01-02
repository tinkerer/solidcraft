# Game renderer

Workstream 5 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-render` (`solidcraft-game-render`): the wgpu renderer for game scenes. It runs on
native backends, WebGPU and WebGL2.

## Status

In progress. v0 is on branch `game/render`: PBR, textures, custom WGSL surfaces, sun shadows,
point and spot lights, sky, fog, instancing, several cameras, offscreen read-back. It is tested
headless on lavapipe under WebGL2 limits. The player draws with it (branch `game/runtime`).

Branch `game/render-ibl-bloom` adds image-based lighting from HDR environment maps, bloom, glass
refraction and anti-aliasing (MSAA and FXAA): see [Environment maps](#environment-maps-ibl),
[Bloom](#bloom), [Glass](#glass) and [Anti-aliasing](#anti-aliasing).

## Design

- **Input is a `RenderScene`, a plain value rebuilt each frame.** It holds `DrawInstance`s (an
  `Arc<RenderMesh>`, an `Arc<RenderMaterial>`, a world matrix, a tint, an optional index range),
  `RenderCamera`s, `RenderLight`s and an `Environment`. The renderer keeps GPU copies of meshes,
  textures and materials by `Arc` identity. Drawing the same `Arc` again costs nothing. A changed
  mesh or material is a new `Arc` (`Arc::make_mut` does that). Anything not drawn for 300 frames
  is released.
- **From game-core**: `SceneAssets` holds baked designs (`add_model(path, &BakedModel)`, or
  `add_mesh` for primitives) and materials by id. `build_render_scene(&Scene, &assets, time)`
  walks the scene in linear time and applies each object's world transform and each part's
  transform. It handles `CadModel.part` filters, `MaterialRef` (falling back to the part's CAD
  material name, then to the default material) and `face_overrides`. Baked triangles are sorted
  by CAD face, so each face is one index range, and a per-face material becomes a separate
  instance over that range. Inactive objects and their children are skipped. So are broken or
  looping parent chains.
- **Output goes into any texture view** (`Target { view, format, width, height }`), recorded into
  the caller's `CommandEncoder`. This fits a winit surface, an egui-wgpu offscreen texture, the
  web canvas, or `Offscreen`, which renders and reads back RGBA8 natively (thumbnails, golden
  tests). With a non-sRGB target format the shader encodes sRGB itself.
- **Conventions**: world +Z is up (as game-core's gravity), metres, column-major `[f32; 16]`
  matrices. A camera looks along its local −Z with +Y up on screen (`math::look_at`,
  `RenderCamera::looking_at`). Lights shine along their local −Z. Camera viewports are `[x, y, w, h]`
  in 0..1 from the top-left. Depth is reversed (near 1, far 0, `Greater`, cleared to 0) in
  `Depth32Float`, so RTS maps and tank ranges keep depth precision.
- **Passes per frame**:
  1. **Shadow**: one depth-only pass for the first directional light with `shadows`. The
     orthographic box fits the casters' bounding sphere. When the casters spread wider than
     `Environment::shadow_distance`, it fits the surroundings of the highest-priority camera. The
     map is 2048² by default (clamped to the device). Lookups use 3×3 PCF through
     `textureSampleCompareLevel`, with a normal offset and a depth bias of 1.5 texels.
  2. **One pass per camera**, lowest priority first, each in its viewport rectangle. The sky (or
     the camera's clear colour) goes first, then opaque batches sorted by pipeline, material and
     mesh, then blended batches from the farthest first. A camera that sees glass ends its pass
     after the opaque batches, copies the frame (with blurred mips), and draws the glass and then
     the blended batches in a second pass.
  3. **Post**, only when the frame needs it: bloom and the composite (tone mapping, sRGB) on an
     HDR frame, then FXAA. A frame without bloom, glass or FXAA has no post pass and draws
     straight into the target, as before.
- **Frame targets**: the camera passes draw into the target itself (the default), into an
  RGBA16F HDR frame (bloom or glass, where the device renders to RGBA16F), or into an RGBA8
  intermediate (FXAA without HDR). With 4× MSAA the multisampled colour is resolved into that
  frame at the end of each camera pass, so bloom, the scene copy and tone mapping see resolved
  pixels. The shadow map is never multisampled.
- **Lighting**: metal-roughness PBR, with GGX distribution, height-correlated Smith visibility and
  Schlick Fresnel. Up to 16 lights per camera: directional lights first, then the nearest point
  and spot lights. Point and spot lights fade smoothly to zero at their range. A spot light's cone
  is `spot_angle` (outer half-angle), with the inner cone at 0.8 of it. Ambient light is a sky and
  ground hemisphere that also feeds a rough specular term. Fog is exponential. Tone mapping is
  `Exponential` (`1 − e^(−1.5x)`, the default) or `Clamp`.
- **Units**: intensities follow game-core: lux for directional lights, lumens for point and spot
  lights (candela = lm / 4π). `Environment::exposure` turns them into display values. The default
  `DAYLIGHT_EXPOSURE = π / 10 000` makes a 10 000 lux sun light a white matte surface facing it
  to 1.0. Ambient, sky, fog and emissive values are display-linear, added after exposure.
- **Instancing**: per-instance data is 128 bytes in a vertex buffer stepped per instance: the
  model matrix, the normal matrix (inverse transpose, so non-uniform scale keeps normals right)
  and an RGBA tint. Instances that share the mesh `Arc`, the material `Arc` and the index range
  make one `draw_indexed`. Each camera culls every instance by its bounding sphere against the
  frustum before batching.
- **WebGL2**: no compute (the environment prefilter, scene copy, bloom and FXAA are render
  passes), no storage buffers or textures, two bind groups (frame: uniform, shadow map and
  comparison sampler, environment cube, BRDF table, scene copy and a linear sampler; material:
  uniform, 4 textures and a sampler: 8 textures of the 16 guaranteed), 11 vertex
  attributes of the 16 guaranteed, u32 indices, `Depth32Float`, RGBA8 textures with CPU mipmaps
  (box-filtered in linear light for sRGB images). The tests open their device with
  `Limits::downlevel_webgl2_defaults()`. The tests also translate every built-in pipeline to
  GLSL ES 3.00 (`#version 300 es`) with naga, as wgpu's GL backend does.
- **Never crashes**: meshes, textures and custom shaders are checked before wgpu sees them,
  because wgpu treats validation errors as fatal. Buffer creation and custom pipelines run under
  error scopes. An instance whose resources fail is skipped and reported in
  `FrameStats::warnings`. Its transform may be non-finite, its mesh too big for the device, its
  texture too big or mis-sized. A custom shader that fails its checks draws the magenta error
  surface and its error is reported every frame.

## Environment maps (IBL)

`Environment::map: Option<Arc<EnvironmentMap>>` lights the scene from an HDR image instead of
the ambient hemisphere. Without one nothing changes: the hemisphere and its rough specular term
are the default.

- **Input**: an equirectangular Radiance `.hdr` (`EnvironmentMap::from_hdr`), or pixels
  (`from_rgb`, `from_fn`). Orientation as the starter environments' manifest states it: +Z up,
  `u` with the azimuth from −X through −Y, +X, +Y; the top row is +Z. Values are display-linear
  radiance, like ambient light (not lux): `map_intensity` scales them. The decoder is ours
  (RGBE, new-style run-length, flat and old-style repeats, `-Y h +X w` only) and bounded: at most
  64 MiB and 8192 × 4096; non-finite or negative radiance becomes 0, above 60 000 is clamped (it
  must fit a half float). Wider maps are box-filtered to 1024 × 512 before upload.
- **Prefilter (once per map, on the GPU, render passes only)**: the map is uploaded as RGBA16F
  with a CPU mip chain. A cube of `RendererSettings::environment_size` texels a side (256 by
  default, 16 to 512) gets up to 6 mips, roughness `mip / (mips − 1)`. Each face and mip is one
  full-target pass that importance-samples GGX (64 Hammersley samples; mip 0 is a plain lookup)
  and picks the source mip from each sample's solid angle, so rough mips have no fireflies. The
  cube is RGBA16F where the device renders to it, otherwise RGBM in RGBA8 (range 0..16), decoded
  when sampled.
- **Diffuse**: nine spherical-harmonic coefficients of irradiance ÷ π, computed on the CPU from a
  ≤ 128 × 64 level of the map (cosine-lobe convolved), in the frame uniform.
- **Specular**: split sum. The cube at mip `roughness × last mip` times `F0 · A + B` from a
  32 × 32 BRDF table (GGX, Smith k = α/2 with α = roughness², 128 samples per texel) computed once on the CPU and
  uploaded as RGBA16F the first time a map is used.
- **Controls**: `map_intensity`, `map_rotation` (radians about +Z), `map_as_sky` (draw the map as
  the sky, tone mapped with the scene; otherwise the sky gradient or clear colour stays) and
  `sky_blur` (0 sharp to 1 as blurred as the roughest mip).
- **Failure never panics**: a file that does not decode is an `Err` (the player logs it); a map
  the GPU refuses is reported in `FrameStats::warnings` every frame it is asked for, and the
  frame is lit by the hemisphere. `FrameStats::environment` says whether a map lit the frame.
- **Costs**: loading a 1024 × 512 map is one upload and 36 small passes (6 faces × 6 mips).
  Per pixel, IBL replaces the hemisphere maths with one cube and one table lookup. The GPU copy
  is dropped after 300 frames unused.

## Bloom

`Environment::bloom: Bloom { enabled, threshold, knee, intensity, radius }`, off by default.

- The camera passes draw linear HDR into an RGBA16F frame (the sky and fog write the values that
  tone map back to their display colours, so they look as before).
- Downsample chain: the first step applies a threshold with a soft knee (full above
  `threshold + knee`, a quadratic ramp below) to a 13-tap filtered half-size image; each next
  level is a 13-tap downsample of the last, into its own texture. `radius` 0..1 picks how many
  levels of the most the frame allows (up to 7).
- Upsample chain: smallest first, each level adds a 3 × 3 tent-filtered copy of the level below
  (additive blending).
- Composite: HDR + bloom × `intensity` ÷ levels, then the scene's tone mapping and sRGB, into
  the target. Emissive surfaces are added before tone mapping, so a bright emissive blooms.
- **Off costs nothing**: no HDR frame, no extra pass (`FrameStats::post_passes` is 0), the
  pixels are the same as before. Where RGBA16F is not renderable (or
  `RendererSettings::hdr` is false) the frame is drawn without bloom and a warning says so.

## Glass

`RenderMaterial` has `transmission` (0..1), `ior` (1..3), `thickness` (m, 0..10),
`thin_walled`, `attenuation_color` and `attenuation_distance` (Beer–Lambert: white light takes
that colour after that many metres inside; 0: none). Every value is clamped in the uniform, and
NaN falls back to the default. `RenderMaterial::glass()` is clear glass (IOR 1.5, 0.1 m,
slightly green-blue); parts whose CAD material or appearance names glass (`Glass`,
`Glass - Clear`, `tempered glass`) and that have no material of their own draw with it
(`build_render_scene`; the player maps them to the starter `glass` material, which now
refracts). game-material's `PbrSurface` has the same six fields (serde defaults).

- **With float targets**: after a camera's opaque batches the HDR frame is copied into a
  mip-chained RGBA16F texture (a copy pass and one 2 × 2 downsample pass per mip, up to 6). Glass
  is then drawn without blending: the view ray is refracted by the surface normal and the IOR
  (`refract`), followed `thickness` metres, projected to the screen, and the copy is sampled
  there at mip `roughness × last mip` (rough glass blurs). Thin walls sample straight behind.
  The sample is tinted by the base colour and the absorption and weighted by
  `transmission × (1 − Fresnel)`; Fresnel (F0 from the IOR) mixes in the reflection from the
  environment map (or the hemisphere). Diffuse is scaled by `1 − transmission`.
- **Order**: opaque, then the copy, then glass farthest first (writing depth), then the blended
  surfaces farthest first. So blended surfaces in front of glass show, but glass does not show
  blended surfaces or other glass behind it (they are not in the copy).
- **Fallback**: without float render targets (or with `RendererSettings::hdr` false) there is no
  copy: glass is alpha-blended with the same reflection and an opacity of
  `1 − transmission × (1 − Fresnel) × tint`, drawn with the blended surfaces.

## Anti-aliasing

`RendererSettings::antialiasing`: `Off`, `Msaa`, `Fxaa`, `MsaaFxaa` or `Auto` (the default;
`AntiAliasing::parse` reads `off|msaa|fxaa|msaa+fxaa|auto`).

- **MSAA** is 4× on the camera passes (colour and depth), resolved at the end of each camera
  pass into the frame (the target, the HDR frame or the FXAA intermediate), before the scene
  copy, bloom and tone mapping. Whether the frame's format can multisample is checked once per
  format on the device (a probe texture under an error scope). `Auto` and `Msaa` use FXAA where
  it cannot.
- **FXAA** is a post pass on the display (tone-mapped, sRGB-encoded) image: five luma taps; where
  the local contrast is above `max(1/32, 1/8 of the brightest)` it blends two and four taps
  along the edge direction, keeping the four-tap result only when it stays in the local luma
  range. Without HDR, the camera passes draw into an RGBA8 intermediate for it; with HDR, the
  composite does.
- `FrameStats::samples` and `FrameStats::fxaa` say what a frame used. The player takes `?aa=` on
  the web page (and `?hdr=off` to force the 8-bit path).

## In game data

`game_core::SceneSettings` (all with serde defaults, so older games load unchanged):

```json
"settings": {
  "environment": "textures/showroom-ribbons.hdr",
  "environment_intensity": 1.0,
  "environment_rotation": 0.6,
  "environment_background": true,
  "environment_blur": 0.2,
  "bloom": { "enabled": true, "threshold": 1.2, "knee": 0.4, "intensity": 0.6, "radius": 1.0 }
}
```

`build_render_scene` maps them onto `Environment`, taking the map from
`SceneAssets::add_environment(path, map)` (a missing one is a warning; the hemisphere lights the
scene). `game build` packs `textures/` as before and warns when a scene names an environment
map that is not a file there, or not a `.hdr`. The player decodes each named map from the
bundle when it starts.

## API

```rust
use solidcraft_game_render::*;

// Once per device.
let mut renderer = GameRenderer::new(&device, &queue, RendererSettings { antialiasing: AntiAliasing::Auto, ..Default::default() });

// Per game: prepare assets (meshes are converted once).
let mut assets = SceneAssets::new();
assets.add_model("models/tank.sc", &baked_tank)?;          // game_core::BakedModel
assets.add_environment("textures/studio.hdr", Arc::new(EnvironmentMap::from_hdr(&hdr_bytes)?));
assets.add_material("steel", Arc::new(RenderMaterial::color([0.56, 0.57, 0.58, 1.0], 1.0, 0.35)));

// Per frame.
let (scene, warnings) = build_render_scene(&world.scene, &assets, world.time as f32);
let stats = renderer.render(&device, &queue, &mut encoder, Target { view: &surface_view, format, width, height }, &scene)?;

// Offscreen (native): thumbnails and tests.
let shot = Offscreen::new(&device, 256, 256)?;
let (rgba, stats) = shot.render_rgba(&mut renderer, &device, &queue, &scene)?;
```

You can also build a `RenderScene` by hand: `DrawInstance::new(mesh, material, matrix)` plus
`.tint`, `.indices`, `.cast_shadows`. Primitives are `RenderMesh::cuboid`, `plane` and `sphere`.
Textures are `RenderTexture::new(w, h, rgba8, ColorSpace::Srgb)`, `solid` and `checker`.

`RenderMaterial` fields:

| Field | Meaning |
|---|---|
| `base_color` | linear RGBA, times `base_color_texture` and the instance tint |
| `metallic`, `roughness` | times the blue and green channels of `metallic_roughness_texture` |
| `emissive` | linear RGB, times `emissive_texture`, added after lighting |
| `normal_texture`, `normal_scale` | tangent-space normal map. Tangents come from screen-space derivatives: baked CAD meshes carry none |
| `alpha` | `Opaque`, `Mask { cutoff }`, or `Blend` (sorted, no depth write, casts no shadow) |
| `double_sided`, `unlit`, `uv_transform` (scale xy, offset zw), `wrap`, `nearest` | as named |
| `custom` | `CustomShader { wgsl, params: [[f32; 4]; 4] }` (below) |

### Custom-shader contract

This is the target of the [material engine's](materials.md) shader graphs and of hand-written
WGSL. A material's `custom.wgsl` defines one function, plus any helper functions, constants and
structs it needs:

```wgsl
fn surface(input: SurfaceInput, base: Surface) -> Surface
```

`base` is the material as authored: base colour (times its texture and the instance tint),
metallic, roughness, emission and the normal (after the normal map). The function returns the
surface to light. The renderer provides:

```wgsl
struct SurfaceInput {
    world_position: vec3<f32>,   // metres
    normal: vec3<f32>,           // unit, world space
    uv: vec2<f32>,               // after the material's UV scale and offset
    view_direction: vec3<f32>,   // unit, from the point toward the camera
    time: f32,                   // seconds of game time
    params: array<vec4<f32>, 4>, // the material's sixteen custom numbers
}
struct Surface {
    base_color: vec4<f32>,       // linear RGBA (alpha used by masked and blended materials)
    metallic: f32,
    roughness: f32,
    emissive: vec3<f32>,         // linear, added after lighting
    normal: vec3<f32>,           // world space; need not be unit
}
fn sample_base_color(uv: vec2<f32>) -> vec4<f32>  // the base colour texture (uniform control flow)
```

Not allowed: resource bindings, module-scope `var`s, entry points, `override` constants, names
that begin with `sc_` or `Sc`, and redefining `Surface`, `SurfaceInput` or `sample_base_color`.
`shader::check_custom(src)` applies these rules and validates the whole module with naga.
Capabilities are empty, so no f16, no 64-bit and nothing beyond WebGL2. Sources are limited to
64 KiB. The same text is in `CUSTOM_SHADER_CONTRACT`, so the editor can show it. Each distinct
source gets its own shader module and pipelines, keyed by a hash of the source. The material's
`unlit` flag still applies: an unlit custom surface shows its `base_color` and `emissive`
directly.

Example, glowing stripes:

```wgsl
fn surface(input: SurfaceInput, base: Surface) -> Surface {
    var s = base;
    let stripe = step(0.5, fract(input.world_position.z * 4.0));
    s.base_color = mix(input.params[0], input.params[1], stripe);
    s.emissive = input.params[1].rgb * stripe * 0.5;
    return s;
}
```

## How to try it

```sh
export CARGO_TARGET_DIR=...   # your own
cargo test -p solidcraft-game-render                       # unit tests, WGSL/GLSL checks, GPU pictures
GAME_RENDER_REQUIRE_GPU=1 cargo test -p solidcraft-game-render   # fail instead of skipping without an adapter
GAME_RENDER_DUMP=/tmp cargo test -p solidcraft-game-render showcase   # writes /tmp/game-render-showcase.ppm
WGPU_BACKEND=gl cargo test -p solidcraft-game-render       # on the OpenGL ES backend WebGL2 uses
cargo check -p solidcraft-game-render --target wasm32-unknown-unknown
```

The showcase scene is a checker floor with a blue plastic cube, a gold metal sphere, a
see-through red sphere, a cube with a custom striped glowing surface, sun shadows, an orange
point light, sky and fog, at 4× MSAA.

## Performance notes

- One draw call per (pipeline, material, mesh, index range) per camera, whatever the instance
  count. 100 bricks sharing a mesh and a material are 1 call (tested). An RTS army is a few
  calls per unit type.
- The CPU cost per frame is linear in instances: culling, then 128 bytes written per visible
  instance per camera and per shadow caster. Everything goes into one instance buffer that grows
  to a power of two. 10 000 instances upload about 1.3 MB a frame per camera.
- `build_render_scene` clones `Arc`s only. It never copies meshes. Convert baked models once
  with `SceneAssets::add_model`.
- Shadows cost one extra depth pass over the casters. Turn them off with
  `RendererSettings::shadows` or per light. Transparent instances are sorted on the CPU and merge
  only with a same-key neighbour, so many overlapping transparent objects mean many draws.
- The first use of a custom shader compiles its module and pipelines: a one-frame hitch. Warm up
  by rendering a frame offscreen at load.
- WebGL2: a frame's uniform is 1584 bytes per camera (16 KiB is guaranteed). The material
  uniform is 176 bytes.
- Bloom costs `2 × levels` half-size-and-smaller passes plus the composite; glass costs one
  copy pass and up to 5 downsample passes per camera that sees glass, and a second camera pass.
  FXAA is one full-target pass. None of them runs on a frame that does not use it.

## Progress log

### 2027-01-01

- Branch `game/render-ibl-bloom` (from `feat/game-engine`, with `game/runtime` merged in for the
  player's use of this crate and `scripts/build-player-web.sh`):
  - `environment` (new, public): Radiance `.hdr` decoding, equirectangular lookups, SH9
    irradiance, the BRDF table and half floats, all on the CPU and bounded.
  - `ibl` (new): the GPU prefilter (a GGX cube, one mip per roughness) in render passes, with an
    RGBM fallback.
  - `post` (new): the HDR frame, bloom chain, composite, scene copy with mips and FXAA.
  - Shading: IBL in `sc_shade`, transmission (refraction or the blended fallback), linear output
    on the HDR path; the sky draws the map.
  - `RendererSettings` has `antialiasing` (replacing `sample_count`), `hdr` and
    `environment_size`; `FrameStats` has `post_passes`, `samples`, `hdr`, `fxaa`, `environment`.
  - Game data: `SceneSettings` environment and bloom fields, `PbrSurface` transmission fields,
    the starter `glass` material refracts, game-build warns about unpacked environment maps, the
    player decodes them and takes `?aa=` and `?hdr=off`.
  - `games/render-showcase` (generated by `games/tools/render_showcase.py`): CAD parts in
    polished steel, brushed aluminium, rubber, painted metal and CAD glass, an emissive
    indicator, a checker panel behind the glass and thin rods for the edges, lit by
    `showroom-ribbons.hdr` with bloom.
- Checked so far:
  - `cargo clippy -p solidcraft-game-render --all-targets -- -D warnings` passes.
  - `cargo test -p solidcraft-game-render` on llvmpipe (Vulkan, WebGL2 limits): 21 of 22 pass.
    The new GPU test renders the metal sphere reflecting the map (red above, blue below, for
    float and RGBM cubes), the prefilter's detail falling mip by mip, a bloom halo and the
    fallback warning, bloom off with no post pass, glass at IOR 1 matching what is behind
    exactly (difference 0.0), and IOR 1.5 visibly magnifying the checker behind it. Its
    bend threshold was then changed (from a guessed mean difference of 25 to a count of
    pixels that flip), the BRDF table's Smith k fixed to α/2 and two decoder tests' tolerances
    corrected; that last run, and the rest of the test (frosted blur, hostile values, blended
    fallback, AA counts), has not run yet.
  - Not yet run: `WGPU_BACKEND=gl`, clippy and tests of game-core, game-material, game-build
    and the player, the wasm check, `cargo xtask layers`, `lists` and `assets`. The build
    stopped when the VM's disk fell under its 35 GB floor.
- Not done: the editor's material mirror (`crates/game-editor/src/material.rs`) has no
  transmission fields yet; glass does not see other glass or blended surfaces behind it; the
  refraction is one screen-space offset (no second interface), so a thick glass sphere does
  not invert the image; reflections are the environment only (no screen-space or planar
  reflections); the prefilter runs at load, on the window thread.

- Landed on `game/render` (commits after `game/base` 65ccd530828): the crate, in these modules:
  - `math`: reversed-depth projections, `look_at`, inverse, normal matrix.
  - `mesh`: `RenderMesh` from `BakedMesh`, sorted by face, plus primitives.
  - `material`: PBR, textures, custom shaders.
  - `scene`: `RenderScene`, cameras, lights, environment, `SceneAssets`, `build_render_scene`.
  - `shader`: the WGSL, `check_custom`.
  - `renderer`: `GameRenderer` with caches, instancing, culling, shadow, sky and camera passes.
  - `offscreen`: read-back.
- Checked:
  - `cargo test -p solidcraft-game-render`: 13 tests. The GPU runs were on llvmpipe (Vulkan),
    with the device opened under `downlevel_webgl2_defaults`. They check pixel colours of a lit
    cube (the top lit by the sun, the front by ambient light only, the background the clear
    colour), the same through a non-sRGB target, sun shadows on a floor, 100 instanced bricks in
    one draw with a per-instance tint, frustum culling, a custom surface, the magenta error
    surface for a broken one, a nearest-sampled checker texture, point and spot falloff, two
    camera viewports, the sky, a frame with no camera, hostile instances (NaN transforms, empty
    meshes, oversized textures), 4× MSAA, and a game-core scene rendered through
    `build_render_scene`.
  - The same 13 tests also pass on wgpu's OpenGL ES backend (`WGPU_BACKEND=gl`, llvmpipe).
    That is the backend WebGL2 uses.
  - naga validates every built-in pipeline and translates it to GLSL ES 3.00 in a unit test.
  - `cargo clippy -p solidcraft-game-render --all-targets -- -D warnings`,
    `cargo check --target wasm32-unknown-unknown` and `cargo xtask layers` pass.
- Next:
  - an egui paint-callback helper for the [editor](editor.md) and [editor integration](editor-integration.md),
  - a `Surface`-based adapter for the [player](player.md),
  - picking by object id,
  - image-based environment lighting from `SceneSettings::environment`,
  - async read-back on the web.

## Needs from others

- **[Core](core.md)**:
  - Agree on the camera and light convention above: local −Z forward, +Y up, world +Z up. If
    core prefers another, the one place to change is `RenderCamera::view_proj` and the light
    direction in `build_render_scene`.
  - `Camera::clear_color` is read as linear RGBA.
  - `SceneSettings::ambient` feeds the sky hemisphere (the ground gets half).
  - A `look_at` helper on `Transform` (quaternion) would let the editor aim cameras. The
    renderer has a matrix `math::look_at`.
- **[Materials](materials.md)**:
  - Compile shader graphs to the `surface` contract above, and check them with
    `solidcraft_game_render::shader::check_custom`. The materials crate is L1, so it cannot
    depend on this L5 crate. It can copy the contract text, or an integration test can run the
    check.
  - Convert `game_material` definitions into `RenderMaterial`. Texture sets arrive as RGBA8
    `RenderTexture`s; the decoding (PNG, JPEG, KTX2) is yours or the build's.
- **[Build](build.md)**: baked meshes need `uvs` for textures and normal maps, and
  `triangle_faces` for per-face materials.
- **[Editor](editor.md) and [editor integration](editor-integration.md)**: render into an
  offscreen texture (any RGBA8 or BGRA8 format) in the egui-wgpu `prepare` callback and show it
  as an egui texture. The renderer records its own passes, with its own depth and MSAA
  attachments, so it does not draw inside egui's render pass.

## Open questions

- Custom WGSL can loop forever. naga cannot tell, and browsers reset the context on a GPU
  timeout. Should the shader graph compiler emit only bounded loops, with hand-written WGSL
  reviewed at build time?
- Cascaded shadow maps for long tank ranges. One map that follows the camera is v0.
- Shadows from point and spot lights (cube maps on WebGL2 are possible but costly).
- Skinned or joint-driven parts: today each baked part is its own instance, with its transform
  updated by physics. That suits rigid CAD assemblies. Is anything deformable planned?
