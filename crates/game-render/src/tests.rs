//! The renderer's tests: maths, meshes, scene building, the WGSL of every built-in pipeline
//! (naga, and the GLSL ES 3.0 WebGL2 compiles), custom-shader checks, and pictures rendered
//! headless on whatever adapter the machine has (lavapipe on CI), under WebGL2's limits.
use cad_geom::det::DetMath;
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
        ("prefilter", shader::prefilter_module(), vec![(Vertex, "sc_fullscreen_vs"), (Fragment, "sc_prefilter_fs")]),
        (
            "post",
            shader::post_module(),
            vec![
                (Vertex, "sc_fullscreen_vs"),
                (Fragment, "sc_copy_fs"),
                (Fragment, "sc_bloom_down_fs"),
                (Fragment, "sc_bloom_up_fs"),
                (Fragment, "sc_composite_fs"),
                (Fragment, "sc_fxaa_fs"),
            ],
        ),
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
    let mut msaa = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { antialiasing: AntiAliasing::Msaa, ..RendererSettings::default() });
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
    let mut renderer = GameRenderer::new(&device, &queue, RendererSettings { antialiasing: AntiAliasing::Msaa, ..RendererSettings::default() });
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

// ---------------------------------------------------------------------------------------------
// Environment maps, bloom, glass and anti-aliasing

/// A Radiance file of `pixels` (rows top to bottom), run-length encoded or flat.
fn rgbe_file(w: u32, h: u32, pixels: &[[f32; 3]], rle: bool) -> Vec<u8> {
    let mut out = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=1\n\n-Y {h} +X {w}\n").into_bytes();
    let rgbe = |p: [f32; 3]| -> [u8; 4] {
        let m = p[0].max(p[1]).max(p[2]);
        if m < 1e-32 {
            return [0; 4];
        }
        let mut e = 0i32;
        while (2f32).det_powi(e) <= m {
            e += 1;
        }
        while (2f32).det_powi(e - 1) > m {
            e -= 1;
        }
        let scale = 256.0 / (2f32).det_powi(e);
        [(p[0] * scale) as u8, (p[1] * scale) as u8, (p[2] * scale) as u8, (e + 128) as u8]
    };
    for row in pixels.chunks(w as usize) {
        let px: Vec<[u8; 4]> = row.iter().map(|p| rgbe(*p)).collect();
        if rle {
            out.extend_from_slice(&[2, 2, (w >> 8) as u8, (w & 0xff) as u8]);
            for c in 0..4 {
                // One literal run per 128 bytes (simple, valid).
                for chunk in px.chunks(128) {
                    out.push(chunk.len() as u8);
                    out.extend(chunk.iter().map(|p| p[c]));
                }
            }
        } else {
            out.extend(px.iter().flatten());
        }
    }
    out
}

#[test]
fn radiance_files_decode_flat_and_run_length() {
    let (w, h) = (16u32, 4u32);
    let pixels: Vec<[f32; 3]> = (0..w * h).map(|i| [0.25 * (i % 7) as f32, 1.5, 100.0 / (1 + i) as f32]).collect();
    for rle in [false, true] {
        let map = EnvironmentMap::from_hdr(&rgbe_file(w, h, &pixels, rle)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((map.width(), map.height()), (w, h));
        for (a, b) in map.pixels().iter().zip(&pixels) {
            // RGBE keeps 8 bits of mantissa for the largest channel: one step is max/128 at most.
            let step = b[0].max(b[1]).max(b[2]) / 128.0;
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() <= step + 1e-6, "rle {rle}: {a:?} vs {b:?}");
            }
        }
    }
}

#[test]
fn the_starter_environments_decode() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/render/starter/environments/exports");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let (mut n, mut lit) = (0, 0);
    for e in entries.flatten() {
        let bytes = std::fs::read(e.path()).unwrap_or_default();
        let map = EnvironmentMap::from_hdr(&bytes).unwrap_or_else(|err| panic!("{}: {err}", e.path().display()));
        assert_eq!((map.width(), map.height()), (1024, 512), "{}", e.path().display());
        assert!(map.pixels().iter().flatten().all(|v| v.is_finite() && *v >= 0.0));
        lit += usize::from(map.pixels().iter().flatten().any(|v| *v > 0.0));
        n += 1;
    }
    // All but the deliberately black one (`vacuum-black`) have light in them.
    assert!(n >= 20 && lit + 1 >= n, "{n} environments, {lit} with light");
}

