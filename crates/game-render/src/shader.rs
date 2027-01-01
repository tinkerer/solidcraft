//! The renderer's WGSL, how a custom surface function is joined to it, and the checks a custom
//! function must pass before wgpu sees it.
//!
//! Every built-in pipeline stays inside WebGL2's downlevel limits: no compute, no storage
//! buffers, no storage textures, at most 11 vertex attributes, two bind groups of uniforms and
//! sampled textures, and shadow lookups through `textureSampleCompareLevel` (no derivatives, so it
//! may sit in a loop or a branch).

use crate::RenderError;
use crate::material::MAX_CUSTOM_WGSL;

/// Declarations every main and sky shader shares: the frame uniform (camera, lights, sky, fog,
/// shadow), the shadow map, the sky gradient and the output transfer.
pub const COMMON_WGSL: &str = r#"
const SC_PI: f32 = 3.14159265;
const SC_MAX_LIGHTS: u32 = 16u;

struct ScLight {
    // xyz: world position; w: kind (0 directional, 1 point, 2 spot)
    position: vec4<f32>,
    // xyz: the unit direction the light travels; w: range in metres
    direction: vec4<f32>,
    // rgb: intensity times exposure; w: 1 when this light casts the shadow map
    color: vec4<f32>,
    // x: cosine of the outer cone, y: cosine of the inner cone
    cone: vec4<f32>,
}

struct ScFrame {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    shadow_view_proj: mat4x4<f32>,
    // w: seconds of game time
    camera_position: vec4<f32>,
    // w: how many lights are in use
    ambient_sky: vec4<f32>,
    // w: tone mapping (0 clamp, 1 exponential)
    ambient_ground: vec4<f32>,
    // w: 1 for the gradient sky, 0 for a flat clear colour (zenith)
    sky_zenith: vec4<f32>,
    // w: cosine of the sun disc's radius (0: no disc)
    sky_horizon: vec4<f32>,
    // w: 1 when the shader must encode sRGB itself (a non-sRGB target)
    sky_ground: vec4<f32>,
    // xyz: toward the sun; w: unused
    sun_direction: vec4<f32>,
    // rgb: sun disc colour; w: unused
    sun_color: vec4<f32>,
    // rgb: fog colour; w: density per metre (0: no fog)
    fog: vec4<f32>,
    // x: 1 when shadows are on, y: depth bias, z: normal offset (m), w: one texel in UV
    shadow: vec4<f32>,
    lights: array<ScLight, 16>,
}

@group(0) @binding(0) var<uniform> sc_frame: ScFrame;
@group(0) @binding(1) var sc_shadow_map: texture_depth_2d;
@group(0) @binding(2) var sc_shadow_sampler: sampler_comparison;

fn sc_sky_color(direction: vec3<f32>) -> vec3<f32> {
    let up = direction.z;
    if (up >= 0.0) {
        return mix(sc_frame.sky_horizon.rgb, sc_frame.sky_zenith.rgb, sqrt(clamp(up, 0.0, 1.0)));
    }
    return mix(sc_frame.sky_horizon.rgb, sc_frame.sky_ground.rgb, clamp(-up * 4.0, 0.0, 1.0));
}

fn sc_tonemap(color: vec3<f32>) -> vec3<f32> {
    let c = max(color, vec3<f32>(0.0));
    if (sc_frame.ambient_ground.w > 0.5) {
        return vec3<f32>(1.0) - exp(-c * 1.5);
    }
    return min(c, vec3<f32>(1.0));
}

fn sc_encode(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    if (sc_frame.sky_ground.w > 0.5) {
        let low = c * 12.92;
        let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
        return select(high, low, c <= vec3<f32>(0.0031308));
    }
    return c;
}
"#;

/// The mesh pipelines: instanced vertices, the material, lighting and shadows. A surface
/// function (built in, or a material's custom one) completes it.
pub const MAIN_WGSL: &str = r#"
struct ScMaterial {
    base_color: vec4<f32>,
    // w: normal map scale
    emissive: vec4<f32>,
    // metallic, roughness, alpha mode (0 opaque, 1 mask, 2 blend), alpha cutoff
    pbr: vec4<f32>,
    // x: unlit, y: has a normal map
    flags: vec4<f32>,
    // xy: UV scale, zw: UV offset
    uv_transform: vec4<f32>,
    params: array<vec4<f32>, 4>,
}

