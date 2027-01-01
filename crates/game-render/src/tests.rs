//! The renderer's tests: maths, meshes, scene building, the WGSL of every built-in pipeline
//! (naga, and the GLSL ES 3.0 WebGL2 compiles), custom-shader checks, and pictures rendered
//! headless on whatever adapter the machine has (lavapipe on CI), under WebGL2's limits.
use std::sync::Arc;

use game_core::{BakedMesh, BakedModel, BakedPart, CadModel, Camera, Component, GameObject, Light, MaterialRef, ObjectId, Scene, Transform};

use crate::math::{self, Mat4};
use crate::shader::{self, ShaderKey};
use crate::*;

fn close(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

// ---------------------------------------------------------------------------------------------
// Maths

#[test]
fn reversed_perspective_maps_near_to_one_and_far_to_zero() {
    let p = math::perspective(1.0, 1.5, 0.1, 100.0);
    let near = math::project(&p, [0.0, 0.0, -0.1]).unwrap_or_default();
    let far = math::project(&p, [0.0, 0.0, -100.0]).unwrap_or_default();
    assert!(close(near[2], 1.0, 1e-5), "{near:?}");
    assert!(close(far[2], 0.0, 1e-5), "{far:?}");
    let o = math::orthographic(2.0, 1.0, 1.0, 11.0);
    let n = math::project(&o, [2.0, 2.0, -1.0]).unwrap_or_default();
    let f = math::project(&o, [0.0, 0.0, -11.0]).unwrap_or_default();
    assert!(close(n[0], 1.0, 1e-5) && close(n[1], 1.0, 1e-5) && close(n[2], 1.0, 1e-5), "{n:?}");
    assert!(close(f[2], 0.0, 1e-5), "{f:?}");
}

#[test]
fn look_at_points_minus_z_at_the_target_and_inverts() {
    let m = math::look_at([3.0, -4.0, 2.0], [0.0, 0.0, 0.5], [0.0, 0.0, 1.0]);
    let forward = math::scale3(math::column3(&m, 2), -1.0);
    let want = math::unit3(math::sub3([0.0, 0.0, 0.5], [3.0, -4.0, 2.0]), [0.0; 3]);
    assert!(math::dot3(forward, want) > 0.9999);
    // Up on screen has a positive world Z.
    assert!(math::column3(&m, 1)[2] > 0.0);
    let inv = math::invert(&m).unwrap_or(math::IDENTITY);
    let id = math::mul(&m, &inv);
    for (i, v) in id.iter().enumerate() {
        assert!(close(*v, math::IDENTITY[i], 1e-5), "{id:?}");
    }
    // Straight down still works (up is parallel to the view).
    let down = math::look_at([0.0, 0.0, 5.0], [0.0; 3], [0.0, 0.0, 1.0]);
    assert!(down.iter().all(|v| v.is_finite()));
    assert!(math::invert(&[0.0; 16]).is_none());
}

#[test]
fn normals_stay_perpendicular_under_non_uniform_scale() {
    let m = Transform { scale: [4.0, 1.0, 1.0], ..Transform::from_axis_angle([0.0, 0.0, 1.0], 0.3) }.to_matrix();
    let nm = math::normal_matrix(&m);
    // A surface along the diagonal of XY in the mesh, with its normal.
    let tangent = math::transform_vector(&m, [1.0, -1.0, 0.0]);
    let n = [0.707f32, 0.707, 0.0];
    let carried = [0, 1, 2].map(|r| nm[0][r] * n[0] + nm[1][r] * n[1] + nm[2][r] * n[2]);
    assert!(math::dot3(tangent, carried).abs() < 1e-4);
    assert_eq!(math::normal_matrix(&[0.0; 16]), [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
}

// ---------------------------------------------------------------------------------------------
// Meshes

#[test]
fn a_cuboid_winds_every_triangle_outward() {
    let m = RenderMesh::cuboid([0.5, 1.0, 2.0]);
    for t in m.indices.chunks(3) {
        let p = t.iter().map(|&i| m.positions[i as usize]).collect::<Vec<_>>();
        let n = math::cross3(math::sub3(p[1], p[0]), math::sub3(p[2], p[0]));
        assert!(math::dot3(n, m.normals[t[0] as usize]) > 0.0);
    }
    assert_eq!(m.faces.len(), 6);
    assert_eq!(m.bounds, [[-0.5, -1.0, -2.0], [0.5, 1.0, 2.0]]);
    let s = RenderMesh::sphere(1.0, 12, 8);
    for t in s.indices.chunks(3) {
        let p = t.iter().map(|&i| s.positions[i as usize]).collect::<Vec<_>>();
        let n = math::cross3(math::sub3(p[1], p[0]), math::sub3(p[2], p[0]));
        let centre = math::scale3(math::add3(math::add3(p[0], p[1]), p[2]), 1.0 / 3.0);
        assert!(math::dot3(n, centre) >= -1e-6);
    }
}

fn two_face_baked() -> BakedMesh {
    // Two triangles of face 1 and one of face 0, interleaved.
    BakedMesh {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        uvs: vec![],
        indices: vec![0, 1, 2, 1, 3, 2, 0, 2, 1],
        triangle_faces: vec![1, 0, 1],
        face_names: vec!["Top".into(), "Side".into()],
    }
}

#[test]
fn baked_triangles_are_grouped_by_face() {
    let m = RenderMesh::from_baked(&two_face_baked()).unwrap_or_default();
    assert_eq!(m.face("Top"), Some(0..3));
    assert_eq!(m.face("Side"), Some(3..9));
    assert_eq!(&m.indices[0..3], &[1, 3, 2]);
    let bad = BakedMesh { indices: vec![0, 1, 9], ..two_face_baked() };
    assert!(RenderMesh::from_baked(&bad).is_err());
    let nan = BakedMesh { positions: vec![[f32::NAN, 0.0, 0.0]; 4], ..two_face_baked() };
    assert!(RenderMesh::from_baked(&nan).is_err());
    assert!(RenderMesh::new(vec![[0.0; 3]], vec![], vec![], vec![]).is_err());
}

#[test]
fn textures_are_checked_and_mipmapped() {
    assert!(RenderTexture::new(2, 2, vec![0; 15], ColorSpace::Srgb).is_err());
    assert!(RenderTexture::new(0, 2, vec![], ColorSpace::Srgb).is_err());
    let t = RenderTexture::checker(4, 2, [0, 0, 0, 255], [255, 255, 255, 255]);
    let mips = t.mips();
    assert_eq!(mips.iter().map(|(w, h, _)| (*w, *h)).collect::<Vec<_>>(), vec![(2, 2), (1, 1)]);
    // Black and white averaged in linear light is sRGB ~188, not 128.
    let last = &mips[1].2;
    assert!((180..=195).contains(&last[0]), "{last:?}");
}

// ---------------------------------------------------------------------------------------------
// Scenes from game-core

#[test]
fn a_game_scene_becomes_instances_cameras_and_lights() {
    let mut scene = Scene::new("test");
    let model = CadModel { design: "models/box.sc".into(), ..CadModel::default() };
    let root = GameObject::new(ObjectId(1), "Box")
        .at(Transform::from_translation([1.0, 2.0, 3.0]))
        .with(Component::CadModel(model.clone()))
        .with(Component::Material(MaterialRef { id: "red".into(), face_overrides: vec![("Top".into(), "blue".into())] }));
    let mut child = GameObject::new(ObjectId(2), "Child").at(Transform::from_translation([0.0, 0.0, 1.0])).with(Component::CadModel(model.clone()));
    child.parent = Some(ObjectId(1));
    let mut hidden = GameObject::new(ObjectId(3), "Hidden").with(Component::CadModel(model.clone()));
    hidden.active = false;
    let mut under_hidden = GameObject::new(ObjectId(4), "UnderHidden").with(Component::CadModel(model));
    under_hidden.parent = Some(ObjectId(3));
    let cam = GameObject::new(ObjectId(5), "Cam").with(Component::Camera(Camera { priority: 3, ..Camera::default() }));
    let sun = GameObject::new(ObjectId(6), "Sun").at(Transform::from_axis_angle([1.0, 0.0, 0.0], 0.5)).with(Component::Light(Light::default()));
    let missing = GameObject::new(ObjectId(7), "Missing").with(Component::CadModel(CadModel { design: "nope.sc".into(), ..CadModel::default() }));
    for o in [root, child, hidden, under_hidden, cam, sun, missing] {
        assert!(scene.add(o).is_ok());
    }
    let mut assets = SceneAssets::new();
    let baked = BakedModel {
        design: "box".into(),
        parts: vec![BakedPart { path: "Body".into(), mesh: two_face_baked(), ..BakedPart::default() }],
        ..BakedModel::default()
    };
    assert!(assets.add_model("models/box.sc", &baked).is_ok());
    let red = Arc::new(RenderMaterial::color([1.0, 0.0, 0.0, 1.0], 0.0, 0.5));
    let blue = Arc::new(RenderMaterial::color([0.0, 0.0, 1.0, 1.0], 0.0, 0.5));
    assets.add_material("red", red.clone());
    assets.add_material("blue", blue.clone());
    let (rs, warnings) = build_render_scene(&scene, &assets, 1.5);
    // Root: two runs (Top in blue, Side in red); child: whole mesh; hidden and its child: none.
    assert_eq!(rs.instances.len(), 3, "{warnings:?}");
    let root_parts: Vec<_> = rs.instances.iter().filter(|i| i.object == Some(ObjectId(1))).collect();
    assert_eq!(root_parts.len(), 2);
    assert!(root_parts.iter().any(|i| Arc::ptr_eq(&i.material, &blue) && i.indices == Some(0..3)));
    assert!(root_parts.iter().any(|i| Arc::ptr_eq(&i.material, &red) && i.indices == Some(3..9)));
    let child = rs.instances.iter().find(|i| i.object == Some(ObjectId(2))).map(|i| i.transform).unwrap_or_default();
    assert_eq!(math::column3(&child, 3), [1.0, 2.0, 4.0]);
    assert_eq!(rs.cameras.len(), 1);
    assert_eq!(rs.cameras[0].priority, 3);
    assert_eq!(rs.lights.len(), 1);
    // The light's −Z tilted by the rotation about X.
    assert!(rs.lights[0].direction[1] > 0.4 && rs.lights[0].direction[2] < -0.8, "{:?}", rs.lights[0].direction);
    assert!(warnings.iter().any(|w| w.contains("nope.sc")));
    assert_eq!(rs.time, 1.5);
}

#[test]
fn a_parent_loop_draws_nothing_instead_of_hanging() {
    let mut scene = Scene::new("loop");
    let mut a = GameObject::new(ObjectId(1), "A").with(Component::CadModel(CadModel { design: "m".into(), ..CadModel::default() }));
    a.parent = Some(ObjectId(2));
    let mut b = GameObject::new(ObjectId(2), "B");
    b.parent = Some(ObjectId(1));
    scene.objects = vec![a, b];
    let mut assets = SceneAssets::new();
    assets.add_mesh("m", Arc::new(RenderMesh::cuboid([0.5; 3])));
    let (rs, _) = build_render_scene(&scene, &assets, 0.0);
    assert!(rs.instances.is_empty());
}

// ---------------------------------------------------------------------------------------------
// WGSL

/// Every built-in pipeline's WGSL with its entry points.
fn builtin_modules() -> Vec<(&'static str, String, Vec<(naga::ShaderStage, &'static str)>)> {
    use naga::ShaderStage::{Fragment, Vertex};
    vec![
        ("main (default surface)", shader::main_module(shader::DEFAULT_SURFACE_WGSL), vec![(Vertex, "sc_vs"), (Fragment, "sc_fs")]),
        ("main (error surface)", shader::main_module(shader::ERROR_SURFACE_WGSL), vec![(Vertex, "sc_vs"), (Fragment, "sc_fs")]),
        ("sky", shader::sky_module(), vec![(Vertex, "sc_sky_vs"), (Fragment, "sc_sky_fs")]),
        ("shadow", shader::SHADOW_WGSL.to_owned(), vec![(Vertex, "sc_shadow_vs")]),
    ]
}

#[test]
fn every_builtin_pipeline_validates_and_translates_to_webgl2_glsl() {
    for (name, source, entries) in builtin_modules() {
        let module = shader::validate(&source).unwrap_or_else(|e| panic!("{name}: {e}"));
        // No storage buffers or textures anywhere: WebGL2 has none.
        for (_, var) in module.global_variables.iter() {
            assert!(!matches!(var.space, naga::AddressSpace::Storage { .. }), "{name}: storage buffer {:?}", var.name);
        }
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        for (stage, entry) in entries {
            let options = naga::back::glsl::Options {
                version: naga::back::glsl::Version::Embedded { version: 300, is_webgl: true },
                ..naga::back::glsl::Options::default()
            };
            let pipeline = naga::back::glsl::PipelineOptions { shader_stage: stage, entry_point: entry.to_owned(), multiview: None };
            let mut out = String::new();
            let mut writer = naga::back::glsl::Writer::new(&mut out, &module, &info, &options, &pipeline, naga::proc::BoundsCheckPolicies::default())
                .unwrap_or_else(|e| panic!("{name} {entry}: {e}"));
            writer.write().unwrap_or_else(|e| panic!("{name} {entry}: {e}"));
            assert!(out.contains("#version 300 es"), "{name} {entry}");
        }
    }
}

#[test]
fn the_main_pipeline_fits_webgl2_vertex_attribute_limits() {
    let module = shader::validate(&shader::main_module(shader::DEFAULT_SURFACE_WGSL)).unwrap_or_else(|e| panic!("{e}"));
    let vs = module.entry_points.iter().find(|e| e.name == "sc_vs").map(|e| e.function.arguments.len());
    assert_eq!(vs, Some(1));
    // 11 locations (0..=10) of WebGL2's guaranteed 16.
    assert!(shader::MAIN_WGSL.contains("@location(10) tint"));
    assert!(!shader::MAIN_WGSL.contains("@location(11)"));
}

#[test]
fn custom_surface_functions_are_checked_before_the_gpu_sees_them() {
    let good = "fn surface(input: SurfaceInput, base: Surface) -> Surface {\n var s = base;\n s.base_color = input.params[0] * sample_base_color(input.uv);\n s.emissive = vec3<f32>(sin(input.time));\n return s;\n}";
    assert!(shader::check_custom(good).is_ok(), "{:?}", shader::check_custom(good));
    let with_helper = "struct Stripe { w: f32 }\nfn stripe(x: f32, s: Stripe) -> f32 { return step(0.5, fract(x / s.w)); }\nfn surface(input: SurfaceInput, base: Surface) -> Surface { var s = base; s.roughness = stripe(input.world_position.x, Stripe(0.1)); return s; }";
    assert!(shader::check_custom(with_helper).is_ok());
    let cases = [
        ("syntax", "fn surface(input: SurfaceInput, base: Surface) -> Surface { return base }"),
        ("missing", "fn other() {}"),
        ("wrong signature", "fn surface(base: Surface) -> Surface { return base; }"),
        (
            "binding",
            "@group(2) @binding(0) var<uniform> u: vec4<f32>;\nfn surface(input: SurfaceInput, base: Surface) -> Surface { var s = base; s.metallic = u.x; return s; }",
        ),
        ("private var", "var<private> v: f32;\nfn surface(input: SurfaceInput, base: Surface) -> Surface { return base; }"),
        ("entry point", "@compute @workgroup_size(1) fn go() {}\nfn surface(input: SurfaceInput, base: Surface) -> Surface { return base; }"),
        ("override", "override k: f32 = 1.0;\nfn surface(input: SurfaceInput, base: Surface) -> Surface { var s = base; s.metallic = k; return s; }"),
        ("reserved", "fn sc_mine() -> f32 { return 1.0; }\nfn surface(input: SurfaceInput, base: Surface) -> Surface { return base; }"),
        ("redefine", "struct Surface { x: f32 }\nfn surface(input: SurfaceInput, base: Surface) -> Surface { return base; }"),
        ("nul", "fn surface(input: SurfaceInput, base: Surface) -> Surface { return base; }\0"),
    ];
    for (name, src) in cases {
        assert!(matches!(shader::check_custom(src), Err(RenderError::Shader(_))), "{name} was accepted");
    }
    let huge = format!("{good}\n{}", "// pad\n".repeat(MAX_CUSTOM_WGSL / 7 + 1));
    assert!(shader::check_custom(&huge).is_err());
    assert_ne!(ShaderKey::Custom(shader::source_hash(good)), ShaderKey::Custom(shader::source_hash(with_helper)));
    assert!(CUSTOM_SHADER_CONTRACT.contains("fn surface(input: SurfaceInput, base: Surface) -> Surface"));
}

// ---------------------------------------------------------------------------------------------
// Pictures on a GPU

/// A device under WebGL2's downlevel limits on the machine's adapter, or `None` (the GPU test
/// skips) where there is none. `GAME_RENDER_REQUIRE_GPU` makes a missing adapter a failure.
fn open_gpu() -> Option<(wgpu::Device, wgpu::Queue, String)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    if wgpu::Backends::from_env().is_none() {
        desc.backends = wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::DX12;
    }
    let instance = wgpu::Instance::new(desc);
    let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::None, ..Default::default() };
    let adapter = match pollster::block_on(instance.request_adapter(&options)) {
        Ok(a) => a,
        Err(e) => {
            assert!(std::env::var_os("GAME_RENDER_REQUIRE_GPU").is_none(), "no adapter: {e}");
            eprintln!("skipped: no GPU adapter ({e})");
            return None;
        }
    };
    let info = adapter.get_info();
    let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
    let desc = wgpu::DeviceDescriptor { label: Some("game-render tests"), required_limits: limits, ..Default::default() };
    match pollster::block_on(adapter.request_device(&desc)) {
        Ok((d, q)) => Some((d, q, format!("{} ({:?})", info.name, info.backend))),
        Err(e) => {
            assert!(std::env::var_os("GAME_RENDER_REQUIRE_GPU").is_none(), "no device: {e}");
            eprintln!("skipped: no GPU device ({e})");
            None
        }
    }
}

