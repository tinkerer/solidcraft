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
    // x: 1 with an environment map, y: its intensity, z: the specular cube's last mip,
    // w: 1 when the cube holds RGBM (no float render targets)
    env: vec4<f32>,
    // x, y: cosine and sine of the environment's rotation about +Z; z: 1 to draw it as the sky;
    // w: the sky's blur, as a mip of the specular cube
    env_rotation: vec4<f32>,
    // diffuse irradiance ÷ π as nine spherical-harmonic coefficients (rgb)
    env_sh: array<vec4<f32>, 9>,
    // x: 1 to write linear HDR (tone mapped later); y: 1 when the scene copy is bound (glass);
    // z: the scene copy's last mip
    post: vec4<f32>,
    // the camera's viewport in 0..1 of the target: x, y, width, height
    viewport: vec4<f32>,
    lights: array<ScLight, 16>,
}

@group(0) @binding(0) var<uniform> sc_frame: ScFrame;
@group(0) @binding(1) var sc_shadow_map: texture_depth_2d;
@group(0) @binding(2) var sc_shadow_sampler: sampler_comparison;
@group(0) @binding(3) var sc_env_cube: texture_cube<f32>;
@group(0) @binding(4) var sc_brdf_lut: texture_2d<f32>;
@group(0) @binding(5) var sc_scene_copy: texture_2d<f32>;
@group(0) @binding(6) var sc_linear_sampler: sampler;

// A world direction in the environment map's frame (the map turned by its rotation about +Z).
fn sc_env_direction(d: vec3<f32>) -> vec3<f32> {
    let c = sc_frame.env_rotation.x;
    let s = sc_frame.env_rotation.y;
    return vec3<f32>(c * d.x + s * d.y, -s * d.x + c * d.y, d.z);
}

// The prefiltered environment along `d` at a mip (0 sharp), times its intensity.
fn sc_env_sample(d: vec3<f32>, lod: f32) -> vec3<f32> {
    let t = textureSampleLevel(sc_env_cube, sc_linear_sampler, sc_env_direction(d), lod);
    var rgb = t.rgb;
    if (sc_frame.env.w > 0.5) {
        rgb = t.rgb * t.a * 16.0;
    }
    return rgb * sc_frame.env.y;
}

// Diffuse irradiance ÷ π from the environment at a unit normal, times its intensity.
fn sc_env_irradiance(normal: vec3<f32>) -> vec3<f32> {
    let d = sc_env_direction(normal);
    let sh = sc_frame.env_sh;
    var e = sh[0].rgb * 0.282095;
    e += sh[1].rgb * (0.488603 * d.y) + sh[2].rgb * (0.488603 * d.z) + sh[3].rgb * (0.488603 * d.x);
    e += sh[4].rgb * (1.092548 * d.x * d.y) + sh[5].rgb * (1.092548 * d.y * d.z);
    e += sh[6].rgb * (0.315392 * (3.0 * d.z * d.z - 1.0)) + sh[7].rgb * (1.092548 * d.x * d.z);
    e += sh[8].rgb * (0.546274 * (d.x * d.x - d.y * d.y));
    return max(e, vec3<f32>(0.0)) * sc_frame.env.y;
}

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

// The linear value that tone maps to `color` (so the sky and fog look the same when the frame is
// tone mapped after a post pass).
fn sc_untonemap(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(0.999));
    if (sc_frame.ambient_ground.w > 0.5) {
        return -log(vec3<f32>(1.0) - c) / 1.5;
    }
    return c;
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
    // x: transmission 0..1, y: index of refraction, z: thickness (m), w: 1 for thin walls
    transmission: vec4<f32>,
    // rgb: the colour white light takes after `w` metres inside (w 0: no absorption)
    attenuation: vec4<f32>,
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

