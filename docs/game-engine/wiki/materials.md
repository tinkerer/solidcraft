# Material engine

Workstream 4 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-material` covers physical and PBR materials, UV mapping, texture sets, and shader graphs compiled to WGSL.

## Status

In review. The crate is on branch `game/material` and is waiting to be merged into `feat/game-engine`.

## Design

A game material is one JSON file, `materials/<id>.json` in a game folder. It holds five things:

| Part | Type | What it is for |
|---|---|---|
| Physical | `PhysicalMaterial` | Mass and contacts: density (kg/m³), static and dynamic friction, restitution, Mohs hardness. |
| Surface | `PbrSurface` | Metal-roughness PBR: base colour and map, metallic, roughness, a metallic-roughness map, a normal map with a strength, occlusion, emission, clearcoat, alpha mode (opaque, mask, blend), double-sided. |
| Texture set | `BTreeMap<String, TextureRef>` | Up to 8 textures, by name. Each is an image file or a procedural pattern, with a sampler, a colour space and a UV transform. |
| Shader | `ShaderSource` | `pbr` (the surface as it is), `graph` (a shader graph) or `wgsl` (hand-written). |
| UV mapping | `UvMapping` | How the build step fills the UVs of meshes that use the material. |

The crate contains no GPU code. The renderer consumes `CompiledMaterial`.

### Physical materials and CAD

The CAD side names materials in `solidcraft_doc::MATERIALS` (name, density in g/cm³, look):
`Default`, `Steel`, `Stainless Steel`, `Aluminum`, `Brass`, `Copper`, `Titanium`, `Cast Iron`,
`ABS Plastic`, `PLA`, `Nylon`, `Polycarbonate`, `Oak` and `Glass`. A design can also define its
own user materials, each with a density. Appearances such as `Steel - Satin` and
`Glass - Clear` live in a separate library.

- `CAD_PHYSICAL` has one row for each CAD name, with the same density (g/cm³ × 1000). It also has game-only rows: `Rubber`, `Concrete`, `Brick` and `Ice`.
  - game-material is at layer 1 and cannot read doc (layer 2). A test therefore pins the names and densities to doc's table by value.
  - Friction, restitution and hardness are rough textbook figures chosen for play: dry, at room temperature, against steel or the same material. They are not engineering data.
- `PhysicalMaterial::for_cad_material(name)` matches names this way:
  - exact names, ignoring case and surrounding spaces;
  - appearance names (`Steel - Satin` becomes `Steel`);
  - grades and other spellings, by keyword: `6061 Aluminum`, `Aluminium`, `304 Stainless Steel`, `ABS`, `PETG`, `Rubber - Black`, `Wood - Oak`.
- `PhysicalMaterial::from_cad(name, density)` is what the bake uses. When a design stores its own density (a user material), that density wins over the built-in one.
- `contact(&other)` combines two materials at a contact: friction by geometric mean, restitution by maximum. Other rules are available through `contact_with`.

### UV mapping

`apply_uv_mapping(&mut BakedMesh, &UvMapping)` sets the UVs on the mapping's faces (persistent face names) or on every face. The projections are:

- **Planar**: `u = (p − origin)·û / |u_axis|`. The length of an axis is the number of metres one repeat of the texture covers.
- **Box**: projects each triangle onto the side of a box it faces most, which is the bake-time form of tri-planar mapping. Each side is oriented so a texture reads the right way round from outside.
- **Cylindrical**: U goes once round the axis, starting at `reference`. V runs along the axis, `height` metres per repeat.
- **Spherical**: U is longitude and V is latitude (0 at the south pole, 1 at the north pole).
- **Face parameters**: keeps the UVs baked from each B-rep face's own (u, v) and normalises them per face. The options are:
  - `keep`;
  - `unit_square` (one copy of the texture per face);
  - `metric` (the default): U and V are scaled separately by least squares, so UV distance equals surface distance in metres. This is exact for affine parameterisations, such as a cylinder's angle × length. Every face then gets the same texel density, whatever its parameterisation.

UVs are computed per triangle corner, and a vertex is split wherever its corners disagree. This
handles box edges, seams and poles:
- **Seams**: when a triangle's U spans more than half the texture, its low corners are shifted up by 1.
- **Poles and points on the axis**: a corner there takes the mean U of the triangle's other corners.

Original vertex indices stay valid, because split copies are appended at the end. A `UvTransform` (scale, then rotation, then offset) is applied afterwards. `UvProjection::box_fit` and `cylinder_fit` derive a projection from the mesh's bounds.

Cylindrical mapping also stretches the end caps, which is expected. To map the caps, give them their own `UvMapping` with `faces` and a planar projection.

### Procedural textures

`ProceduralTexture::generate(size)` returns an sRGB `RgbaImage`. The patterns are:

- `checker`
- `noise` (fractal value noise)
- `brushed_metal`
- `camo` (2 to 6 colours, domain-warped)
- `brick` (running bond, per-brick tone)
- `wood_grain`
- `normal_from_height`, which turns another pattern's height into a linear tangent-space normal map. Bricks stand out of their mortar; other patterns use their brightness as height.

Properties of every pattern:
- Each one repeats with period 1, so tiles have no seams (this is tested).
- Generation uses only integer hashing, basic arithmetic and `floor`, so every platform produces the same bytes.
- Colour and normal images share one orientation: row 0 is V = 1 (this is tested).

### Shader graphs and the WGSL interface

Every material compiles to one function:

```wgsl
fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut
```

The structs are in `wgsl::SURFACE_INTERFACE` (versioned by `INTERFACE_VERSION`):

- `ScSurfaceIn`: `world_position`, `normal`, `uv`, `view_dir`, `color`, `time`.
- `ScSurfaceOut`: `base_color`, `alpha`, `metallic`, `roughness`, `normal`, `emission`, `occlusion`, `clearcoat`, `clearcoat_roughness`.

**Contract for the renderer:**
- Build the fragment shader as `SURFACE_INTERFACE`, then `CompiledMaterial::wgsl`, then your lighting code.
- Call `sc_material` once per fragment, in uniform control flow.
- Bind texture slot `i` in group `MATERIAL_GROUP` (2): the texture at binding `2i` and its sampler at `2i + 1`. `CompiledMaterial::textures` lists the slots, in name order.
- Names starting with `sc_` or `scm_` belong to materials.

Each material also carries helpers that both graph and hand-written code can use:
`scm_hash2`, `scm_value_noise`, `scm_fbm`, `scm_checker`, `scm_uv_transform`,
`scm_perturb_normal` (normal mapping from screen-space derivatives, with no tangents needed) and
`scm_fresnel`.

**Graphs.** A graph is JSON: a list of nodes, each with an `id`, an `op` and `inputs`. An input is one of:
- another node's id;
- `id.swizzle` (`tex.rgb`, `uv.x`);
- a number;
- a vector.

The ops are:

| Group | Ops |
|---|---|
| Inputs | `uv`, `normal`, `world_position`, `view_dir`, `time`, `vertex_color`, `constant`, `texture` |
| Maths | `add`, `subtract`, `multiply`, `divide`, `min`, `max`, `pow`, `step`, `negate`, `one_minus`, `abs`, `floor`, `fract`, `sqrt`, `sin`, `cos`, `saturate`, `mix`, `clamp`, `smoothstep` |
| Vectors | `dot`, `cross`, `normalize`, `length`, `distance`, `combine` |
| Patterns and surface | `checker`, `noise`, `fbm`, `uv_transform`, `normal_map`, `fresnel` |
| Output | `output` (exactly one) |

Output pins left unconnected keep the PBR surface's constants.

Types are checked before any code is generated:
- A float widens to any vector, and a vector narrows to a shorter one.
- Maths ops are generic: their result takes the widest input type.
- Cycles, unknown pins, unknown textures and non-finite numbers are errors on the node.

Each node becomes one `let` line, and the compiler keeps a map from line to node. If naga rejects generated code, the error therefore still names a node (`MaterialError::node_id()`).

**Hand-written WGSL** (`shader: {"kind": "wgsl", "source": …}`) must define `sc_material` with the interface signature. The compiler checks this with naga: the source is parsed and validated as a complete fragment module, and the signature is checked.
- The source can use the texture set as `scm_t_<name>` and `scm_s_<name>`.
- It may not declare entry points or bindings of its own.
- Error lines are lines of the author's own source.

### Starter library

The library is in `crates/game-material/materials/`, and `starter_materials()` returns it:

| Id | CAD material | Shows |
|---|---|---|
| `steel` | Steel | brushed-metal map, box UVs |
| `painted-steel` | Steel | clearcoat enamel |
| `rubber` | Rubber | normal map from noise |
| `glass` | Glass | alpha blend, double-sided |
| `wood` | Oak | wood-grain map, metric face-parameter UVs, varnish clearcoat |
| `brick` | Brick | brick colour and normal maps |
| `concrete` | Concrete | mottled noise, pitted normals |
| `camo` | Steel | shader graph: camouflage paint worn to bare metal by an fbm mask (for Iron Tread) |
| `energy-field` | none (explicit physical) | hand-written WGSL: Fresnel rim glow and bands that scroll with time |

### Upstream appearances and textures

A CAD part baked into a game keeps the look its design gives it. `game build` resolves each
baked part's look in the design, records it as `BakedPart::appearance` (game-core), and writes it
as a game material, `materials/cad-<hash>.json`, with its images under `materials/textures/`.
The code is in `crates/game-build/src/appearance.rs`.

**What maps over:**

| In the design | In the game material |
|---|---|
| The body's assigned appearance (its own, else its component's), or a colour it was imported with | `surface.base_color` (sRGB to linear) |
| Opacity below 1 | `base_color` alpha and `alpha_mode: blend` |
| PBR metallic and roughness (looks such as `Steel - Satin PBR`) | `surface.metallic`, `surface.roughness`. A plain colour has none, so metallic is 0 and roughness 0.5. |
| Glow (emissive colour and strength) | `surface.emission`, `emission_strength` |
| Base colour map | the `base_color` texture (sRGB); the base colour becomes white, because the map replaces the colour as it does in the design's renderer |
| OpenGL normal map and its strength | the `normal` texture (linear), `normal_strength` |
| Roughness and metallic maps | packed into one `metallic_roughness` texture (roughness in green, metallic in blue). The constant of a role that has a map becomes 1. A role without a map gets a white channel, so the look's constant stands alone. |
| The maps' planar projection (origin, and u and v repeat vectors in mm, in the body's definition frame) | a `planar` UV mapping in the part's frame, in metres, at the same physical repeat. V is negated when the images run the other way (the starter surfaces do). |
| The part's engineering material | `cad_material`, so `physical()` and the bake's mass use the same material as before |

Rules:

- **Which maps.** The maps come from the render setup named `Game`, the one Play mode's Game View shows. When `Game` does not map a body, they come from the first other setup, by name, that does. Both built-in starter surfaces (`SURF-001` to `SURF-048`) and images embedded in the design work.
  - A CLI or app built without `bundled-render-library` has no built-in images. Its bake warns and keeps the look without the maps.
- **Sharing.** The material id is a hash of the material and the look, so identical looks share one material. Two parts share one only when they have the same look, the same maps, the same projection and the same CAD material.
- **Several bodies in one part.** A part that is several bodies takes one look: that of its heaviest body with maps, else that of its heaviest body with a look. A warning names the look it took.
- **Limits.** These are the design's own limits:
  - each image at most 1024 pixels a side and 16 MiB;
  - PNG or JPEG only;
  - at most 32 distinct images per bake.

  Every image is decoded with those limits and written again as PNG, because the players read PNG only. An image that breaks a limit, or does not decode, is left out with a warning, and the rest of the look is kept.
- **Precedence in the player.** The game author's material wins:
  1. an object's `material` component;
  2. else the part's baked look (`appearance.material`);
  3. else the material named as its CAD material, as before.

  The same order picks the UV mapping the player fills into the part's mesh. The flat renderer draws the look's colour.
- **Files with the same name.** A file in the game's own `materials/` folder with the same name as a baked one wins, and the build warns.

**What does not map over:**

- **A look that comes only from the physical material**, such as a Steel body with no appearance. The part has no `appearance`, and the player goes by `cad_material` as before, for example to the starter `steel` material.
- **Face appearances.** A part takes its body look, and the bake warns. Per-face materials would need `face_overrides` generated on the object side.
- **Index of refraction.** It is recorded in `appearance.dielectric_ior`, but game materials have no field for it. Glass recipes, transmission, clear coats set in render setups, and optics bindings are not carried either.
- **Height maps.** The starter pack's 16-bit height maps are for authoring only upstream as well. There is also no ambient occlusion map, which is the constant 1 upstream too.
- **Projection shape.** The projection is planar, as it is upstream. Faces running along the projection direction show streaks, as they do in the design's own view. Change the mapping by giving the object a material of your own (box, cylindrical or face-parameter UVs).

## API

```rust
use solidcraft_game_material::*;