#[test]
fn hostile_radiance_files_are_errors_not_panics() {
    let good = rgbe_file(8, 2, &[[1.0; 3]; 16], true);
    let mut cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"P6\n1 1\n255\n\0\0\0".to_vec(),
        b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n".to_vec(),
        b"#?RADIANCE\nFORMAT=32-bit_rle_xyze\n\n-Y 1 +X 1\n\0\0\0\0".to_vec(),
        b"#?RADIANCE\n\n+X 1 -Y 1\n\0\0\0\0".to_vec(),
        b"#?RADIANCE\n\n-Y 99999 +X 99999\n".to_vec(),
        b"#?RADIANCE\n\n-Y 0 +X 4\n".to_vec(),
        b"#?RADIANCE\nEXPOSURE=0\n\n-Y 1 +X 1\n\0\0\0\0".to_vec(),
        b"#?RADIANCE\nEXPOSURE=nan\n\n-Y 1 +X 1\n\0\0\0\0".to_vec(),
        good.get(..good.len() - 5).unwrap_or_default().to_vec(),
        // A run-length row whose run overflows the scanline.
        [b"#?RADIANCE\n\n-Y 1 +X 8\n".as_slice(), &[2, 2, 0, 8, 200, 7]].concat(),
        // An old-style repeat at the start of a row.
        [b"#?RADIANCE\n\n-Y 1 +X 2\n".as_slice(), &[1, 1, 1, 9, 1, 1, 1, 9]].concat(),
    ];
    // Garbage after a valid header, from a fixed seed.
    let mut seed = 0x2545_f491u32;
    for len in [1usize, 17, 300, 5000] {
        let mut bytes = b"#?RADIANCE\n\n-Y 16 +X 32\n".to_vec();
        for _ in 0..len {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            bytes.push(seed as u8);
        }
        cases.push(bytes);
    }
    for (i, bytes) in cases.iter().enumerate() {
        // Garbage may decode; what comes out is still clean.
        if let Ok(map) = EnvironmentMap::from_hdr(bytes) {
            assert!(map.pixels().iter().flatten().all(|v| v.is_finite() && *v >= 0.0), "case {i}");
        }
    }
    for (i, bytes) in cases.iter().take(12).enumerate() {
        assert!(EnvironmentMap::from_hdr(bytes).is_err(), "case {i} decoded");
    }
    // Pixels that are not finite, negative or too bright are cleaned, not passed on.
    let map = EnvironmentMap::from_rgb(2, 1, vec![[f32::NAN, -1.0, f32::INFINITY], [1e30, 2.0, 0.5]]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(map.pixels()[0], [0.0, 0.0, 0.0]);
    assert_eq!(map.pixels()[1], [environment::MAX_RADIANCE, 2.0, 0.5]);
    assert!(EnvironmentMap::from_rgb(2, 2, vec![[0.0; 3]; 3]).is_err());
    assert!(EnvironmentMap::from_rgb(0, 2, Vec::new()).is_err());
    // Wide maps are box-filtered down to the upload width.
    let wide = EnvironmentMap::from_fn(4096, 2048, |_| [0.5; 3]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((wide.width(), wide.height()), (environment::MAX_ENVIRONMENT_UPLOAD_WIDTH, environment::MAX_ENVIRONMENT_UPLOAD_WIDTH / 2));
}

#[test]
fn equirectangular_directions_follow_the_manifest() {
    // u = 0.5, v = 0.5 is +X; u = 0.75 is +Y; the top row is +Z.
    let d = |u: f32, v: f32| {
        let [x, y, z] = environment::texel_direction((u * 1000.0) as u32, (v * 1000.0) as u32, 1000, 1000);
        [x, y, z].map(|c| (c * 100.0).round() / 100.0)
    };
    assert_eq!(d(0.5, 0.5), [1.0, 0.0, 0.0]);
    assert_eq!(d(0.75, 0.5), [0.0, 1.0, 0.0]);
    assert!(d(0.5, 0.0)[2] > 0.99);
    for dir in [[1.0f32, 0.0, 0.0], [0.0, -1.0, 0.3], [-0.5, 0.5, -0.7]] {
        let [u, v] = environment::direction_uv(dir);
        let back = environment::texel_direction((u * 4096.0) as u32, (v * 2048.0) as u32, 4096, 2048);
        assert!(math::dot3(back, math::unit3(dir, [0.0; 3])) > 0.999, "{dir:?} → {back:?}");
    }
}

#[test]
fn irradiance_sh9_of_simple_environments() {
    let uniform = EnvironmentMap::from_fn(64, 32, |_| [0.7, 0.35, 0.1]).unwrap_or_else(|e| panic!("{e}"));
    let sh = uniform.irradiance_sh9();
    for n in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]] {
        let e = environment::sh9_irradiance(&sh, n);
        assert!(close(e[0], 0.7, 0.01) && close(e[1], 0.35, 0.01) && close(e[2], 0.1, 0.01), "{n:?}: {e:?}");
    }
    // Light from above only: a surface facing up sees 1, facing down about 0, sideways about ½.
    let sky = EnvironmentMap::from_fn(128, 64, |d| if d[2] > 0.0 { [1.0; 3] } else { [0.0; 3] }).unwrap_or_else(|e| panic!("{e}"));
    let sh = sky.irradiance_sh9();
    let up = environment::sh9_irradiance(&sh, [0.0, 0.0, 1.0])[0];
    let down = environment::sh9_irradiance(&sh, [0.0, 0.0, -1.0])[0];
    let side = environment::sh9_irradiance(&sh, [0.0, 1.0, 0.0])[0];
    assert!(close(up, 1.0, 0.08), "up {up}");
    assert!(down < 0.08, "down {down}");
    assert!(close(side, 0.5, 0.05), "side {side}");
}