fn sc_shade(s: Surface, p: vec3<f32>, v: vec3<f32>, transmission: f32, f0_dielectric: f32) -> vec3<f32> {
    let n = select(vec3<f32>(0.0, 0.0, 1.0), normalize(s.normal), dot(s.normal, s.normal) > 1e-12);
    let albedo = max(s.base_color.rgb, vec3<f32>(0.0));
    let metallic = clamp(s.metallic, 0.0, 1.0);
    let rough = clamp(s.roughness, 0.045, 1.0);
    let a = rough * rough;
    let a2 = a * a;
    let f0 = mix(vec3<f32>(f0_dielectric), albedo, metallic);
    let diffuse = albedo * (1.0 - metallic) * (1.0 - transmission);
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
    if (sc_frame.env.x > 0.5) {
        // Image-based: SH9 irradiance, and the prefiltered cube with the split-sum BRDF table.
        let prefiltered = sc_env_sample(reflect(-v, n), rough * sc_frame.env.z);
        let ab = textureSampleLevel(sc_brdf_lut, sc_linear_sampler, vec2<f32>(n_dot_v, rough), 0.0).rg;
        color += diffuse * sc_env_irradiance(n) + prefiltered * (f0 * ab.x + vec3<f32>(ab.y));
        return color;
    }
    let ambient_n = sc_hemisphere(n);
    let ambient_r = sc_hemisphere(reflect(-v, n));
    let fresnel_ambient = f0 + (max(vec3<f32>(1.0 - rough), f0) - f0) * pow(1.0 - n_dot_v, 5.0);
    color += diffuse * ambient_n + fresnel_ambient * mix(ambient_n, ambient_r, 1.0 - rough);
    return color;
}

