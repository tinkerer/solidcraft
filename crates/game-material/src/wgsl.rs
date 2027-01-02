//! The fixed WGSL interface between materials and the game renderer, and naga checks.
//!
//! # The interface
//!
//! Every material, whatever it was written as (a PBR surface, a shader graph or hand-written
//! WGSL), compiles to one WGSL function:
//!
//! ```wgsl
//! fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut
//! ```
//!
//! with the structs in [`SURFACE_INTERFACE`]. The renderer builds a fragment shader from
//! `SURFACE_INTERFACE`, then [`crate::CompiledMaterial::wgsl`], then its own lighting code, and
//! calls `sc_material` once per fragment in uniform control flow (the function may sample
//! textures and take derivatives). It binds the material's textures in bind group
//! [`MATERIAL_GROUP`]: texture slot `i` at binding `2i` (`texture_2d<f32>`) and its sampler at
//! `2i + 1`, as listed in [`crate::CompiledMaterial::textures`]. Names starting `scm_` and
//! `sc_` belong to materials; the renderer must not declare any.
//!
//! Inputs are in world space: `normal` is unit length and faces the viewer (the renderer flips
//! it for back faces of double-sided materials), `view_dir` points from the surface to the
//! eye. `uv` is the mesh's first UV set, `color` the vertex colour (white when the mesh has
//! none), `time` seconds since play started. Outputs are linear: `base_color` RGB with `alpha`
//! coverage, `normal` a unit world-space normal (return `input.normal` for none), `emission`
//! linear RGB radiance added after lighting, `occlusion` 0..1 ambient occlusion.
use naga::valid::{Capabilities, ValidationFlags, Validator};

use crate::{MaterialError, Result, WgslLocation};

/// The bind group the renderer puts a material's textures in.
pub const MATERIAL_GROUP: u32 = 2;
/// The most textures one material may bind (WebGL2 allows 16 texture units in a fragment
/// shader; the renderer keeps the rest for shadows and the environment).
pub const MAX_TEXTURES: usize = 8;
/// The longest hand-written WGSL material.
pub const MAX_CUSTOM_WGSL: usize = 64 * 1024;

/// The binding of texture slot `slot` in [`MATERIAL_GROUP`].
pub const fn texture_binding(slot: u32) -> u32 {
    slot * 2
}

/// The binding of slot `slot`'s sampler in [`MATERIAL_GROUP`].
pub const fn sampler_binding(slot: u32) -> u32 {
    slot * 2 + 1
}

/// The structs every material and the renderer share. Versioned by [`INTERFACE_VERSION`].
pub const SURFACE_INTERFACE: &str = "\
struct ScSurfaceIn {
    world_position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    view_dir: vec3<f32>,
    color: vec4<f32>,
    time: f32,
}

struct ScSurfaceOut {
    base_color: vec3<f32>,
    alpha: f32,
    metallic: f32,
    roughness: f32,
    normal: vec3<f32>,
    emission: vec3<f32>,
    occlusion: f32,
    clearcoat: f32,
    clearcoat_roughness: f32,
}
";

/// Bumped when [`SURFACE_INTERFACE`] changes shape.
pub const INTERFACE_VERSION: u32 = 1;

/// Helper functions every compiled material carries (and hand-written WGSL may call): hashing,
/// value noise, a checker, UV transforms, normal-map perturbation without tangents, Fresnel.
pub const HELPERS: &str = "\
fn scm_hash2(p: vec2<f32>) -> f32 {
    let q = vec2<u32>(vec2<i32>(floor(p)));
    var h = (q.x * 0x9e3779b1u) ^ (q.y * 0x85ebca77u);
    h = h ^ (h >> 15u);
    h = h * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    h = h * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h >> 8u) / 16777216.0;
}

fn scm_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let s = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = scm_hash2(i);
    let b = scm_hash2(i + vec2<f32>(1.0, 0.0));
    let c = scm_hash2(i + vec2<f32>(0.0, 1.0));
    let d = scm_hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn scm_fbm(p: vec2<f32>) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    for (var i = 0; i < 4; i = i + 1) {
        sum = sum + amp * scm_value_noise(q);
        q = q * 2.0;
        amp = amp * 0.5;
    }
    return sum / 0.9375;
}

fn scm_checker(uv: vec2<f32>, scale: f32) -> f32 {
    let c = floor(uv * scale);
    return fract((c.x + c.y) * 0.5) * 2.0;
}

fn scm_uv_transform(uv: vec2<f32>, scale: vec2<f32>, offset: vec2<f32>, rotation: f32) -> vec2<f32> {
    let s = uv * scale;
    let c = cos(rotation);
    let n = sin(rotation);
    return vec2<f32>(c * s.x - n * s.y, n * s.x + c * s.y) + offset;
}