const W: u32 = 128;
const H: u32 = 128;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Gpu {
    fn render(&self, renderer: &mut GameRenderer, scene: &RenderScene) -> (Vec<u8>, FrameStats) {
        self.render_as(renderer, scene, OFFSCREEN_FORMAT)
    }

    fn render_as(&self, renderer: &mut GameRenderer, scene: &RenderScene, format: wgpu::TextureFormat) -> (Vec<u8>, FrameStats) {
        let target = Offscreen::with_format(&self.device, W, H, format).unwrap_or_else(|e| panic!("{e}"));
        target.render_rgba(renderer, &self.device, &self.queue, scene).unwrap_or_else(|e| panic!("{e}"))
    }
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y.min(H - 1) * W + x.min(W - 1)) * 4) as usize;
    [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
}

/// The pixel a world point lands on through `camera`.
fn pixel_of(camera: &RenderCamera, p: [f32; 3]) -> (u32, u32) {
    let (view, proj) = camera.view_proj(W as f32, H as f32).unwrap_or((math::IDENTITY, math::IDENTITY));
    let vp: Mat4 = math::mul(&proj, &view);
    let ndc = math::project(&vp, p).unwrap_or_default();
    (((ndc[0] * 0.5 + 0.5) * W as f32) as u32, ((0.5 - ndc[1] * 0.5) * H as f32) as u32)
}

