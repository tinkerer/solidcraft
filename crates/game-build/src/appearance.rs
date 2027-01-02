//! A baked part's look: the appearance its design gives it and the image maps a render setup
//! puts on it, turned into a game material (`materials/<id>.json`) with its textures
//! (`materials/textures/…`) for the bundle.
//!
//! What comes over from the design:
//! - the body's assigned look (its own, else its component's): sRGB colour, opacity, the PBR
//!   metallic, roughness and index of refraction when the look has them, and its glow;
//! - a look imported with the body (a STEP colour) when no material of the design stands above it;
//! - the image maps of the render setup named `Game` (the one Play mode's view shows), else of
//!   the first other setup by name that maps the body: base colour, OpenGL normal, roughness and
//!   metallic, with their planar projection at the setup's physical repeat.
//!
//! A look that only comes from the body's physical material is left out: such parts are drawn
//! as before, by their CAD material's name. Face looks are not carried (the part takes its body
//! look), and the index of refraction is recorded but has no game-material field.
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

use image::{DynamicImage, ImageEncoder, ImageReader, Limits};
use serde_json::json;
use sha2::{Digest, Sha256};
use solidcraft_engine::Session;
use solidcraft_engine::doc::appearance::{AppearanceTarget, Look};
use solidcraft_engine::io::SurfacePlan;
use solidcraft_game_core::{BakedAppearance, BakedGlow, BakedPlanarMapping, BakedTextureMap};
use solidcraft_game_material::{AlphaMode, ColorSpace, GameMaterial, PbrSurface, Rgba, TextureRef, UvMapping, UvProjection};

/// The render setup whose maps a game bakes first: the one Play mode's view shows.
pub const GAME_SETUP: &str = "Game";
/// The widest or tallest map a bake takes, as a design may hold (`MAX_TEXTURE_EDGE`).
pub const MAX_MAP_EDGE: u32 = 1024;
/// The largest encoded map a bake reads, as a design may hold (16 MiB).
pub const MAX_MAP_BYTES: usize = 16 << 20;
/// The most distinct images one bake writes, as a design may hold (`MAX_TEXTURE_RESOURCES`).
pub const MAX_MAPS_PER_BAKE: usize = 32;
/// Where the generated materials' images go in the bundle.
pub const TEXTURE_FOLDER: &str = "materials/textures";

/// The map roles a look can have, in the order they are written.
pub const ROLES: [&str; 4] = ["base_color", "normal_open_gl", "roughness", "metallic"];

/// The image maps of the design's render setups, by the body placement they map: `Game` first,
/// then the others by name, the first setup to map a placement winning.
pub struct SurfaceIndex {
    by_target: HashMap<(String, u64, Vec<u64>), SurfacePlan>,
}

impl SurfaceIndex {
    pub fn new(session: &Session, warnings: &mut Vec<String>) -> SurfaceIndex {
        let mut by_target = HashMap::new();
        let setups = &session.doc.render.setups;
        let names = std::iter::once(GAME_SETUP.to_owned())
            .filter(|n| setups.contains_key(n))
            .chain(setups.iter().filter(|(n, s)| n.as_str() != GAME_SETUP && !s.surfaces.is_empty()).map(|(n, _)| n.clone()));
        for name in names {
            let (plans, w) = session.surface_plans(&name);
            warnings.extend(w);
            for plan in plans {
                by_target.entry((plan.definition.clone(), plan.component, plan.path.clone())).or_insert(plan);
            }
        }
        SurfaceIndex { by_target }
    }

    /// The maps of the body `definition` of `component`, placed by `path` (occurrence ids from
    /// the top, empty for the design's own bodies).
    pub fn find(&self, definition: &str, component: u64, path: &[u64]) -> Option<&SurfacePlan> {
        self.by_target.get(&(definition.to_owned(), component, path.to_vec())).or_else(|| {
            // A placement named by another path: the body's only placement with maps.
            let mut same = self.by_target.iter().filter(|((d, c, _), _)| d == definition && *c == component);
            let first = same.next()?;
            same.next().is_none().then_some(first.1)
        })
    }
}