#[test]
fn the_brdf_table_is_sane() {
    let size = environment::BRDF_LUT_SIZE as usize;
    let lut = environment::brdf_lut(environment::BRDF_LUT_SIZE);
    assert_eq!(lut.len(), size * size);
    for [a, b] in &lut {
        assert!((0.0..=1.0).contains(a) && (0.0..=1.0).contains(b) && a + b <= 1.05, "{a} {b}");
    }
    let at = |ndv: usize, rough: usize| lut[rough * size + ndv];
    // Smooth, facing: nearly all of F0 comes back, little bias.
    let [a, b] = at(size - 1, 0);
    assert!(a > 0.9 && b < 0.05, "smooth {a} {b}");
    // Rougher reflects less at normal incidence; grazing adds bias (Fresnel).
    assert!(at(size - 1, size - 1)[0] < a);
    assert!(at(0, size / 4)[1] > at(size - 1, size / 4)[1]);
    // Half floats round-trip the table's values.
    for v in [0.0f32, 1.0, 0.333, 65_504.0, 1e-5, -2.5, 1e9] {
        let back = environment::f16_value(environment::f16_bits(v));
        assert!((back - v.clamp(-65_504.0, 65_504.0)).abs() <= v.abs().min(65_504.0) * 1e-3 + 1e-4, "{v} → {back}");
    }
    assert_eq!(environment::f16_bits(f32::NAN), 0);
}

#[test]
fn transmission_parameters_are_clamped_and_glass_is_recognised() {
    let hostile = RenderMaterial {
        transmission: 7.0,
        ior: f32::NAN,
        thickness: -3.0,
        attenuation_color: [f32::INFINITY, -1.0, 0.5],
        attenuation_distance: f32::NAN,
        ..RenderMaterial::default()
    };
    let (t, a) = hostile.transmission_params();
    assert_eq!(t, [1.0, 1.5, 0.0, 0.0]);
    assert_eq!(a, [1.0, 0.0, 0.5, 0.0]);
    assert!(hostile.is_transmissive());
    assert_eq!(hostile.uniform_bytes().len(), 176);
    assert!(!RenderMaterial::default().is_transmissive());
    assert!(!RenderMaterial { transmission: 1.0, unlit: true, ..RenderMaterial::default() }.is_transmissive());
    let (t, _) = RenderMaterial { ior: 9.0, thickness: 1e9, ..RenderMaterial::glass() }.transmission_params();
    assert_eq!((t[1], t[2]), (3.0, 10.0));
    for name in ["Glass", "Glass - Clear", "tempered glass", "GLASS-smoked"] {
        assert!(RenderMaterial::is_glass_name(name), "{name}");
    }
    for name in ["Fiberglass", "Steel", "Glassy plastic", ""] {
        assert!(!RenderMaterial::is_glass_name(name), "{name}");
    }
}

