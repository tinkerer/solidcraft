# Game renderer

Workstream 5 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-render` (`solidcraft-game-render`): the wgpu renderer for game scenes. It runs on
native backends, WebGPU and WebGL2.

## Status

In progress. v0 is on branch `game/render`: PBR, textures, custom WGSL surfaces, sun shadows,
point and spot lights, sky, fog, instancing, several cameras, offscreen read-back. It is tested
headless on lavapipe under WebGL2 limits. It is not yet wired into the editor or the player.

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
     mesh, then blended batches from the farthest first.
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
- **WebGL2**: no compute, no storage buffers or textures, two bind groups (frame: uniform, shadow
  map and comparison sampler; material: uniform, 4 textures and a sampler), 11 vertex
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

## API

```rust
use solidcraft_game_render::*;

// Once per device.
let mut renderer = GameRenderer::new(&device, &queue, RendererSettings { sample_count: 4, ..Default::default() });

// Per game: prepare assets (meshes are converted once).
let mut assets = SceneAssets::new();
assets.add_model("models/tank.sc", &baked_tank)?;          // game_core::BakedModel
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
- WebGL2: a frame's uniform is 1376 bytes per camera (16 KiB is guaranteed). The material
  uniform is 144 bytes.

## Progress log

### 2027-01-01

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