// Physical
let (name, steel) = PhysicalMaterial::for_cad_material("304 Stainless Steel").unwrap_or(("Default", PhysicalMaterial::DEFAULT));
let m = PhysicalMaterial::from_cad(part.cad_material.as_deref(), None);
let kg = m.mass_from_mm3(volume_mm3);
let pair = m.contact(&other);            // static/dynamic friction, restitution, hardness difference

// Materials
let mat = GameMaterial::from_json(&text)?; // size-bounded, validated
let compiled = mat.compile()?;             // naga-validated WGSL + texture slots + alpha mode
let shader = format!("{}{}", wgsl::SURFACE_INTERFACE, compiled.wgsl); // or compiled.full_source()
let phys = mat.physical();                 // explicit, else from cad_material, else default

// UVs (game-build, at bake time)
if let Some(uv) = &mat.uv { apply_uv_mapping(&mut part.mesh, uv)?; }

// Textures (game-build bakes them; the player can also generate them at load)
if let TextureSource::Procedural { pattern, size } = &binding.texture.source { let img = pattern.generate(*size)?; }

// Graphs (the editor's material canvas)
let code = graph.compile(&mat.surface, &mat.textures)?; // Err(MaterialError::Node { node, .. }) names the node
```

Every error is a `MaterialError`, and nothing in the crate panics on hostile input. Limits:

| What | Limit |
|---|---|
| Material JSON | 1 MiB |
| Graph | 512 nodes |
| Textures per material | 8 |
| Image side | 4096 pixels |
| Hand-written WGSL | 64 KiB |
| Procedural texture nesting | 4 levels |

Texture paths must stay inside the game folder.

## How to try it

```sh
export CARGO_TARGET_DIR=…   # your own
cargo test -p solidcraft-game-material
# check material files, print a material's full WGSL, dump procedural textures as PPM
cargo run -p solidcraft-game-material --example material_tool -- check crates/game-material/materials/*.json
cargo run -p solidcraft-game-material --example material_tool -- wgsl crates/game-material/materials/camo.json
cargo run -p solidcraft-game-material --example material_tool -- starters /tmp/textures
```

## Progress log

### 2027-01-01

**Landed** on `game/material`:
- The whole crate: physical materials and the CAD lookup, the PBR surface, textures and samplers, UV projections with seams and face parameters, procedural textures, the shader-graph compiler, hand-written WGSL, naga validation, nine starter materials and the `material_tool` example.
- A separate commit moves `game-core` to layer 0 in `xtask/src/layers.rs`. Without it, game-material (L1) cannot depend on it for `BakedMesh`.

**Checked:**
- `cargo test -p solidcraft-game-material` passes 43 tests. They include seams on a tube and a lat-long sphere, box orientation on a cube, metric face parameters on a cylinder face in radians × mm, tiling and determinism of every pattern, a graph that uses every op, naga errors mapped to nodes and lines, and hostile input.
- `cargo clippy -p solidcraft-game-material --all-targets -D warnings`: clean.
- `cargo check --target wasm32-unknown-unknown`: builds.
- `cargo xtask layers`, `licences --check`, `lists` and `mesh-decisions`: all OK.
- I looked at every starter texture as an image.

**Next:**
- Hook up to game-build (UVs and textures at bake time) and to game-render (compose the shader, bind slots).
- A material editor canvas in game-editor.
- Image-file decoding, once the build pipeline picks an image crate.

### 2027-01-01 (appearance bridge)

**Landed** on `game/appearance-bridge`:
- Upstream appearances and texture maps become game materials at bake time: [Upstream appearances and textures](#upstream-appearances-and-textures).
- In the player, a part with no material component is drawn with its baked look. The PBR renderer takes the look's material and its UV mapping; the flat renderer takes its colour.

**Checked:**
- game-build tests: the scalars, map roles, mapping and packed roughness of a real design; the fallback; hostile images; the cache; and that an author's file wins.
- game-core tests: old bundles load, and hostile appearance values are refused.
- player test: material precedence in both renderers.
- All of these pass with `cargo test -p solidcraft-game-core -p solidcraft-game-build -p solidcraft-player -p solidcraft-game-render`.
- `games/appearance-demo` (written by `games/tools/appearance_demo.py`) holds three parts: a walnut-mapped plank, a carbon-twill cover and a copper knob. Built with the pre-bridge CLI and player, they show only palette colours.

**Not checked yet:** the disk filled up before these could run:
- clippy with `-D warnings`;
- the wasm check;
- `cargo xtask layers` and `lists`;
- a CLI and web player built with the bridge, and so the "after" screenshot.

**Next:**
- Face appearances, as `face_overrides`.
- Box or tri-planar UVs when a look has maps but the body's faces run along the projection.
- An IOR and transmission field, if game materials grow glass.

## Needs from others

**[Core](core.md):** `game_core::baked::MAX_VERTICES` is not re-exported, so game-material keeps its own copy (4 000 000). Please re-export it.

**[Rendering](rendering.md):**
- Use the WGSL interface described above.
- Before `sc_material`, flip `normal` on back faces of double-sided materials.
- Pass white `color` when a mesh has no vertex colours.
- Treat `emission` as linear radiance added after lighting.
- Draw `AlphaMode::Mask { cutoff }` with a discard, and sort `Blend` back to front.

**[Build](build.md):**
- For each baked part:
  - call `PhysicalMaterial::from_cad(part.cad_material, user density)` for mass;
  - bake UVs from B-rep face parameters into `BakedMesh::uvs`, so the `face_parameters` mapping has something to normalise;
  - apply the material's `uv` mapping after baking.
- Generate procedural textures into `textures/` in the bundle, or leave them for the player to generate at load.

**[Physics](physics.md):** `PhysicalMaterial::contact` gives the friction and restitution for a pair of materials. A `Collider`'s own `friction` and `restitution` override them.

**[Editor](editor.md):** graph errors carry the node id (`MaterialError::node_id()`), so the canvas can mark the node. `GraphNode::position` stores where a node sits on the canvas.

## Open questions

- **Vertex colour**: should `BakedMesh` carry vertex colours (CAD face colours), or should face colours become per-face material overrides (`MaterialRef::face_overrides`)? The latter needs no mesh change.
- **Second UV set**: should there be one for lightmaps or decals? The interface has one `uv` today. Adding `uv1` would bump `INTERFACE_VERSION`.
- **Material parameters**: should they be exposed as uniforms, so scripts can change a tint at run time without recompiling? Today graph constants are baked into the code.