fn scm_perturb_normal(n: vec3<f32>, p: vec3<f32>, uv: vec2<f32>, encoded: vec3<f32>, strength: f32) -> vec3<f32> {
    let tn = encoded * 2.0 - vec3<f32>(1.0);
    let dp1 = dpdx(p);
    let dp2 = dpdy(p);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let m = max(dot(t, t), dot(b, b));
    let inv = inverseSqrt(max(m, 1e-20));
    let bent = normalize(t * (inv * tn.x * strength) + b * (inv * tn.y * strength) + n * tn.z);
    return select(n, bent, m > 1e-20);
}

fn scm_fresnel(n: vec3<f32>, v: vec3<f32>, power: f32) -> f32 {
    return pow(1.0 - clamp(dot(n, v), 0.0, 1.0), power);
}
";

/// A fragment entry point that calls `sc_material`, so a material can be validated as a
/// complete module (derivatives and texture sampling are only valid from a fragment shader).
const CHECK_ENTRY: &str = "
@fragment
fn scm_check_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    var i: ScSurfaceIn;
    i.world_position = frag.xyz;
    i.normal = vec3<f32>(0.0, 0.0, 1.0);
    i.uv = frag.xy;
    i.view_dir = vec3<f32>(0.0, 0.0, 1.0);
    i.color = vec4<f32>(1.0);
    i.time = frag.w;
    let o = sc_material(i);
    let extra = o.metallic + o.roughness + o.occlusion + o.clearcoat + o.clearcoat_roughness;
    return vec4<f32>(o.base_color + o.emission + o.normal * extra, o.alpha);
}
";

/// Lines before the material code in a checked module.
fn lines(s: &str) -> u32 {
    s.bytes().filter(|b| *b == b'\n').count() as u32
}

/// A WGSL problem in the material code: the line (1-based, in the material code) and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslProblem {
    pub message: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

fn chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    let mut depth = 0;
    while let Some(inner) = src {
        if depth > 8 {
            break;
        }
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
        depth += 1;
    }
    s
}

/// Parses and validates material code (what goes after [`SURFACE_INTERFACE`]) as a complete
/// fragment module, with naga. On failure the location is within `material_code`.
pub fn check_material_code(material_code: &str) -> std::result::Result<naga::Module, WgslProblem> {
    let prefix = SURFACE_INTERFACE;
    let source = format!("{prefix}{material_code}\n{CHECK_ENTRY}");
    let offset = lines(prefix);
    let body_lines = lines(material_code) + 1;
    let place = |loc: Option<naga::SourceLocation>| -> (Option<u32>, Option<u32>) {
        match loc {
            Some(l) if l.line_number > offset && l.line_number <= offset + body_lines => (Some(l.line_number - offset), Some(l.line_position)),
            _ => (None, None),
        }
    };
    let module = naga::front::wgsl::parse_str(&source).map_err(|e| {
        let (line, column) = place(e.location(&source));
        let labels: Vec<String> = e.labels().map(|(_, l)| l.to_string()).filter(|l| !l.is_empty()).collect();
        let mut message = e.message().to_string();
        if !labels.is_empty() {
            message.push_str(&format!(" ({})", labels.join("; ")));
        }
        WgslProblem { message, line, column }
    })?;
    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::default());
    validator.validate(&module).map_err(|e| {
        let (line, column) = place(e.location(&source));
        let mut message = chain(e.as_inner());
        let labels: Vec<&str> = e.spans().map(|(_, l)| l.as_str()).filter(|l| !l.is_empty()).collect();
        if !labels.is_empty() {
            message.push_str(&format!(" ({})", labels.join("; ")));
        }
        WgslProblem { message, line, column }
    })?;
    Ok(module)
}

/// Texture and sampler declarations for a material's texture set, in slot order.
pub(crate) fn binding_declarations(names: &[String]) -> String {
    let mut s = String::new();
    for (slot, name) in names.iter().enumerate() {
        let slot = slot as u32;
        s.push_str(&format!(
            "@group({MATERIAL_GROUP}) @binding({}) var scm_t_{name}: texture_2d<f32>;\n@group({MATERIAL_GROUP}) @binding({}) var scm_s_{name}: sampler;\n",
            texture_binding(slot),
            sampler_binding(slot)
        ));
    }
    s
}