@group(1) @binding(0) var<uniform> sc_material: ScMaterial;
@group(1) @binding(1) var sc_base_color_texture: texture_2d<f32>;
@group(1) @binding(2) var sc_metallic_roughness_texture: texture_2d<f32>;
@group(1) @binding(3) var sc_normal_texture: texture_2d<f32>;
@group(1) @binding(4) var sc_emissive_texture: texture_2d<f32>;
@group(1) @binding(5) var sc_material_sampler: sampler;

struct ScVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) model0: vec4<f32>,
    @location(4) model1: vec4<f32>,
    @location(5) model2: vec4<f32>,
    @location(6) model3: vec4<f32>,
    @location(7) normal0: vec4<f32>,
    @location(8) normal1: vec4<f32>,
    @location(9) normal2: vec4<f32>,
    @location(10) tint: vec4<f32>,
}

struct ScVaryings {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
}

/// What a surface function knows about the point being shaded.
struct SurfaceInput {
    world_position: vec3<f32>,
    // unit world normal (after the normal map)
    normal: vec3<f32>,
    // after the material's UV scale and offset
    uv: vec2<f32>,
    // unit vector from the point toward the camera
    view_direction: vec3<f32>,
    // seconds of game time
    time: f32,
    // the material's custom parameters
    params: array<vec4<f32>, 4>,
}

/// The surface the renderer lights: linear colours, world normal.
struct Surface {
    base_color: vec4<f32>,
    metallic: f32,
    roughness: f32,
    emissive: vec3<f32>,
    normal: vec3<f32>,
}

/// The material's base colour texture at `uv` (implicit mipmaps: call it in uniform control flow).
fn sample_base_color(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(sc_base_color_texture, sc_material_sampler, uv);
}

@vertex
fn sc_vs(v: ScVertex) -> ScVaryings {
    let model = mat4x4<f32>(v.model0, v.model1, v.model2, v.model3);
    let world = model * vec4<f32>(v.position, 1.0);
    let normal_matrix = mat3x3<f32>(v.normal0.xyz, v.normal1.xyz, v.normal2.xyz);
    var out: ScVaryings;
    out.clip = sc_frame.view_proj * world;
    out.world_position = world.xyz;
    out.normal = normal_matrix * v.normal;
    out.uv = v.uv * sc_material.uv_transform.xy + sc_material.uv_transform.zw;
    out.tint = v.tint;
    return out;
}

fn sc_shadow(world_position: vec3<f32>, normal: vec3<f32>) -> f32 {
    let h = sc_frame.shadow_view_proj * vec4<f32>(world_position + normal * sc_frame.shadow.z, 1.0);
    let ndc = h.xyz / h.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let texel = sc_frame.shadow.w;
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2<f32>(f32(x), f32(y)) * texel;
            lit += textureSampleCompareLevel(sc_shadow_map, sc_shadow_sampler, at, ndc.z + sc_frame.shadow.y);
        }
    }
    return lit / 9.0;
}

fn sc_hemisphere(direction: vec3<f32>) -> vec3<f32> {
    return mix(sc_frame.ambient_ground.rgb, sc_frame.ambient_sky.rgb, clamp(direction.z * 0.5 + 0.5, 0.0, 1.0));
}