fn test_environment() -> Environment {
    Environment { ambient_sky: [0.1; 3], ambient_ground: [0.1; 3], sky: None, fog: None, tonemap: Tonemap::Clamp, ..Environment::default() }
}

fn lit_cube_scene(shadows: bool) -> RenderScene {
    let mut camera = RenderCamera::looking_at([0.0, -4.0, 2.0], [0.0, 0.0, 0.0], 45f32.to_radians());
    camera.clear_color = [0.0, 0.0, 0.5, 1.0];
    let cube = Arc::new(RenderMesh::cuboid([0.5; 3]));
    let red = Arc::new(RenderMaterial::color([0.8, 0.1, 0.1, 1.0], 0.0, 1.0));
    let mut sun = RenderLight::directional([0.0, 0.0, -1.0], 10_000.0);
    sun.shadows = shadows;
    RenderScene {
        instances: vec![DrawInstance::new(cube, red, math::IDENTITY)],
        cameras: vec![camera],
        lights: vec![sun],
        environment: test_environment(),
        time: 0.0,
    }
}

fn in_range(px: [u8; 4], lo: [u8; 3], hi: [u8; 3]) -> bool {
    (0..3).all(|c| px[c] >= lo[c] && px[c] <= hi[c])
}

/// All GPU pictures in one test, on one device: drivers dislike devices closed while another
/// test thread ends (see viewport-gpu's test_env).
#[test]
fn pictures_rendered_headless_under_webgl2_limits() {
    let Some((device, queue, adapter)) = open_gpu() else { return };
    eprintln!("adapter: {adapter}");
    let gpu = Gpu { device, queue };
    let mut renderer = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings::default());

    // A lit cube: the top faces the sun, the front only sees ambient light.
    let scene = lit_cube_scene(false);
    let cam = scene.cameras[0].clone();
    let (rgba, stats) = gpu.render(&mut renderer, &scene);
    assert!(stats.warnings.is_empty(), "{:?}", stats.warnings);
    assert_eq!((stats.cameras, stats.draw_calls, stats.instances_drawn, stats.triangles_drawn), (1, 1, 1, 12));
    let (tx, ty) = pixel_of(&cam, [0.0, 0.0, 0.5]);
    let (fx, fy) = pixel_of(&cam, [0.0, -0.5, -0.1]);
    let top = pixel(&rgba, tx, ty);
    let front = pixel(&rgba, fx, fy);
    let corner = pixel(&rgba, 2, 2);
    // Top: 0.8 red lit at 1.0 plus ambient → sRGB ~241; green 0.1 → ~100.
    assert!(in_range(top, [228, 80, 80], [252, 115, 115]), "top {top:?}");
    // Front: ambient only, 0.08 red → sRGB ~82.
    assert!(in_range(front, [68, 18, 18], [98, 48, 48]), "front {front:?}");
    // Background: the camera's clear colour, 0.5 linear blue → sRGB 188.
    assert!(in_range(corner, [0, 0, 185], [2, 2, 191]), "corner {corner:?}");
    assert_eq!(top[3], 255);

    // The same through a non-sRGB target: the shader encodes sRGB itself.
    let (unorm, _) = gpu.render_as(&mut renderer, &scene, wgpu::TextureFormat::Rgba8Unorm);
    for (x, y) in [(tx, ty), (fx, fy), (2, 2)] {
        let (a, b) = (pixel(&rgba, x, y), pixel(&unorm, x, y));
        assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 2), "srgb {a:?} vs unorm {b:?} at {x},{y}");
    }

    // Shadows: a floor under the cube, the sun slanted toward +X; the floor beside the cube on
    // the +X side is in its shadow, on the −X side it is not.
    let mut scene = lit_cube_scene(true);
    scene.lights = vec![RenderLight::directional([1.0, 0.0, -1.0], 10_000.0)];
    let floor = Arc::new(RenderMesh::plane(12.0));
    let white = Arc::new(RenderMaterial::color([0.8, 0.8, 0.8, 1.0], 0.0, 1.0));
    let mut floor_at = math::IDENTITY;
    floor_at[14] = -0.5;
    scene.instances.push(DrawInstance::new(floor, white, floor_at));
    let (rgba, stats) = gpu.render(&mut renderer, &scene);
    assert!(stats.shadow_draw_calls >= 2, "{stats:?}");
    let shaded = pixel(&rgba, pixel_of(&cam, [1.0, 0.0, -0.5]).0, pixel_of(&cam, [1.0, 0.0, -0.5]).1);
    let sunny = pixel(&rgba, pixel_of(&cam, [-1.5, 0.0, -0.5]).0, pixel_of(&cam, [-1.5, 0.0, -0.5]).1);
    assert!(u32::from(shaded[0]) * 2 < u32::from(sunny[0]), "shadow {shaded:?} vs sun {sunny:?}");
    // Without shadows the same spot is lit.
    scene.lights[0].shadows = false;
    let (rgba, _) = gpu.render(&mut renderer, &scene);
    let unshaded = pixel(&rgba, pixel_of(&cam, [1.0, 0.0, -0.5]).0, pixel_of(&cam, [1.0, 0.0, -0.5]).1);
    assert!(unshaded[0].abs_diff(sunny[0]) < 12, "{unshaded:?} vs {sunny:?}");

    // Instancing: a hundred bricks sharing a mesh and a material are one draw call.
    let brick = Arc::new(RenderMesh::cuboid([0.1, 0.05, 0.05]));
    let clay = Arc::new(RenderMaterial::color([0.6, 0.2, 0.1, 1.0], 0.0, 0.8));
    let mut bricks = lit_cube_scene(false);
    bricks.instances = (0..100)
        .map(|i| {
            let mut m = math::IDENTITY;
            m[12] = (i % 10) as f32 * 0.25 - 1.125;
            m[14] = (i / 10) as f32 * 0.12 - 0.5;
            let mut inst = DrawInstance::new(brick.clone(), clay.clone(), m);
            inst.tint = if i == 0 { [0.0, 1.0, 0.0, 1.0] } else { [1.0; 4] };
            inst
        })
        .collect();
    let (rgba, stats) = gpu.render(&mut renderer, &bricks);
    assert_eq!((stats.draw_calls, stats.instances_drawn, stats.culled), (1, 100, 0), "{stats:?}");
    // The first brick is tinted green, its neighbour keeps the clay colour.
    let first = pixel(&rgba, pixel_of(&cam, [-1.125, -0.05, -0.5]).0, pixel_of(&cam, [-1.125, -0.05, -0.5]).1);
    let second = pixel(&rgba, pixel_of(&cam, [-0.875, -0.05, -0.5]).0, pixel_of(&cam, [-0.875, -0.05, -0.5]).1);
    assert!(first[1] > first[0], "tinted {first:?}");
    assert!(second[0] > second[1], "clay {second:?}");
    // Objects behind the camera are culled, not drawn.
    let mut behind = bricks.clone();
    let mut m = math::IDENTITY;
    m[13] = -10.0;
    behind.instances.push(DrawInstance::new(brick.clone(), clay.clone(), m));
    let (_, stats) = gpu.render(&mut renderer, &behind);
    assert_eq!((stats.instances_drawn, stats.culled), (100, 1));

    // A custom surface function: unlit green from the material's parameters.
    let green_src = "fn surface(input: SurfaceInput, base: Surface) -> Surface { var s = base; s.base_color = input.params[0]; return s; }";
    let mut custom = lit_cube_scene(false);
    let mut material = RenderMaterial { unlit: true, ..RenderMaterial::default() };
    material.custom = Some(CustomShader { wgsl: green_src.into(), params: [[0.0, 0.8, 0.0, 1.0], [0.0; 4], [0.0; 4], [0.0; 4]] });
    custom.instances[0].material = Arc::new(material);
    let (rgba, stats) = gpu.render(&mut renderer, &custom);
    assert!(stats.warnings.is_empty(), "{:?}", stats.warnings);
    let px = pixel(&rgba, tx, ty);
    assert!(in_range(px, [0, 225, 0], [3, 235, 3]), "custom {px:?}");

    // A custom function that fails its checks draws magenta and says why.
    let mut broken = custom.clone();
    let material = RenderMaterial {
        name: "broken".into(),
        custom: Some(CustomShader { wgsl: "fn surface(".into(), ..CustomShader::default() }),
        ..RenderMaterial::default()
    };
    broken.instances[0].material = Arc::new(material);
    let (rgba, stats) = gpu.render(&mut renderer, &broken);
    assert!(stats.warnings.iter().any(|w| w.contains("broken")), "{:?}", stats.warnings);
    let px = pixel(&rgba, tx, ty);
    assert!(px[0] > 150 && px[2] > 150 && px[1] < 60, "error surface {px:?}");

    // Textures: a 2 × 2 checker on a square seen from above, nearest sampling, unlit.
    let checker = Arc::new(RenderTexture::checker(64, 2, [255, 0, 0, 255], [0, 0, 255, 255]));
    let top_cam = RenderCamera::looking_at([0.0, 0.0, 5.0], [0.0; 3], 40f32.to_radians());
    let mut textured = RenderScene { cameras: vec![top_cam.clone()], environment: test_environment(), ..RenderScene::default() };
    let tile = RenderMaterial { unlit: true, nearest: true, base_color: [1.0; 4], base_color_texture: Some(checker), ..RenderMaterial::default() };
    textured.instances.push(DrawInstance::new(Arc::new(RenderMesh::plane(1.0)), Arc::new(tile), math::IDENTITY));
    let (rgba, _) = gpu.render(&mut renderer, &textured);
    let (ax, ay) = pixel_of(&top_cam, [-0.5, 0.5, 0.0]);
    let (bx, by) = pixel_of(&top_cam, [0.5, 0.5, 0.0]);
    let (cx, cy) = pixel_of(&top_cam, [0.5, -0.5, 0.0]);
    assert!(in_range(pixel(&rgba, ax, ay), [250, 0, 0], [255, 5, 5]), "{:?}", pixel(&rgba, ax, ay));
    assert!(in_range(pixel(&rgba, bx, by), [0, 0, 250], [5, 5, 255]), "{:?}", pixel(&rgba, bx, by));
    assert!(in_range(pixel(&rgba, cx, cy), [250, 0, 0], [255, 5, 5]), "{:?}", pixel(&rgba, cx, cy));

    // Point and spot lights: brightest under the light, fading with distance.
    let mut lamp = RenderScene { cameras: vec![top_cam.clone()], environment: test_environment(), ..RenderScene::default() };
    lamp.environment.ambient_sky = [0.0; 3];
    lamp.environment.ambient_ground = [0.0; 3];
    lamp.instances.push(DrawInstance::new(Arc::new(RenderMesh::plane(1.0)), Arc::new(RenderMaterial::color([1.0; 4], 0.0, 1.0)), math::IDENTITY));
    lamp.lights.push(RenderLight::point([0.0, 0.0, 1.0], 20_000.0, 10.0));
    let (rgba, _) = gpu.render(&mut renderer, &lamp);
    let (mx, my) = pixel_of(&top_cam, [0.0, 0.0, 0.0]);
    let (ex, ey) = pixel_of(&top_cam, [0.9, 0.9, 0.0]);
    let (centre, edge) = (pixel(&rgba, mx, my), pixel(&rgba, ex, ey));
    assert!(centre[0] > edge[0] + 30 && edge[0] > 20, "point {centre:?} {edge:?}");
    lamp.lights = vec![RenderLight::spot([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], 20_000.0, 10.0, 0.3)];
    let (rgba, _) = gpu.render(&mut renderer, &lamp);
    let (centre, edge) = (pixel(&rgba, mx, my), pixel(&rgba, ex, ey));
    assert!(centre[0] > 100 && edge[0] < 5, "spot {centre:?} {edge:?}");

    // Two cameras side by side, each clearing to its own colour; the sky replaces both.
    let mut left = RenderCamera::looking_at([0.0, -4.0, 2.0], [0.0; 3], 1.0);
    left.viewport = [0.0, 0.0, 0.5, 1.0];
    left.clear_color = [1.0, 0.0, 0.0, 1.0];
    let mut right = left.clone();
    right.viewport = [0.5, 0.0, 0.5, 1.0];
    right.clear_color = [0.0, 1.0, 0.0, 1.0];
    right.priority = 1;
    let mut split = RenderScene { cameras: vec![right, left], environment: test_environment(), ..RenderScene::default() };
    let (rgba, stats) = gpu.render(&mut renderer, &split);
    assert_eq!(stats.cameras, 2);
    assert_eq!(pixel(&rgba, 10, 64), [255, 0, 0, 255]);
    assert_eq!(pixel(&rgba, 118, 64), [0, 255, 0, 255]);
    split.environment.sky = Some(Sky::default());
    let (rgba, _) = gpu.render(&mut renderer, &split);
    let up = pixel(&rgba, 10, 2);
    assert!(up[2] > up[0], "sky {up:?}");

    // No camera: a black frame and a warning, not a failure.
    let (rgba, stats) = gpu.render(&mut renderer, &RenderScene::default());
    assert_eq!(pixel(&rgba, 64, 64), [0, 0, 0, 255]);
    assert!(!stats.warnings.is_empty());

    // Hostile instances: a NaN transform and an empty mesh are skipped.
    let mut hostile = lit_cube_scene(true);
    hostile.instances.push(DrawInstance::new(Arc::new(RenderMesh::cuboid([0.5; 3])), Arc::new(RenderMaterial::default()), [f32::NAN; 16]));
    hostile.instances.push(DrawInstance::new(Arc::new(RenderMesh::default()), Arc::new(RenderMaterial::default()), math::IDENTITY));
    let big = RenderTexture { width: 20_000, height: 1, rgba8: vec![255; 20_000 * 4], color_space: ColorSpace::Srgb };
    hostile.instances.push(DrawInstance::new(
        Arc::new(RenderMesh::cuboid([0.1; 3])),
        Arc::new(RenderMaterial { name: "huge".into(), base_color_texture: Some(Arc::new(big)), ..RenderMaterial::default() }),
        math::IDENTITY,
    ));
    let (_, stats) = gpu.render(&mut renderer, &hostile);
    assert_eq!(stats.instances_drawn, 2, "{stats:?}");
    assert!(stats.warnings.iter().any(|w| w.contains("not finite")), "{:?}", stats.warnings);
    assert!(stats.warnings.iter().any(|w| w.contains("huge")), "{:?}", stats.warnings);

    // Multisampled, the lit cube looks the same.
    let mut msaa = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { sample_count: 4, ..RendererSettings::default() });
    let scene = lit_cube_scene(false);
    let (rgba, _) = gpu.render(&mut msaa, &scene);
    let px = pixel(&rgba, tx, ty);
    assert!(in_range(px, [228, 80, 80], [252, 115, 115]), "msaa top {px:?}");

    // A game scene built from game-core draws through the same path.
    let mut game = Scene::new("game");
    assert!(
        game.add(GameObject::new(ObjectId(1), "Box").with(Component::CadModel(CadModel { design: "box".into(), ..CadModel::default() }))).is_ok()
    );
    let mut assets = SceneAssets::new();
    assets.add_mesh("box", Arc::new(RenderMesh::cuboid([0.5; 3])));
    let (mut rs, warnings) = build_render_scene(&game, &assets, 0.0);
    assert!(warnings.is_empty(), "{warnings:?}");
    rs.cameras.push(cam.clone());
    rs.lights.push(RenderLight::directional([0.0, 0.0, -1.0], 10_000.0));
    rs.environment = test_environment();
    let (rgba, stats) = gpu.render(&mut renderer, &rs);
    assert_eq!(stats.draw_calls, 1);
    let px = pixel(&rgba, tx, ty);
    assert!(px[0] > 150 && px[0].abs_diff(px[1]) < 5, "grey default material {px:?}");

    // The GPU copies are cached by Arc identity.
    let (meshes, _, materials) = renderer.cached();
    assert!(meshes >= 1 && materials >= 1);
}