#[test]
fn scene_settings_bring_the_environment_bloom_and_cad_glass() {
    let mut scene = Scene::new("lit");
    scene.settings.environment = Some("textures/studio.hdr".into());
    scene.settings.environment_intensity = 2.0;
    scene.settings.environment_rotation = f32::NAN;
    scene.settings.environment_blur = 5.0;
    scene.settings.bloom.enabled = true;
    scene.settings.bloom.threshold = 0.8;
    let glass_part = BakedPart { path: "window".into(), cad_material: Some("Glass - Clear".into()), mesh: two_face_baked(), ..BakedPart::default() };
    let model = BakedModel { design: "models/cab.sc".into(), parts: vec![glass_part], ..BakedModel::default() };
    let mut assets = SceneAssets::new();
    assert!(assets.add_model("models/cab.sc", &model).is_ok());
    assert!(
        scene
            .add(GameObject::new(ObjectId(1), "Cab").with(Component::CadModel(CadModel { design: "models/cab.sc".into(), ..CadModel::default() })))
            .is_ok()
    );

    // Not loaded: a warning, and the hemisphere.
    let (rs, warnings) = build_render_scene(&scene, &assets, 0.0);
    assert!(rs.environment.map.is_none());
    assert!(warnings.iter().any(|w| w.contains("studio.hdr")), "{warnings:?}");
    assert!(rs.environment.bloom.enabled && close(rs.environment.bloom.threshold, 0.8, 1e-6));
    assert_eq!((rs.environment.map_intensity, rs.environment.map_rotation, rs.environment.sky_blur), (2.0, 0.0, 1.0));
    // The CAD glass part is drawn with the built-in glass, the same Arc every frame.
    assert!(rs.instances[0].material.is_transmissive());
    let (again, _) = build_render_scene(&scene, &assets, 0.1);
    assert!(Arc::ptr_eq(&rs.instances[0].material, &again.instances[0].material));

    let map = Arc::new(EnvironmentMap::from_fn(8, 4, |_| [1.0; 3]).unwrap_or_else(|e| panic!("{e}")));
    assets.add_environment("textures/studio.hdr", map.clone());
    let (rs, warnings) = build_render_scene(&scene, &assets, 0.0);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(rs.environment.map.as_ref().is_some_and(|m| Arc::ptr_eq(m, &map)));
    // Old games (no such fields) load with the defaults.
    let old: game_core::SceneSettings =
        serde_json::from_str(r#"{"gravity":[0,0,-9.81],"fixed_dt":0.02,"ambient":[0.1,0.1,0.1]}"#).unwrap_or_default();
    assert!(close(old.fixed_dt as f32, 0.02, 1e-6) && !old.bloom.enabled && close(old.environment_intensity, 1.0, 0.0) && old.environment_background);
    assert!(AntiAliasing::parse("MSAA+FXAA") == Some(AntiAliasing::MsaaFxaa) && AntiAliasing::parse("smaa").is_none());
}

fn dark_environment() -> Environment {
    Environment { ambient_sky: [0.0; 3], ambient_ground: [0.0; 3], sky: None, fog: None, tonemap: Tonemap::Clamp, ..Environment::default() }
}

fn luma(px: [u8; 4]) -> f32 {
    0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2])
}

fn mean_diff(a: &[u8], b: &[u8], pixels: &[(u32, u32)]) -> f32 {
    let sum: f32 = pixels.iter().map(|&(x, y)| (luma(pixel(a, x, y)) - luma(pixel(b, x, y))).abs()).sum();
    sum / pixels.len().max(1) as f32
}