fn sc_shade(s: Surface, p: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let n = select(vec3<f32>(0.0, 0.0, 1.0), normalize(s.normal), dot(s.normal, s.normal) > 1e-12);
    let albedo = max(s.base_color.rgb, vec3<f32>(0.0));
    let metallic = clamp(s.metallic, 0.0, 1.0);
    let rough = clamp(s.roughness, 0.045, 1.0);
    let a = rough * rough;
    let a2 = a * a;
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let diffuse = albedo * (1.0 - metallic);
    let n_dot_v = max(dot(n, v), 1e-4);
    var color = vec3<f32>(0.0);
    let count = min(u32(max(sc_frame.ambient_sky.w, 0.0)), SC_MAX_LIGHTS);
    for (var i = 0u; i < count; i++) {
        let light = sc_frame.lights[i];
        var l = -light.direction.xyz;
        var attenuation = 1.0;
        if (light.position.w > 0.5) {
            let to_light = light.position.xyz - p;
            let d2 = max(dot(to_light, to_light), 1e-4);
            l = to_light * inverseSqrt(d2);
            let range = max(light.direction.w, 1e-3);
            let ratio = d2 / (range * range);
            let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
            attenuation = window * window / d2;
            if (light.position.w > 1.5) {
                attenuation *= smoothstep(light.cone.x, light.cone.y, dot(-l, light.direction.xyz));
            }
        }
        let n_dot_l = dot(n, l);
        if (n_dot_l <= 0.0 || attenuation <= 0.0) {
            continue;
        }
        if (light.color.w > 0.5 && sc_frame.shadow.x > 0.5) {
            attenuation *= sc_shadow(p, n);
        }
        let h = normalize(l + v);
        let n_dot_h = max(dot(n, h), 0.0);
        let v_dot_h = max(dot(v, h), 0.0);
        let dd = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
        let distribution = a2 / (SC_PI * dd * dd);
        let visibility = 0.5 / max(n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2) + n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2), 1e-5);
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_dot_h, 5.0);
        color += (diffuse / SC_PI + distribution * visibility * fresnel) * light.color.rgb * (n_dot_l * attenuation);
    }
    let ambient_n = sc_hemisphere(n);
    let ambient_r = sc_hemisphere(reflect(-v, n));
    let fresnel_ambient = f0 + (max(vec3<f32>(1.0 - rough), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    color += diffuse * ambient_n + fresnel_ambient * mix(ambient_n, ambient_r, 1.0 - rough);
    return color;
}

fn sc_fog(color: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if (sc_frame.fog.w <= 0.0) {
        return color;
    }
    let amount = 1.0 - exp(-sc_frame.fog.w * length(p - sc_frame.camera_position.xyz));
    return mix(color, sc_frame.fog.rgb, clamp(amount, 0.0, 1.0));
}

@fragment
fn sc_fs(in: ScVaryings, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let geometric = normalize(in.normal) * select(-1.0, 1.0, front);
    let base_texel = textureSample(sc_base_color_texture, sc_material_sampler, in.uv);
    let mr_texel = textureSample(sc_metallic_roughness_texture, sc_material_sampler, in.uv);
    let normal_texel = textureSample(sc_normal_texture, sc_material_sampler, in.uv).xyz * 2.0 - vec3<f32>(1.0);
    let emissive_texel = textureSample(sc_emissive_texture, sc_material_sampler, in.uv).rgb;
    // The tangent frame from screen-space derivatives: baked CAD meshes carry no tangents.
    let dp1 = dpdx(in.world_position);
    let dp2 = dpdy(in.world_position);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);
    let dp2_perp = cross(dp2, geometric);
    let dp1_perp = cross(geometric, dp1);
    let t = dp2_perp * duv1.x + dp1_perp * duv2.x;
    let b = dp2_perp * duv1.y + dp1_perp * duv2.y;
    let inv_max = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1e-20));
    let scaled = vec3<f32>(normal_texel.xy * sc_material.emissive.w, normal_texel.z);
    let mapped = t * inv_max * scaled.x + b * inv_max * scaled.y + geometric * scaled.z;
    let use_map = sc_material.flags.y > 0.5 && dot(mapped, mapped) > 1e-12;
    let n = select(geometric, normalize(select(geometric, mapped, use_map)), use_map);

    var base: Surface;
    base.base_color = sc_material.base_color * base_texel * in.tint;
    base.metallic = sc_material.pbr.x * mr_texel.b;
    base.roughness = sc_material.pbr.y * mr_texel.g;
    base.emissive = sc_material.emissive.rgb * emissive_texel;
    base.normal = n;
    var input: SurfaceInput;
    input.world_position = in.world_position;
    input.normal = n;
    input.uv = in.uv;
    input.view_direction = normalize(sc_frame.camera_position.xyz - in.world_position);
    input.time = sc_frame.camera_position.w;
    input.params = sc_material.params;
    let s = surface(input, base);

    let mode = sc_material.pbr.z;
    if (mode > 0.5 && mode < 1.5 && s.base_color.a < sc_material.pbr.w) {
        discard;
    }
    var color = s.base_color.rgb;
    if (sc_material.flags.x < 0.5) {
        color = sc_shade(s, in.world_position, input.view_direction);
    }
    color = sc_fog(sc_tonemap(color + s.emissive), in.world_position);
    let alpha = select(1.0, clamp(s.base_color.a, 0.0, 1.0), mode > 1.5);
    return vec4<f32>(sc_encode(color), alpha);
}
"#;