/// A texture name: an identifier of lower-case ASCII letters, digits and `_`, starting with a
/// letter, at most 32 bytes. It becomes `scm_t_<name>` and `scm_s_<name>` in WGSL.
pub fn valid_texture_name(name: &str) -> bool {
    let mut chars = name.chars();
    (1..=32).contains(&name.len())
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Builds and checks a hand-written material: `source` must define
/// `fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut` and may call the [`HELPERS`] and use
/// the texture set as `scm_t_<name>` / `scm_s_<name>`. It may not declare entry points or
/// bindings of its own. Returns the material code; errors give lines in `source`.
pub fn compile_custom(source: &str, textures: &[String]) -> Result<String> {
    if source.len() > MAX_CUSTOM_WGSL {
        return Err(MaterialError::TooLarge { what: "custom WGSL", size: source.len(), max: MAX_CUSTOM_WGSL });
    }
    let head = format!("{}{HELPERS}\n// material source\n", binding_declarations(textures));
    let code = format!("{head}{source}\n");
    let head_lines = lines(&head);
    let wgsl_err = |message: String, line: Option<u32>, column: Option<u32>| {
        let line = line.and_then(|l| l.checked_sub(head_lines));
        MaterialError::Wgsl { message, location: WgslLocation { line, column: if line.is_some() { column } else { None }, node: None } }
    };
    let module = check_material_code(&code).map_err(|p| wgsl_err(p.message, p.line, p.column))?;
    let user_entry = module.entry_points.iter().any(|e| e.name != "scm_check_main");
    if user_entry {
        return Err(wgsl_err("a material declares no entry points (the renderer owns them)".into(), None, None));
    }
    for (_, g) in module.global_variables.iter() {
        let ours = g.name.as_deref().is_some_and(|n| textures.iter().any(|t| n == format!("scm_t_{t}") || n == format!("scm_s_{t}")));
        if g.binding.is_some() && !ours {
            return Err(wgsl_err(
                format!("{:?} declares a binding; list textures in the material's texture set instead", g.name.as_deref().unwrap_or("a global")),
                None,
                None,
            ));
        }
    }
    let f = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("sc_material"))
        .map(|(_, f)| f)
        .ok_or_else(|| wgsl_err("no fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut".into(), None, None))?;
    let type_name = |h: naga::Handle<naga::Type>| module.types.get_handle(h).ok().and_then(|t| t.name.clone());
    let args_ok = f.arguments.len() == 1 && f.arguments.first().and_then(|a| type_name(a.ty)).as_deref() == Some("ScSurfaceIn");
    let result_ok = f.result.as_ref().and_then(|r| type_name(r.ty)).as_deref() == Some("ScSurfaceOut");
    if !args_ok || !result_ok {
        return Err(wgsl_err("sc_material must be fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut".into(), None, None));
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "
fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut {
    var o: ScSurfaceOut;
    let c = textureSample(scm_t_base, scm_s_base, input.uv);
    o.base_color = c.rgb * scm_fbm(input.uv * 4.0);
    o.alpha = 1.0;
    o.roughness = 0.5;
    o.normal = input.normal;
    o.occlusion = 1.0;
    return o;
}
";

    #[test]
    fn helpers_and_a_good_material_validate() {
        let code = compile_custom(GOOD, &["base".into()]).unwrap_or_else(|e| panic!("{e}"));
        assert!(code.contains("@group(2) @binding(0) var scm_t_base"));
        assert!(code.contains("@group(2) @binding(1) var scm_s_base"));
    }

    #[test]
    fn errors_point_at_the_authors_line() {
        let src = "fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut {\n    var o: ScSurfaceOut;\n    o.alpha = nope;\n    return o;\n}\n";
        match compile_custom(src, &[]) {
            Err(MaterialError::Wgsl { location, message }) => {
                assert_eq!(location.line, Some(3), "{message}");
                assert!(message.contains("nope"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        // A type error found by validation, not parsing.
        let src = "fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut {\n    var o: ScSurfaceOut;\n    o.alpha = input.uv;\n    return o;\n}\n";
        assert!(matches!(compile_custom(src, &[]), Err(MaterialError::Wgsl { .. })));
    }

    #[test]
    fn hand_written_materials_keep_to_the_interface() {
        // No sc_material.
        assert!(compile_custom("fn other() {}", &[]).is_err());
        // Wrong signature.
        assert!(compile_custom("fn sc_material(x: f32) -> f32 { return x; }", &[]).is_err());
        // Its own entry point.
        let e = format!("{GOOD}\n@fragment fn main() -> @location(0) vec4<f32> {{ return vec4<f32>(1.0); }}");
        assert!(compile_custom(&e, &["base".into()]).is_err());
        // Its own binding.
        let b = format!("{GOOD}\n@group(0) @binding(0) var<uniform> secret: vec4<f32>;");
        assert!(compile_custom(&b, &["base".into()]).is_err());
        // An undeclared texture.
        assert!(compile_custom(GOOD, &[]).is_err());
        // Too long.
        assert!(matches!(compile_custom(&" ".repeat(MAX_CUSTOM_WGSL + 1), &[]), Err(MaterialError::TooLarge { .. })));
        // Garbage never panics.
        for g in ["", "}", "fn", "\u{0}", "@@@", "fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut { loop {} }"] {
            let _ = compile_custom(g, &[]);
        }
    }

    #[test]
    fn texture_names() {
        for ok in ["base", "a", "normal_2", "x234567890123456789012345678901"] {
            assert!(valid_texture_name(ok), "{ok}");
        }
        for bad in ["", "Base", "2x", "_a", "a-b", "a.b", "é", &"a".repeat(33)] {
            assert!(!valid_texture_name(bad), "{bad}");
        }
    }
}