/// All GPU pictures of image-based lighting, bloom, glass and anti-aliasing, on one device.
#[test]
fn environment_bloom_glass_and_antialiasing_headless() {
    let Some((device, queue, adapter)) = open_gpu() else { return };
    eprintln!("adapter: {adapter}");
    let gpu = Gpu { device, queue };
    let mut renderer = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { environment_size: 64, ..RendererSettings::default() });
    assert!(renderer.hdr_available(), "this adapter renders to RGBA16F");

    // --- The prefilter: each mip of the cube has less detail than the one above. ---------------
    let stripes = Arc::new(
        EnvironmentMap::from_fn(256, 128, |d| {
            let phi = d[1].det_atan2(d[0]);
            let v = if (phi * 12.0).det_sin() * (d[2] * 12.0).det_sin() > 0.0 { 2.0 } else { 0.1 };
            [v, v, v]
        })
        .unwrap_or_else(|e| panic!("{e}")),
    );
    let mut probe = lit_cube_scene(false);
    probe.environment.map = Some(stripes.clone());
    let (_, stats) = gpu.render(&mut renderer, &probe);
    assert!(stats.environment && stats.warnings.is_empty(), "{stats:?}");
    let mips = renderer.read_environment_cube(&gpu.device, &gpu.queue).unwrap_or_else(|| panic!("no cube")).unwrap_or_else(|e| panic!("{e}"));
    assert!(mips.len() >= 4, "{} mips", mips.len());
    let stats_of = |t: &[[f32; 3]]| {
        let n = t.len().max(1) as f32;
        let mean = t.iter().map(|p| p[0]).sum::<f32>() / n;
        (mean, t.iter().map(|p| (p[0] - mean) * (p[0] - mean)).sum::<f32>() / n)
    };
    let all: Vec<(f32, f32)> = mips.iter().map(|(_, t)| stats_of(t)).collect();
    eprintln!("cube mips (mean, variance): {all:?}");
    // Each mip at most as detailed as the one above (within sampling noise), and the rough
    // ones far smoother than the sharp one.
    for w in all.windows(2) {
        assert!(w[1].1 <= w[0].1 * 1.05, "detail does not fall: {all:?}");
    }
    let first = all[0].1;
    assert!(all.iter().skip(2).all(|(_, v)| *v < first * 0.5), "{all:?}");
    assert!(all.last().is_some_and(|(_, v)| *v < first * 0.2), "{all:?}");
    // The energy stays: every mip's mean is near the source's (about 1.05).
    for (mean, _) in &all {
        assert!((0.75..1.35).contains(mean), "{all:?}");
    }

    // --- A metal sphere reflects the environment: red above, blue below. -----------------------
    let red_blue = Arc::new(
        EnvironmentMap::from_fn(128, 64, |d| if d[2] > 0.0 { [3.0, 0.15, 0.15] } else { [0.15, 0.15, 3.0] }).unwrap_or_else(|e| panic!("{e}")),
    );
    let camera = RenderCamera::looking_at([0.0, -3.0, 0.0], [0.0, 0.0, 0.0], 40f32.to_radians());
    let chrome = Arc::new(RenderMaterial::color([0.95, 0.95, 0.95, 1.0], 1.0, 0.15));
    let sphere = Arc::new(RenderMesh::sphere(0.8, 48, 24));
    let mut metal = RenderScene {
        instances: vec![DrawInstance::new(sphere.clone(), chrome.clone(), math::IDENTITY)],
        cameras: vec![camera.clone()],
        environment: Environment { ambient_sky: [0.3; 3], ambient_ground: [0.3; 3], ..dark_environment() },
        ..RenderScene::default()
    };
    let (top_p, bottom_p) = (pixel_of(&camera, [0.0, -0.45, 0.6]), pixel_of(&camera, [0.0, -0.45, -0.6]));
    let (plain, _) = gpu.render(&mut renderer, &metal);
    let (pt, pb) = (pixel(&plain, top_p.0, top_p.1), pixel(&plain, bottom_p.0, bottom_p.1));
    assert!(pt[0].abs_diff(pt[2]) < 10 && pb[0].abs_diff(pb[2]) < 10, "hemisphere grey {pt:?} {pb:?}");
    metal.environment.map = Some(red_blue.clone());
    metal.environment.map_as_sky = false;
    let mut ldr = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { hdr: false, environment_size: 32, ..RendererSettings::default() });
    for (name, r) in [("float cube", &mut renderer), ("RGBM cube", &mut ldr)] {
        let (rgba, stats) = gpu.render(r, &metal);
        assert!(stats.environment && stats.warnings.is_empty(), "{name}: {stats:?}");
        let (t, b) = (pixel(&rgba, top_p.0, top_p.1), pixel(&rgba, bottom_p.0, bottom_p.1));
        assert!(t[0] > t[2] + 60, "{name}: top reflects red {t:?}");
        assert!(b[2] > b[0] + 60, "{name}: bottom reflects blue {b:?}");
        // No sky from the map: the clear colour behind.
        assert_eq!(pixel(&rgba, 1, 1), pixel(&plain, 1, 1), "{name}");
    }
    // Turned half a turn about +Z, the same picture (red stays up).
    metal.environment.map_rotation = std::f32::consts::PI;
    let (turned, _) = gpu.render(&mut renderer, &metal);
    assert!(pixel(&turned, top_p.0, top_p.1)[0] > pixel(&turned, top_p.0, top_p.1)[2] + 60);
    // As the sky: behind the sphere, the map (red above the horizon).
    metal.environment.map_as_sky = true;
    let (sky, _) = gpu.render(&mut renderer, &metal);
    let above = pixel(&sky, W / 2, 2);
    let below = pixel(&sky, W / 2, H - 3);
    assert!(above[0] > above[2] + 100 && below[2] > below[0] + 100, "sky {above:?} {below:?}");

    // --- Bloom: a bright emissive bleeds light around it; off, nothing does. ------------------
    let lamp = Arc::new(RenderMaterial { emissive: [8.0, 6.0, 3.0], ..RenderMaterial::color([0.0, 0.0, 0.0, 1.0], 0.0, 1.0) });
    let mut glow = RenderScene {
        instances: vec![DrawInstance::new(Arc::new(RenderMesh::sphere(0.3, 32, 16)), lamp, math::IDENTITY)],
        cameras: vec![RenderCamera { clear_color: [0.0, 0.0, 0.0, 1.0], ..camera.clone() }],
        environment: dark_environment(),
        ..RenderScene::default()
    };
    let near = pixel_of(&camera, [0.55, 0.0, 0.0]);
    let (off, stats) = gpu.render(&mut renderer, &glow);
    assert_eq!((stats.post_passes, stats.hdr), (0, false), "bloom off costs nothing: {stats:?}");
    assert!(luma(pixel(&off, near.0, near.1)) < 3.0, "{:?}", pixel(&off, near.0, near.1));
    glow.environment.bloom = Bloom { enabled: true, threshold: 1.0, intensity: 1.5, ..Bloom::default() };
    let (on, stats) = gpu.render(&mut renderer, &glow);
    assert!(stats.hdr && stats.post_passes >= 3, "{stats:?}");
    let halo = pixel(&on, near.0, near.1);
    assert!(luma(halo) > 20.0 && halo[0] > halo[2], "bloom halo {halo:?}");
    let centre = pixel_of(&camera, [0.0, 0.0, 0.0]);
    assert!(luma(pixel(&on, centre.0, centre.1)) > 240.0);
    // Without float targets: drawn without bloom, and said so.
    let (fallback, stats) = gpu.render(&mut ldr, &glow);
    assert!(!stats.hdr && stats.warnings.iter().any(|w| w.contains("bloom")), "{stats:?}");
    assert!(luma(pixel(&fallback, near.0, near.1)) < 3.0);

    // --- Bloom off is the frame as before; bloom on with no intensity barely differs. ---------
    let lit = lit_cube_scene(false);
    let (before, stats) = gpu.render(&mut renderer, &lit);
    assert_eq!((stats.post_passes, stats.hdr, stats.samples), (0, false, 4));
    let mut zero = lit.clone();
    zero.environment.bloom = Bloom { enabled: true, intensity: 0.0, ..Bloom::default() };
    let (hdr_frame, stats) = gpu.render(&mut renderer, &zero);
    assert!(stats.hdr);
    let differing = before.chunks(4).zip(hdr_frame.chunks(4)).filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 3)).count();
    assert!(differing * 100 < 3 * (W * H) as usize, "{differing} pixels differ");

    // --- Glass over a patterned panel. --------------------------------------------------------
    let panel = Arc::new(RenderMaterial {
        unlit: true,
        base_color: [1.0; 4],
        base_color_texture: Some(Arc::new(RenderTexture::checker(256, 24, [240, 240, 240, 255], [20, 20, 20, 255]))),
        double_sided: true,
        ..RenderMaterial::default()
    });
    // The plane (normal +Z) turned to face the camera (normal −Y), 2 m behind the origin.
    let mut upright = math::IDENTITY;
    upright[5] = 0.0;
    upright[6] = 1.0;
    upright[9] = -1.0;
    upright[10] = 0.0;
    upright[13] = 2.0;
    let background = DrawInstance::new(Arc::new(RenderMesh::plane(12.0)), panel, upright);
    let glass = |ior: f32| Arc::new(RenderMaterial { ior, thickness: 1.0, roughness: 0.0, attenuation_distance: 0.0, ..RenderMaterial::glass() });
    let panel_scene = |material: Option<Arc<RenderMaterial>>| {
        let mut instances = vec![background.clone()];
        if let Some(m) = material {
            instances.push(DrawInstance::new(sphere.clone(), m, math::IDENTITY));
        }
        RenderScene { instances, cameras: vec![camera.clone()], environment: dark_environment(), ..RenderScene::default() }
    };
    let (cx, cy) = pixel_of(&camera, [0.0, 0.0, 0.0]);
    let (ex, _) = pixel_of(&camera, [0.8, -0.0, 0.0]);
    let r = (ex.saturating_sub(cx) as f32 * 0.5) as i32;
    let inside: Vec<(u32, u32)> = (-r..=r)
        .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
        .filter(|(dx, dy)| dx * dx + dy * dy <= r * r)
        .map(|(dx, dy)| ((cx as i32 + dx) as u32, (cy as i32 + dy) as u32))
        .collect();
    assert!(inside.len() > 50, "{} pixels inside", inside.len());
    let (behind, _) = gpu.render(&mut renderer, &panel_scene(None));
    let (air, stats) = gpu.render(&mut renderer, &panel_scene(Some(glass(1.0))));
    assert!(stats.hdr && stats.post_passes >= 2 && stats.warnings.is_empty(), "{stats:?}");
    let (bent, _) = gpu.render(&mut renderer, &panel_scene(Some(glass(1.5))));
    let same = mean_diff(&behind, &air, &inside);
    let shifted = mean_diff(&behind, &bent, &inside);
    eprintln!("glass: IOR 1 differs by {same:.1}, IOR 1.5 by {shifted:.1}");
    dump("glass-behind", &behind);
    dump("glass", &bent);
    assert!(same < 6.0, "IOR 1 should show what is behind: {same}");
    // The sphere acts as a lens over a checker corner: cell edges move, so some pixels flip
    // between black and white (about 5% here; IOR 1 flips none).
    let flipped = inside.iter().filter(|&&(x, y)| (luma(pixel(&behind, x, y)) - luma(pixel(&bent, x, y))).abs() > 100.0).count();
    assert!(shifted > 6.0 && flipped * 100 >= 3 * inside.len(), "IOR 1.5 should bend the pattern: {shifted}, {flipped} of {} flipped", inside.len());
    // Rough glass blurs: fewer hard black-or-white pixels than clear glass.
    let frosted = Arc::new(RenderMaterial { roughness: 0.8, ..(*glass(1.0)).clone() });
    let (blurred, _) = gpu.render(&mut renderer, &panel_scene(Some(frosted)));
    let extremes = |img: &[u8]| inside.iter().filter(|&&(x, y)| !(40.0..215.0).contains(&luma(pixel(img, x, y)))).count();
    assert!(extremes(&blurred) * 2 < extremes(&air), "blur {} vs {}", extremes(&blurred), extremes(&air));
    // Hostile glass parameters are clamped: it draws, with no warnings.
    let hostile = Arc::new(RenderMaterial {
        transmission: 7.0,
        ior: f32::NAN,
        thickness: -3.0,
        attenuation_distance: f32::NAN,
        roughness: f32::INFINITY,
        ..RenderMaterial::glass()
    });
    let (_, stats) = gpu.render(&mut renderer, &panel_scene(Some(hostile)));
    assert!(stats.warnings.is_empty() && stats.instances_drawn == 2, "{stats:?}");
    // Without float targets glass is blended: mostly what is behind, no scene copy.
    let (blended, stats) = gpu.render(&mut ldr, &panel_scene(Some(glass(1.5))));
    assert!(!stats.hdr && stats.post_passes == 0 && stats.warnings.is_empty(), "{stats:?}");
    assert!(mean_diff(&behind, &blended, &inside) < 20.0);

    // --- Anti-aliasing: edge pixels get in-between values with it, and not without. -----------
    let white = Arc::new(RenderMaterial { unlit: true, ..RenderMaterial::color([1.0; 4], 0.0, 1.0) });
    let mut turned = math::IDENTITY;
    let (s, c) = (0.35f32.det_sin(), 0.35f32.det_cos());
    turned[0] = c;
    turned[1] = 0.0;
    turned[2] = s;
    turned[8] = -s;
    turned[10] = c;
    let edges = RenderScene {
        instances: vec![DrawInstance::new(Arc::new(RenderMesh::cuboid([0.6, 0.6, 0.6])), white, turned)],
        cameras: vec![RenderCamera { clear_color: [0.0, 0.0, 0.0, 1.0], ..camera.clone() }],
        environment: dark_environment(),
        ..RenderScene::default()
    };
    let between = |img: &[u8]| img.chunks(4).filter(|p| (30..225).contains(&p[0])).count();
    let mut counts = Vec::new();
    for aa in [AntiAliasing::Off, AntiAliasing::Msaa, AntiAliasing::Fxaa, AntiAliasing::MsaaFxaa, AntiAliasing::Auto] {
        let mut r = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { antialiasing: aa, ..RendererSettings::default() });
        let (img, stats) = gpu.render(&mut r, &edges);
        counts.push((aa, between(&img), stats.samples, stats.fxaa));
    }
    eprintln!("anti-aliasing (mode, in-between pixels, samples, fxaa): {counts:?}");
    assert!(counts[0].1 <= 2 && counts[0].2 == 1 && !counts[0].3, "off {counts:?}");
    for c in &counts[1..] {
        assert!(c.1 >= 20, "{counts:?}");
    }
    assert_eq!((counts[1].2, counts[2].2, counts[2].3, counts[4].2), (4, 1, true, 4));
    // FXAA on the HDR path too (after the composite).
    let mut fx = GameRenderer::new(&gpu.device, &gpu.queue, RendererSettings { antialiasing: AntiAliasing::Fxaa, ..RendererSettings::default() });
    let mut bloom_edges = edges.clone();
    bloom_edges.environment.bloom = Bloom { enabled: true, threshold: 5.0, ..Bloom::default() };
    let (img, stats) = gpu.render(&mut fx, &bloom_edges);
    assert!(stats.hdr && stats.fxaa && between(&img) >= 20, "{stats:?}");

    dump("metal-env", &sky);
    dump("bloom", &on);
    dump("glass-frosted", &blurred);
}

/// `GAME_RENDER_DUMP=<dir>`: writes `img` (W × H RGBA8) as `<dir>/game-render-<name>.ppm`.
fn dump(name: &str, img: &[u8]) {
    if let Some(dir) = std::env::var_os("GAME_RENDER_DUMP") {
        let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
        for px in img.chunks(4) {
            ppm.extend_from_slice(&px[..3]);
        }
        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("game-render-{name}.ppm")), ppm);
    }
}