// What is seen through a transmissive surface: the scene copy where the refracted ray leaves
// the surface `thickness` metres in, blurred by roughness (a higher mip).
fn sc_refracted(p: vec3<f32>, n: vec3<f32>, v: vec3<f32>, ior: f32, thickness: f32, thin: f32, roughness: f32) -> vec3<f32> {
    var exit = p - v * thickness;
    if (thin < 0.5) {
        let t = refract(-v, n, 1.0 / ior);
        if (dot(t, t) > 1e-8) {
            exit = p + normalize(t) * thickness;
        }
    }
    let clip = sc_frame.view_proj * vec4<f32>(exit, 1.0);
    let ndc = clip.xy / max(clip.w, 1e-5);
    let local = clamp(vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let uv = sc_frame.viewport.xy + local * sc_frame.viewport.zw;
    let lod = clamp(roughness, 0.0, 1.0) * sc_frame.post.z;
    return textureSampleLevel(sc_scene_copy, sc_linear_sampler, uv, lod).rgb;
}

fn sc_fog(color: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if (sc_frame.fog.w <= 0.0) {
        return color;
    }
    let amount = 1.0 - exp(-sc_frame.fog.w * length(p - sc_frame.camera_position.xyz));
    return mix(color, sc_frame.fog.rgb, clamp(amount, 0.0, 1.0));
}

// Fog before tone mapping (the HDR path): toward the colour that tone maps to the fog colour.
fn sc_fog_linear(color: vec3<f32>, p: vec3<f32>) -> vec3<f32> {
    if (sc_frame.fog.w <= 0.0) {
        return color;
    }
    let amount = 1.0 - exp(-sc_frame.fog.w * length(p - sc_frame.camera_position.xyz));
    return mix(color, sc_untonemap(sc_frame.fog.rgb), clamp(amount, 0.0, 1.0));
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
    var alpha = select(1.0, clamp(s.base_color.a, 0.0, 1.0), mode > 1.5);
    if (sc_material.flags.x < 0.5) {
        let transmission = clamp(sc_material.transmission.x, 0.0, 1.0);
        let ior = clamp(sc_material.transmission.y, 1.0, 3.0);
        let f0_ior = pow((ior - 1.0) / (ior + 1.0), 2.0);
        color = sc_shade(s, in.world_position, input.view_direction, transmission, select(0.04, f0_ior, transmission > 0.0));
        if (transmission > 0.0) {
            let tn = select(n, normalize(s.normal), dot(s.normal, s.normal) > 1e-12);
            let n_dot_v = max(dot(tn, input.view_direction), 1e-4);
            let fresnel = f0_ior + (1.0 - f0_ior) * pow(1.0 - n_dot_v, 5.0);
            let thickness = clamp(sc_material.transmission.z, 0.0, 10.0);
            var absorbed = vec3<f32>(1.0);
            if (sc_material.attenuation.w > 0.0) {
                absorbed = pow(clamp(sc_material.attenuation.rgb, vec3<f32>(1e-4), vec3<f32>(1.0)), vec3<f32>(thickness / sc_material.attenuation.w));
            }
            let through = transmission * (1.0 - fresnel) * max(s.base_color.rgb, vec3<f32>(0.0)) * absorbed;
            if (sc_frame.post.y > 0.5) {
                color += through * sc_refracted(in.world_position, tn, input.view_direction, ior, thickness, sc_material.transmission.w, s.roughness);
                alpha = 1.0;
            } else {
                // No scene copy: blended over what is behind (the pipeline blends).
                alpha = 1.0 - clamp(dot(through, vec3<f32>(1.0 / 3.0)), 0.0, 0.95);
                color = color / alpha;
            }
        }
    }
    if (sc_frame.post.x > 0.5) {
        return vec4<f32>(sc_fog_linear(color + s.emissive, in.world_position), alpha);
    }
    color = sc_fog(sc_tonemap(color + s.emissive), in.world_position);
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

// A display colour (the gradient sky, a clear colour) as the pass writes it.
fn sc_sky_out(color: vec3<f32>) -> vec4<f32> {
    if (sc_frame.post.x > 0.5) {
        return vec4<f32>(sc_untonemap(color), 1.0);
    }
    return vec4<f32>(sc_encode(color), 1.0);
}

@fragment
fn sc_sky_fs(in: ScSkyVaryings) -> @location(0) vec4<f32> {
    let env_sky = sc_frame.env.x > 0.5 && sc_frame.env_rotation.z > 0.5;
    if (sc_frame.sky_zenith.w < 0.5 && !env_sky) {
        return sc_sky_out(sc_frame.sky_zenith.rgb);
    }
    let far = sc_frame.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let near = sc_frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let ray = far.xyz / far.w - near.xyz / near.w;
    let direction = select(vec3<f32>(0.0, 0.0, 1.0), normalize(ray), dot(ray, ray) > 1e-20);
    if (env_sky) {
        // The environment map itself: radiance, tone mapped like the scene.
        let radiance = sc_env_sample(direction, sc_frame.env_rotation.w);
        if (sc_frame.post.x > 0.5) {
            return vec4<f32>(radiance, 1.0);
        }
        return vec4<f32>(sc_encode(sc_tonemap(radiance)), 1.0);
    }
    var color = sc_sky_color(direction);
    if (sc_frame.sky_horizon.w > 0.0) {
        let cos_sun = dot(direction, sc_frame.sun_direction.xyz);
        let disc = smoothstep(sc_frame.sky_horizon.w - 0.0005, sc_frame.sky_horizon.w + 0.0005, cos_sun);
        color = mix(color, sc_frame.sun_color.rgb, disc);
    }
    return sc_sky_out(color);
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

/// A triangle over the whole target with top-left-origin UVs, for the render-pass-only
/// precompute and post passes (WebGL2 has no compute shaders).
pub const FULLSCREEN_WGSL: &str = r#"
struct ScFullscreen {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn sc_fullscreen_vs(@builtin(vertex_index) index: u32) -> ScFullscreen {
    let x = f32(i32(index & 1u) * 4 - 1);
    let y = f32(i32(index >> 1u) * 4 - 1);
    var out: ScFullscreen;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}
"#;

/// The environment prefilter: one cube face and mip per pass, GGX importance sampling of the
/// equirectangular source with its mips picked by each sample's solid angle.
pub const PREFILTER_WGSL: &str = r#"
const SC_PI: f32 = 3.14159265;

struct ScPrefilter {
    // x: cube face 0..5 (+X, −X, +Y, −Y, +Z, −Z), y: roughness, z: samples, w: a source texel's solid angle
    face: vec4<f32>,
    // x: 1 to write RGBM, y: the source's last mip
    info: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sc_prefilter: ScPrefilter;
@group(0) @binding(1) var sc_source: texture_2d<f32>;
@group(0) @binding(2) var sc_source_sampler: sampler;

// The direction cube sampling maps to `uv` of a face (texel rows top to bottom).
fn sc_face_direction(face: i32, uv: vec2<f32>) -> vec3<f32> {
    let a = uv.x * 2.0 - 1.0;
    let b = uv.y * 2.0 - 1.0;
    var d = vec3<f32>(-a, -b, -1.0);
    switch face {
        case 0: { d = vec3<f32>(1.0, -b, -a); }
        case 1: { d = vec3<f32>(-1.0, -b, a); }
        case 2: { d = vec3<f32>(a, 1.0, b); }
        case 3: { d = vec3<f32>(a, -1.0, -b); }
        case 4: { d = vec3<f32>(a, -b, 1.0); }
        default: {}
    }
    return d;
}

// The equirectangular UV of a unit direction (+Z up; u with the azimuth from −X).
fn sc_equirect_uv(d: vec3<f32>) -> vec2<f32> {
    let phi = atan2(d.y, d.x);
    let theta = acos(clamp(d.z, -1.0, 1.0));
    return vec2<f32>(phi / (2.0 * SC_PI) + 0.5, theta / SC_PI);
}

fn sc_radical_inverse(i: u32) -> f32 {
    var b = (i << 16u) | (i >> 16u);
    b = ((b & 0x55555555u) << 1u) | ((b & 0xAAAAAAAAu) >> 1u);
    b = ((b & 0x33333333u) << 2u) | ((b & 0xCCCCCCCCu) >> 2u);
    b = ((b & 0x0F0F0F0Fu) << 4u) | ((b & 0xF0F0F0F0u) >> 4u);
    b = ((b & 0x00FF00FFu) << 8u) | ((b & 0xFF00FF00u) >> 8u);
    return f32(b) * 2.3283064e-10;
}

fn sc_rgbm(c: vec3<f32>) -> vec4<f32> {
    let m = clamp(max(max(c.r, c.g), max(c.b, 1e-6)) / 16.0, 0.0, 1.0);
    let q = max(ceil(m * 255.0) / 255.0, 1.0 / 255.0);
    return vec4<f32>(clamp(c / (q * 16.0), vec3<f32>(0.0), vec3<f32>(1.0)), q);
}

@fragment
fn sc_prefilter_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    let n = normalize(sc_face_direction(i32(sc_prefilter.face.x + 0.5), in.uv));
    let rough = sc_prefilter.face.y;
    var color = vec3<f32>(0.0);
    if (rough < 0.001) {
        color = textureSampleLevel(sc_source, sc_source_sampler, sc_equirect_uv(n), 0.0).rgb;
    } else {
        let a = rough * rough;
        let a2 = a * a;
        let up = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.999);
        let tx = normalize(cross(up, n));
        let ty = cross(n, tx);
        let count = u32(max(sc_prefilter.face.z, 1.0));
        var weight = 0.0;
        for (var i = 0u; i < count; i++) {
            let e1 = f32(i) / f32(count);
            let e2 = sc_radical_inverse(i);
            let phi = 2.0 * SC_PI * e1;
            let cos_t = sqrt(max((1.0 - e2) / (1.0 + (a2 - 1.0) * e2), 0.0));
            let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
            let h = tx * (sin_t * cos(phi)) + ty * (sin_t * sin(phi)) + n * cos_t;
            let l = 2.0 * dot(n, h) * h - n;
            let n_dot_l = dot(n, l);
            if (n_dot_l > 0.0) {
                let n_dot_h = max(dot(n, h), 0.0);
                let dd = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
                let pdf = a2 / (SC_PI * dd * dd) * 0.25;
                let solid_angle = 1.0 / (f32(count) * pdf + 1e-4);
                let lod = clamp(0.5 * log2(solid_angle / sc_prefilter.face.w) + 1.0, 0.0, sc_prefilter.info.y);
                color += textureSampleLevel(sc_source, sc_source_sampler, sc_equirect_uv(l), lod).rgb * n_dot_l;
                weight += n_dot_l;
            }
        }
        color = color / max(weight, 1e-4);
    }
    if (sc_prefilter.info.x > 0.5) {
        return sc_rgbm(color);
    }
    return vec4<f32>(color, 1.0);
}
"#;

/// Post passes on linear HDR: the scene copy and its mips (glass), bloom (a threshold with a
/// soft knee, a 13-tap downsample chain, a tent-filtered upsample chain added back up),
/// the composite (bloom, tone mapping, sRGB), and FXAA on the display image.
pub const POST_WGSL: &str = r#"
struct ScPost {
    // xy: the source's texel size; z: 1 on the first bloom step (threshold); w: the tent's radius
    a: vec4<f32>,
    // bloom: x threshold, y knee. composite: x bloom intensity, y tone mapping (1 exponential),
    // z 1 to encode sRGB. fxaa: z 1 to decode to linear (an sRGB target encodes again)
    b: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sc_post: ScPost;
@group(0) @binding(1) var sc_post_source: texture_2d<f32>;
@group(0) @binding(2) var sc_post_sampler: sampler;
@group(0) @binding(3) var sc_post_bloom: texture_2d<f32>;

fn sc_tap(uv: vec2<f32>, dx: f32, dy: f32) -> vec3<f32> {
    return textureSampleLevel(sc_post_source, sc_post_sampler, uv + vec2<f32>(dx, dy) * sc_post.a.xy, 0.0).rgb;
}

@fragment
fn sc_copy_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(sc_post_source, sc_post_sampler, in.uv, 0.0).rgb, 1.0);
}

@fragment
fn sc_bloom_down_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let a = sc_tap(uv, -2.0, -2.0);
    let b = sc_tap(uv, 0.0, -2.0);
    let c = sc_tap(uv, 2.0, -2.0);
    let d = sc_tap(uv, -1.0, -1.0);
    let e = sc_tap(uv, 1.0, -1.0);
    let f = sc_tap(uv, -2.0, 0.0);
    let g = sc_tap(uv, 0.0, 0.0);
    let h = sc_tap(uv, 2.0, 0.0);
    let i = sc_tap(uv, -1.0, 1.0);
    let j = sc_tap(uv, 1.0, 1.0);
    let k = sc_tap(uv, -2.0, 2.0);
    let l = sc_tap(uv, 0.0, 2.0);
    let m = sc_tap(uv, 2.0, 2.0);
    var color = (d + e + i + j) * 0.125;
    color += (a + b + f + g) * 0.03125 + (b + c + g + h) * 0.03125;
    color += (f + g + k + l) * 0.03125 + (g + h + l + m) * 0.03125;
    color = min(max(color, vec3<f32>(0.0)), vec3<f32>(60000.0));
    if (sc_post.a.z > 0.5) {
        // Threshold with a soft knee: full above threshold + knee, a quadratic ramp below.
        let bright = max(color.r, max(color.g, color.b));
        let knee = max(sc_post.b.y, 1e-4);
        var soft = clamp(bright - sc_post.b.x + knee, 0.0, 2.0 * knee);
        soft = soft * soft / (4.0 * knee);
        color = color * (max(soft, bright - sc_post.b.x) / max(bright, 1e-4));
    }
    return vec4<f32>(color, 1.0);
}

@fragment
fn sc_bloom_up_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    let r = sc_post.a.w;
    let uv = in.uv;
    var color = sc_tap(uv, 0.0, 0.0) * 4.0;
    color += (sc_tap(uv, -r, 0.0) + sc_tap(uv, r, 0.0) + sc_tap(uv, 0.0, -r) + sc_tap(uv, 0.0, r)) * 2.0;
    color += sc_tap(uv, -r, -r) + sc_tap(uv, r, -r) + sc_tap(uv, -r, r) + sc_tap(uv, r, r);
    return vec4<f32>(color / 16.0, 1.0);
}