/// The surface function a material without a custom shader uses: the material as it is.
pub const DEFAULT_SURFACE_WGSL: &str = r#"
fn surface(input: SurfaceInput, base: Surface) -> Surface {
    return base;
}
"#;

/// The surface drawn in place of a custom shader that failed its checks: flat magenta, so the
/// fault shows in the game instead of the object vanishing.
pub const ERROR_SURFACE_WGSL: &str = r#"
fn surface(input: SurfaceInput, base: Surface) -> Surface {
    var s = base;
    s.base_color = vec4<f32>(1.0, 0.0, 1.0, 1.0);
    s.metallic = 0.0;
    s.roughness = 1.0;
    s.emissive = vec3<f32>(0.5, 0.0, 0.5);
    return s;
}
"#;

/// The sky: one triangle over the camera's viewport, behind everything (depth 0 with reversed
/// depth), a gradient with a sun disc, or the camera's flat clear colour.
pub const SKY_WGSL: &str = r#"
struct ScSkyVaryings {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn sc_sky_vs(@builtin(vertex_index) index: u32) -> ScSkyVaryings {
    let x = f32(i32(index & 1u) * 4 - 1);
    let y = f32(i32(index >> 1u) * 4 - 1);
    var out: ScSkyVaryings;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.ndc = vec2<f32>(x, y);
    return out;
}

@fragment
fn sc_sky_fs(in: ScSkyVaryings) -> @location(0) vec4<f32> {
    if (sc_frame.sky_zenith.w < 0.5) {
        return vec4<f32>(sc_encode(sc_frame.sky_zenith.rgb), 1.0);
    }
    let far = sc_frame.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let near = sc_frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let ray = far.xyz / far.w - near.xyz / near.w;
    let direction = select(vec3<f32>(0.0, 0.0, 1.0), normalize(ray), dot(ray, ray) > 1e-20);
    var color = sc_sky_color(direction);
    if (sc_frame.sky_horizon.w > 0.0) {
        let cos_sun = dot(direction, sc_frame.sun_direction.xyz);
        let disc = smoothstep(sc_frame.sky_horizon.w - 0.0005, sc_frame.sky_horizon.w + 0.0005, cos_sun);
        color = mix(color, sc_frame.sun_color.rgb, disc);
    }
    return vec4<f32>(sc_encode(color), 1.0);
}
"#;

/// The directional shadow map's depth-only pass.
pub const SHADOW_WGSL: &str = r#"
struct ScShadowFrame {
    light_view_proj: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> sc_shadow_frame: ScShadowFrame;

struct ScShadowVertex {
    @location(0) position: vec3<f32>,
    @location(3) model0: vec4<f32>,
    @location(4) model1: vec4<f32>,
    @location(5) model2: vec4<f32>,
    @location(6) model3: vec4<f32>,
}

@vertex
fn sc_shadow_vs(v: ScShadowVertex) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(v.model0, v.model1, v.model2, v.model3);
    return sc_shadow_frame.light_view_proj * (model * vec4<f32>(v.position, 1.0));
}
"#;

/// The custom-shader contract, as documentation a host can show next to a WGSL editor.
pub const CUSTOM_SHADER_CONTRACT: &str = r#"// Define this function (and any helpers, constants and structs it needs):
//
//   fn surface(input: SurfaceInput, base: Surface) -> Surface
//
// `base` is the material as authored: base colour (times its texture and the instance tint),
// metallic, roughness, emission and the normal (after the normal map). Return the surface to
// light. The renderer provides:
//
//   struct SurfaceInput {
//       world_position: vec3<f32>,  // metres
//       normal: vec3<f32>,          // unit, world space
//       uv: vec2<f32>,              // after the material's UV scale and offset
//       view_direction: vec3<f32>,  // unit, from the point toward the camera
//       time: f32,                  // seconds of game time
//       params: array<vec4<f32>, 4>,// the material's sixteen custom numbers
//   }
//   struct Surface {
//       base_color: vec4<f32>,      // linear RGBA (alpha used by masked and blended materials)
//       metallic: f32,
//       roughness: f32,
//       emissive: vec3<f32>,        // linear, added after lighting
//       normal: vec3<f32>,          // world space; need not be unit
//   }
//   fn sample_base_color(uv: vec2<f32>) -> vec4<f32>  // the base colour texture (uniform control flow)
//
// Not allowed: resource bindings, entry points, `override` constants, and names beginning with
// `sc_` or `Sc`, or redefining `Surface`, `SurfaceInput` or `sample_base_color`.
"#;

/// Which surface function a pipeline was built with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShaderKey {
    Default,
    Error,
    /// A custom function, by a hash of its source.
    Custom(u64),
}