/// `GAME_RENDER_DUMP=<dir> cargo test -p solidcraft-game-render showcase` writes a picture of a
/// small scene (sky, sun shadows, PBR metals and plastics, a point light, fog) as a PPM file, to
/// look at the renderer by eye. Without the variable it only checks the frame draws.
#[test]
fn showcase() {
    let Some((device, queue, _)) = open_gpu() else { return };
    let mut renderer = GameRenderer::new(&device, &queue, RendererSettings { sample_count: 4, ..RendererSettings::default() });
    let camera = RenderCamera::looking_at([4.5, -6.0, 3.2], [0.0, 0.0, 0.6], 50f32.to_radians());
    let mut scene = RenderScene { cameras: vec![camera], ..RenderScene::default() };
    scene.environment.fog = Some(Fog { color: [0.62, 0.74, 0.88], density: 0.01 });
    scene.lights.push(RenderLight::directional([0.7, 0.5, -0.8], 10_000.0));
    let mut lamp = RenderLight::point([-1.5, -1.5, 1.0], 80_000.0, 8.0);
    lamp.color = [1.0, 0.6, 0.3];
    scene.lights.push(lamp);
    let ground = Arc::new(RenderMaterial {
        base_color_texture: Some(Arc::new(RenderTexture::checker(256, 16, [200, 200, 200, 255], [90, 90, 90, 255]))),
        roughness: 0.9,
        base_color: [1.0; 4],
        ..RenderMaterial::default()
    });
    scene.instances.push(DrawInstance::new(Arc::new(RenderMesh::plane(12.0)), ground, math::IDENTITY));
    let cube = Arc::new(RenderMesh::cuboid([0.5; 3]));
    let sphere = Arc::new(RenderMesh::sphere(0.6, 48, 24));
    let gold = Arc::new(RenderMaterial::color([1.0, 0.76, 0.33, 1.0], 1.0, 0.3));
    let plastic = Arc::new(RenderMaterial::color([0.1, 0.3, 0.9, 1.0], 0.0, 0.4));
    let glass = Arc::new(RenderMaterial { alpha: AlphaMode::Blend, ..RenderMaterial::color([0.9, 0.2, 0.2, 0.4], 0.0, 0.1) });
    let pulse = Arc::new(RenderMaterial {
        custom: Some(CustomShader {
            wgsl: "fn surface(input: SurfaceInput, base: Surface) -> Surface { var s = base; let stripe = step(0.5, fract(input.world_position.z * 4.0)); s.base_color = mix(input.params[0], input.params[1], stripe); s.emissive = input.params[1].rgb * stripe * 0.5; return s; }".into(),
            params: [[0.05, 0.05, 0.05, 1.0], [0.1, 1.0, 0.4, 1.0], [0.0; 4], [0.0; 4]],
        }),
        ..RenderMaterial::default()
    });
    let at = |x: f32, y: f32, z: f32| {
        let mut m = math::IDENTITY;
        m[12] = x;
        m[13] = y;
        m[14] = z;
        m
    };
    scene.instances.push(DrawInstance::new(cube.clone(), plastic, at(-1.2, 0.0, 0.5)));
    scene.instances.push(DrawInstance::new(sphere.clone(), gold, at(0.6, 0.2, 0.6)));
    scene.instances.push(DrawInstance::new(sphere, glass, at(1.4, -1.6, 0.6)));
    scene.instances.push(DrawInstance::new(cube, pulse, at(-0.2, 2.0, 0.5)));
    let target = Offscreen::new(&device, 640, 400).unwrap_or_else(|e| panic!("{e}"));
    let (rgba, stats) = target.render_rgba(&mut renderer, &device, &queue, &scene).unwrap_or_else(|e| panic!("{e}"));
    assert!(stats.warnings.is_empty(), "{:?}", stats.warnings);
    assert_eq!(stats.draw_calls, 5);
    if let Some(dir) = std::env::var_os("GAME_RENDER_DUMP") {
        let mut ppm = b"P6\n640 400\n255\n".to_vec();
        for px in rgba.chunks(4) {
            ppm.extend_from_slice(&px[..3]);
        }
        let path = std::path::Path::new(&dir).join("game-render-showcase.ppm");
        std::fs::write(&path, ppm).unwrap_or_else(|e| panic!("{e}"));
        eprintln!("wrote {}", path.display());
    }
}