/// One body's look, before it is made a game material.
#[derive(Debug, Clone)]
pub struct BodyLook {
    pub look: Look,
    /// The body's maps and their projection in the part's frame (metres).
    pub surface: Option<(SurfacePlan, BakedPlanarMapping)>,
    /// The body has face looks, which are not carried.
    pub face_looks: bool,
}

/// The look `body` has in its design, when it has one of its own (see the module's notes);
/// `None` when it only has its material's look, or none.
pub fn body_look(session: &Session, state: &solidcraft_engine::doc::ModelState, body: &solidcraft_engine::doc::ModelBody) -> Option<Look> {
    let chain = session.doc.appearance_chain(state, AppearanceTarget::Body(&body.name)).ok()?;
    if let Some(look) = chain.body.or(chain.component) {
        return Some(look);
    }
    if chain.material.is_some() {
        return None;
    }
    // No step of the chain: a colour the body was imported with, if any.
    session.doc.model_display_look(body)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The first 16 hex digits of a design image's SHA-256, for its file name: only hex digits are
/// kept, so a name always stays a plain file name.
fn short(sha: &str) -> String {
    let clean: String = sha.chars().filter(char::is_ascii_hexdigit).take(16).collect::<String>().to_ascii_lowercase();
    if clean.is_empty() { "image".into() } else { clean }
}

/// Decodes a design image (PNG or JPEG) within the bake's limits.
pub fn decode_map(bytes: &[u8]) -> Result<DynamicImage, String> {
    if bytes.is_empty() || bytes.len() > MAX_MAP_BYTES {
        return Err(format!("the image is empty or larger than {} MiB", MAX_MAP_BYTES >> 20));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    match reader.format() {
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg) => {}
        _ => return Err("the image is not a PNG or JPEG".into()),
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_MAP_EDGE);
    limits.max_image_height = Some(MAX_MAP_EDGE);
    limits.max_alloc = Some(64 << 20);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?;
    if img.width() == 0 || img.height() == 0 || img.width() > MAX_MAP_EDGE || img.height() > MAX_MAP_EDGE {
        return Err(format!("{} × {} pixels is not within 1..={MAX_MAP_EDGE} a side", img.width(), img.height()));
    }
    Ok(img)
}

fn encode_png(data: &[u8], w: u32, h: u32, color: image::ExtendedColorType) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(data, w, h, color).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Roughness in green and metallic in blue, as game materials take them. A missing map's channel
/// is white, so the surface's constant stands alone; a metallic map of another size is sampled
/// at the nearest pixel.
fn pack_metallic_roughness(roughness: Option<&DynamicImage>, metallic: Option<&DynamicImage>) -> Result<Vec<u8>, String> {
    let (r, m) = (roughness.map(DynamicImage::to_luma8), metallic.map(DynamicImage::to_luma8));
    let (w, h) = match (&r, &m) {
        (Some(r), _) => r.dimensions(),
        (None, Some(m)) => m.dimensions(),
        (None, None) => return Err("no roughness or metallic map".into()),
    };
    let sample = |img: &Option<image::GrayImage>, x: u32, y: u32| {
        img.as_ref().map_or(255, |i| {
            let (iw, ih) = i.dimensions();
            let sx = (u64::from(x) * u64::from(iw) / u64::from(w.max(1))) as u32;
            let sy = (u64::from(y) * u64::from(ih) / u64::from(h.max(1))) as u32;
            i.get_pixel_checked(sx.min(iw.saturating_sub(1)), sy.min(ih.saturating_sub(1))).map_or(255, |p| p.0[0])
        })
    };
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[255, sample(&r, x, y), sample(&m, x, y), 255]);
        }
    }
    encode_png(&rgba, w, h, image::ExtendedColorType::Rgba8)
}