/// The full WGSL of a mesh pipeline with `surface` as its surface function.
pub fn main_module(surface: &str) -> String {
    let mut s = String::with_capacity(COMMON_WGSL.len() + MAIN_WGSL.len() + surface.len() + 2);
    s.push_str(COMMON_WGSL);
    s.push_str(MAIN_WGSL);
    s.push('\n');
    s.push_str(surface);
    s
}

/// The full WGSL of the sky pipeline.
pub fn sky_module() -> String {
    let mut s = String::from(COMMON_WGSL);
    s.push_str(SKY_WGSL);
    s
}

/// A stable hash of a custom source (FNV-1a), to key its shader module and pipelines.
pub fn source_hash(source: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Parses and validates WGSL with naga, as wgpu would, returning the module or a readable error.
pub fn validate(source: &str) -> Result<naga::Module, String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty());
    validator.validate(&module).map_err(|e| e.emit_to_string(source))?;
    Ok(module)
}

/// Checks a custom surface function before any GPU work: its size, that the joined module parses
/// and validates, and that it adds no bindings, entry points or overrides of its own (they would
/// not match the renderer's pipeline layout, which wgpu treats as a fatal error).
pub fn check_custom(source: &str) -> Result<String, RenderError> {
    if source.len() > MAX_CUSTOM_WGSL {
        return Err(RenderError::Shader(format!("the custom shader is {} bytes, more than {MAX_CUSTOM_WGSL}", source.len())));
    }
    if source.contains('\0') {
        return Err(RenderError::Shader("the custom shader holds a NUL character".into()));
    }
    let full = main_module(source);
    let module = validate(&full).map_err(RenderError::Shader)?;
    let builtin = validate(&main_module(DEFAULT_SURFACE_WGSL)).map_err(RenderError::Shader)?;
    if module.global_variables.len() != builtin.global_variables.len() {
        return Err(RenderError::Shader("a custom shader may not declare resources or module-scope variables (`var`)".into()));
    }
    if module.entry_points.len() != builtin.entry_points.len() {
        return Err(RenderError::Shader("a custom shader may not declare entry points (`@vertex`, `@fragment`, `@compute`)".into()));
    }
    if !module.overrides.is_empty() {
        return Err(RenderError::Shader("a custom shader may not declare `override` constants".into()));
    }
    let reserved =
        module.functions.iter().filter_map(|(_, f)| f.name.as_deref()).chain(module.types.iter().filter_map(|(_, t)| t.name.as_deref())).any(
            |name| {
                let builtin_has = builtin.functions.iter().any(|(_, f)| f.name.as_deref() == Some(name))
                    || builtin.types.iter().any(|(_, t)| t.name.as_deref() == Some(name));
                (name.starts_with("sc_") || name.starts_with("Sc")) && !builtin_has
            },
        );
    if reserved {
        return Err(RenderError::Shader("names beginning with `sc_` or `Sc` are the renderer's".into()));
    }
    Ok(full)
}