fn sc_post_encode(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, c <= vec3<f32>(0.0031308));
}

fn sc_post_decode(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn sc_composite_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    let hdr = textureSampleLevel(sc_post_source, sc_post_sampler, in.uv, 0.0).rgb;
    let bloom = textureSampleLevel(sc_post_bloom, sc_post_sampler, in.uv, 0.0).rgb;
    var c = max(hdr + bloom * sc_post.b.x, vec3<f32>(0.0));
    if (sc_post.b.y > 0.5) {
        c = vec3<f32>(1.0) - exp(-c * 1.5);
    } else {
        c = min(c, vec3<f32>(1.0));
    }
    if (sc_post.b.z > 0.5) {
        c = sc_post_encode(c);
    }
    return vec4<f32>(c, 1.0);
}

fn sc_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// Fast approximate anti-aliasing on the display (sRGB-encoded) image: where the local contrast
// is high, blend along the edge's direction.
@fragment
fn sc_fxaa_fs(in: ScFullscreen) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let t = sc_post.a.xy;
    let centre = sc_tap(uv, 0.0, 0.0);
    let nw = sc_luma(sc_tap(uv, -1.0, -1.0));
    let ne = sc_luma(sc_tap(uv, 1.0, -1.0));
    let sw = sc_luma(sc_tap(uv, -1.0, 1.0));
    let se = sc_luma(sc_tap(uv, 1.0, 1.0));
    let m = sc_luma(centre);
    let lo = min(m, min(min(nw, ne), min(sw, se)));
    let hi = max(m, max(max(nw, ne), max(sw, se)));
    var out = centre;
    if (hi - lo >= max(0.0312, hi * 0.125)) {
        // Along the edge: perpendicular to the luma gradient.
        var dir = vec2<f32>((nw + ne) - (sw + se), (ne + se) - (nw + sw));
        let reduce = max((nw + ne + sw + se) * 0.03125, 1.0 / 128.0);
        let scale = 1.0 / (min(abs(dir.x), abs(dir.y)) + reduce);
        dir = clamp(dir * scale, vec2<f32>(-8.0), vec2<f32>(8.0)) * t;
        let a = 0.5 * (sc_tap(uv - dir / 6.0, 0.0, 0.0) + sc_tap(uv + dir / 6.0, 0.0, 0.0));
        let b = a * 0.5 + 0.25 * (sc_tap(uv - dir * 0.5, 0.0, 0.0) + sc_tap(uv + dir * 0.5, 0.0, 0.0));
        let lb = sc_luma(b);
        out = select(b, a, lb < lo || lb > hi);
    }
    if (sc_post.b.z > 0.5) {
        out = sc_post_decode(out);
    }
    return vec4<f32>(out, 1.0);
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

/// The full WGSL of the environment prefilter pipeline.
pub fn prefilter_module() -> String {
    let mut s = String::from(FULLSCREEN_WGSL);
    s.push_str(PREFILTER_WGSL);
    s
}

/// The full WGSL of the post pipelines (copy, bloom, composite, FXAA).
pub fn post_module() -> String {
    let mut s = String::from(FULLSCREEN_WGSL);
    s.push_str(POST_WGSL);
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