/// What a part's look becomes in the bundle.
#[derive(Debug, Clone)]
pub struct MadeMaterial {
    pub appearance: BakedAppearance,
    pub material: GameMaterial,
    /// Bundle files: the material's JSON and its images.
    pub files: BTreeMap<String, Vec<u8>>,
}

/// Makes the game material of a body's look: its PBR scalars, its maps as textures and their
/// planar projection. `cad_material` is the part's engineering material, kept so the physical
/// side stays what it was. Maps that cannot be read are left out with a warning; `images` counts
/// the distinct design images this bake has written so far (at most [`MAX_MAPS_PER_BAKE`]).
pub fn make_material(
    look: &BodyLook,
    cad_material: Option<&str>,
    images: &mut Vec<String>,
    warnings: &mut Vec<String>,
    part: &str,
) -> Result<MadeMaterial, String> {
    let l = &look.look;
    let opacity = if l.opacity.is_finite() { l.opacity.clamp(0.0, 1.0) } else { 1.0 };
    let pbr = l.pbr;
    let mut appearance = BakedAppearance {
        material: String::new(),
        name: l.name.chars().take(256).collect(),
        color: l.color,
        opacity,
        metallic: pbr.map(|p| p.metallic()),
        roughness: pbr.map(|p| p.roughness()),
        dielectric_ior: pbr.map(|p| p.dielectric_ior()),
        emissive: l.emissive.map(|e| BakedGlow { color: e.color(), strength: e.strength() }),
        maps: Vec::new(),
        mapping: None,
        normal_strength: 1.0,
        source: String::new(),
    };
    let mut files = BTreeMap::new();
    let mut decoded: BTreeMap<&str, DynamicImage> = BTreeMap::new();
    if let Some((plan, mapping)) = &look.surface {
        appearance.source = plan.setup.chars().take(256).collect();
        appearance.normal_strength = if plan.normal_strength.is_finite() { plan.normal_strength.clamp(0.0, 1.0) } else { 1.0 };
        for (role, map) in ROLES.into_iter().zip([&plan.base_color, &plan.normal, &plan.roughness, &plan.metallic]) {
            let Some(map) = map else { continue };
            let name = short(&map.sha256);
            if !images.contains(&name) && images.len() >= MAX_MAPS_PER_BAKE {
                warnings.push(format!("part {part:?}: its {role} map is left out: the design has more than {MAX_MAPS_PER_BAKE} images"));
                continue;
            }
            let img = match decode_map(&map.bytes) {
                Ok(img) => img,
                Err(e) => {
                    warnings.push(format!("part {part:?}: its {role} map is left out: {e}"));
                    continue;
                }
            };
            let (w, h) = (img.width(), img.height());
            let png = match role {
                "base_color" => encode_png(img.to_rgba8().as_raw(), w, h, image::ExtendedColorType::Rgba8),
                "normal_open_gl" => encode_png(img.to_rgb8().as_raw(), w, h, image::ExtendedColorType::Rgb8),
                _ => encode_png(img.to_luma8().as_raw(), w, h, image::ExtendedColorType::L8),
            };
            let png = match png {
                Ok(png) => png,
                Err(e) => {
                    warnings.push(format!("part {part:?}: its {role} map is left out: {e}"));
                    continue;
                }
            };
            if !images.contains(&name) {
                images.push(name.clone());
            }
            let path = format!("{TEXTURE_FOLDER}/{name}.png");
            files.insert(path.clone(), png);
            appearance.maps.push(BakedTextureMap { role: role.into(), path, sha256: map.sha256.chars().take(128).collect() });
            decoded.insert(role, img);
        }
        if !appearance.maps.is_empty() {
            appearance.mapping = Some(*mapping);
        }
    }

    // The game material: the look's constants, and each map replacing its constant as the
    // design's renderer does (a colour map replaces the colour, a roughness map the roughness).
    let mut surface = PbrSurface {
        base_color: Rgba::from_srgb8(l.color, opacity as f32),
        metallic: appearance.metallic.unwrap_or(0.0) as f32,
        roughness: appearance.roughness.unwrap_or(0.5) as f32,
        normal_strength: appearance.normal_strength as f32,
        alpha_mode: if opacity < 1.0 { AlphaMode::Blend } else { AlphaMode::Opaque },
        ..PbrSurface::default()
    };
    if let Some(g) = appearance.emissive {
        let c = Rgba::from_srgb8(g.color, 1.0).0;
        surface.emission = [c[0], c[1], c[2]];
        surface.emission_strength = g.strength as f32;
    }
    let mut textures = BTreeMap::new();
    let path_of = |role: &str| appearance.maps.iter().find(|m| m.role == role).map(|m| m.path.clone());
    if let Some(path) = path_of("base_color") {
        surface.base_color = Rgba([1.0, 1.0, 1.0, opacity as f32]);
        surface.base_color_map = Some("base_color".into());
        textures.insert("base_color".to_owned(), TextureRef::file(&path, ColorSpace::Srgb));
    }
    if let Some(path) = path_of("normal_open_gl") {
        surface.normal_map = Some("normal".into());
        textures.insert("normal".to_owned(), TextureRef::file(&path, ColorSpace::Linear));
    }
    let (rough, metal) = (decoded.get("roughness"), decoded.get("metallic"));
    if rough.is_some() || metal.is_some() {
        match pack_metallic_roughness(rough, metal) {
            Ok(png) => {
                let name = |role: &str| appearance.maps.iter().find(|m| m.role == role).map_or("none".into(), |m| short(&m.sha256));
                let path = format!("{TEXTURE_FOLDER}/{}-{}-mr.png", name("roughness"), name("metallic"));
                files.insert(path.clone(), png);
                if rough.is_some() {
                    surface.roughness = 1.0;
                }
                if metal.is_some() {
                    surface.metallic = 1.0;
                }
                surface.metallic_roughness_map = Some("metallic_roughness".into());
                textures.insert("metallic_roughness".to_owned(), TextureRef::file(&path, ColorSpace::Linear));
            }
            Err(e) => warnings.push(format!("part {part:?}: its roughness and metallic maps are left out: {e}")),
        }
    }
    let uv = appearance.mapping.map(|m| {
        let f = |a: [f64; 3]| a.map(|c| c as f32);
        let v = if m.flip_v { m.v.map(|c| -c) } else { m.v };
        UvMapping::new(UvProjection::Planar { origin: f(m.origin), u_axis: f(m.u), v_axis: f(v) })
    });
    let mut description = format!("The design's look {:?}", appearance.name);
    if !appearance.maps.is_empty() {
        description.push_str(&format!(", with the image maps of its render setup {:?}", appearance.source));
    }
    let mut material = GameMaterial {
        id: String::new(),
        name: appearance.name.clone(),
        description,
        cad_material: cad_material.map(str::to_owned).filter(|c| c.len() <= 256),
        physical: None,
        surface,
        textures,
        shader: Default::default(),
        uv,
    };
    // Identical looks (with the same maps, projection and CAD material) share one material.
    let key = serde_json::to_vec(&json!({"material": material, "appearance": appearance})).map_err(|e| e.to_string())?;
    let id = format!("cad-{}", hex(&Sha256::digest(&key)).chars().take(16).collect::<String>());
    material.id.clone_from(&id);
    appearance.material = id.clone();
    material.validate().map_err(|e| e.to_string())?;
    appearance.validate().map_err(|e| e.to_string())?;
    let text = material.to_json().map_err(|e| e.to_string())?;
    files.insert(format!("materials/{id}.json"), text.into_bytes());
    Ok(MadeMaterial { appearance, material, files })
}
