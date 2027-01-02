//! A game's materials as the game renderer draws them.
//!
//! Material ids come from, in order: the bundle's `materials/<id>.json` files (a
//! `game_material::GameMaterial`); game-material's starter library (`steel`, `rubber`, …);
//! a `#rrggbb` id (that sRGB colour, plastic-like); any other id (a stable palette colour, the
//! same one the flat renderer uses). Textures are procedural patterns (generated here) or PNG
//! files of the bundle (decoded here, at most [`MAX_TEXTURE_SIDE`] a side).
//!
//! Shader-graph and hand-written WGSL materials are drawn with their PBR surface (and, when it
//! has no colour map, their first colour texture); the game renderer's custom-shader contract
//! is a different function signature, so they are reported. A material's UV mapping fills the
//! UVs of meshes baked without them ([`uv_mappings`]).
//!
//! A part whose design gives it a look of its own carries it as `BakedPart::appearance`, and the
//! build writes it as a material file (`materials/cad-….json`, images under
//! `materials/textures/`): a part with no material component is drawn with it ([`part_material`]).
use std::collections::BTreeMap;
use std::sync::Arc;

use game_core::Component;
use game_material::{AlphaMode, ColorSpace, GameMaterial, ShaderSource, TextureRef, TextureSource, UvMapping, Wrap};
use game_render::{RenderMaterial, RenderTexture};

use crate::bundle::Bundle;
use crate::frame::{object_color, parse_hex};

/// The largest texture side the player decodes or generates.
pub const MAX_TEXTURE_SIDE: u32 = 4096;

/// sRGB 0..1 to linear.
fn linear(c: f32) -> f32 {
    game_material::srgb_to_linear((c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// A plain material of one sRGB colour.
pub fn color_material(name: &str, srgb: [f32; 4]) -> RenderMaterial {
    RenderMaterial { name: name.to_owned(), ..RenderMaterial::color([linear(srgb[0]), linear(srgb[1]), linear(srgb[2]), srgb[3]], 0.0, 0.55) }
}

fn render_color_space(c: ColorSpace) -> game_render::ColorSpace {
    match c {
        ColorSpace::Srgb => game_render::ColorSpace::Srgb,
        ColorSpace::Linear => game_render::ColorSpace::Linear,
    }
}

/// Decodes a PNG into RGBA8 (grey, grey-alpha and RGB are widened; 16-bit is narrowed).
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w == 0 || h == 0 || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
        return Err(format!("{w} × {h} pixels is not within 1..={MAX_TEXTURE_SIDE} a side"));
    }
    let size = reader.output_buffer_size().ok_or("the image is too large")?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let data = buf.get(..frame.buffer_size()).ok_or("short image data")?;
    let pixels = (w as usize) * (h as usize);
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().flat_map(|&[g, a]| [g, g, g, a]).collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("an indexed image was not expanded".into()),
    };
    if rgba.len() != pixels * 4 {
        return Err("the image data does not match its size".into());
    }
    Ok((w, h, rgba))
}

/// One texture of a material, or why it cannot be had.
fn texture(bundle: &Bundle, r: &TextureRef) -> Result<Arc<RenderTexture>, String> {
    let (w, h, rgba) = match &r.source {
        TextureSource::Procedural { pattern, size } => {
            let img = pattern.generate((*size).min(MAX_TEXTURE_SIDE)).map_err(|e| e.to_string())?;
            (img.width, img.height, img.pixels)
        }
        TextureSource::File { path } => {
            let bytes = bundle.files.get(path.as_str()).ok_or_else(|| format!("the bundle has no {path}"))?;
            if !path.to_ascii_lowercase().ends_with(".png") {
                return Err(format!("{path}: the player reads PNG textures"));
            }
            decode_png(bytes).map_err(|e| format!("{path}: {e}"))?
        }
    };
    RenderTexture::new(w, h, rgba, render_color_space(r.color_space)).map(Arc::new).map_err(|e| e.to_string())
}

/// A game material as the renderer's material; problems (a missing texture, a custom shader)
/// are added to `warnings` and the rest of the material is kept.
pub fn to_render(bundle: &Bundle, m: &GameMaterial, warnings: &mut Vec<String>) -> RenderMaterial {
    let s = &m.surface;
    let mut tex = |name: &Option<String>| -> Option<Arc<RenderTexture>> {
        let name = name.as_deref()?;
        let Some(r) = m.textures.get(name) else {
            warnings.push(format!("material {}: no texture {name:?} in its set", m.id));
            return None;
        };
        texture(bundle, r).map_err(|e| warnings.push(format!("material {}: {e}", m.id))).ok()
    };
    // A shader-graph or WGSL material is drawn as its PBR surface; when that surface has no
    // colour map, its first colour texture stands in (the pattern the graph paints with).
    let stand_in = (s.base_color_map.is_none() && !matches!(m.shader, ShaderSource::Pbr))
        .then(|| m.textures.iter().find(|(_, r)| r.color_space == ColorSpace::Srgb).map(|(n, _)| n.clone()))
        .flatten();
    let base_map = s.base_color_map.clone().or(stand_in);
    let base_color_texture = tex(&base_map);
    let metallic_roughness_texture = tex(&s.metallic_roughness_map);
    let normal_texture = tex(&s.normal_map);
    let emissive_texture = tex(&s.emission_map);
    // The sampler and UV transform of the base colour map stand for the material's.
    let first = base_map.as_deref().and_then(|n| m.textures.get(n));
    let (wrap, nearest, uv_transform) = match first {
        Some(r) => {
            let wrap = match r.sampler.wrap_u {
                Wrap::Repeat => game_render::Wrap::Repeat,
                Wrap::MirrorRepeat => game_render::Wrap::Mirror,
                Wrap::ClampToEdge => game_render::Wrap::Clamp,
            };
            let nearest = matches!(r.sampler.mag_filter, game_material::Filter::Nearest);
            let t = &r.transform;
            (wrap, nearest, [t.scale[0], t.scale[1], t.offset[0], t.offset[1]])
        }
        None => (game_render::Wrap::Repeat, false, [1.0, 1.0, 0.0, 0.0]),
    };
    if !matches!(m.shader, ShaderSource::Pbr) {
        warnings
            .push(format!("material {}: its shader graph or WGSL is drawn as its PBR surface (and its first colour texture) in the player", m.id));
    }
    let k = s.emission_strength;
    RenderMaterial {
        name: m.id.clone(),
        base_color: s.base_color.0,
        metallic: s.metallic,
        roughness: s.roughness,
        emissive: [s.emission[0] * k, s.emission[1] * k, s.emission[2] * k],
        normal_scale: s.normal_strength,
        alpha: match s.alpha_mode {
            AlphaMode::Opaque => game_render::AlphaMode::Opaque,
            AlphaMode::Mask { cutoff } => game_render::AlphaMode::Mask { cutoff },
            AlphaMode::Blend => game_render::AlphaMode::Blend,
        },
        double_sided: s.double_sided,
        unlit: false,
        uv_transform,
        wrap,
        nearest,
        base_color_texture,
        metallic_roughness_texture,
        normal_texture,
        emissive_texture,
        custom: None,
    }
}

/// Every material id the game's objects and prefabs name, and the CAD material names of its
/// baked parts.
pub fn referenced_ids(bundle: &Bundle) -> Vec<String> {
    let mut ids = std::collections::BTreeSet::new();
    let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
    for o in objects {
        for c in &o.components {
            if let Component::Material(m) = c {
                ids.insert(m.id.clone());
                ids.extend(m.face_overrides.iter().map(|(_, id)| id.clone()));
            }
        }
    }
    for (_, model) in bundle.models() {
        ids.extend(model.parts.iter().filter_map(|p| p.cad_material.clone()));
        ids.extend(model.parts.iter().filter_map(|p| p.appearance.as_ref().map(|a| a.material.clone())));
    }
    ids.into_iter().collect()
}

/// The material a part is drawn with: the game's own (`authored`, the object's material
/// component) wins; else the game material the build made of the part's look in its design
/// (`BakedPart::appearance`); else the one named as its CAD material.
pub fn part_material<'a>(authored: Option<&'a str>, part: &'a game_core::BakedPart) -> Option<&'a str> {
    authored.or(part.appearance.as_ref().map(|a| a.material.as_str())).or(part.cad_material.as_deref())
}

/// The game's material definitions by id: its `materials/*.json` files, then the starter
/// library's for the ids its objects name that no file defines.
pub fn definitions(bundle: &Bundle, warnings: &mut Vec<String>) -> BTreeMap<String, GameMaterial> {
    let mut out = BTreeMap::new();
    for (path, bytes) in bundle.files.iter().filter(|(p, _)| p.starts_with("materials/") && p.ends_with(".json")) {
        let parsed = std::str::from_utf8(bytes).map_err(|e| e.to_string()).and_then(|t| GameMaterial::from_json(t).map_err(|e| e.to_string()));
        match parsed {
            Ok(m) => {
                out.insert(m.id.clone(), m);
            }
            Err(e) => warnings.push(format!("{path}: {e}")),
        }
    }
    for id in referenced_ids(bundle) {
        if !out.contains_key(&id)
            && let Some(Ok(m)) = game_material::starter_material(&id)
        {
            out.insert(id, m);
        }
    }
    out
}

/// How each material that has one wants its meshes' UVs filled (the build step leaves meshes
/// without UVs, so the player fills them when it prepares a mesh, from the material the part is
/// drawn with: see [`part_material`]).
pub fn uv_mappings(bundle: &Bundle) -> BTreeMap<String, UvMapping> {
    definitions(bundle, &mut Vec::new()).into_iter().filter_map(|(id, m)| Some((id, m.uv?))).collect()
}

/// The game's materials by id, as the renderer draws them: its definitions (see
/// [`definitions`]), then colours for the ids its objects name that nothing defines. Warnings say
/// what could not be read.
pub fn game_materials(bundle: &Bundle, warnings: &mut Vec<String>) -> BTreeMap<String, Arc<RenderMaterial>> {
    let mut out = BTreeMap::new();
    for (id, m) in definitions(bundle, warnings) {
        let r = to_render(bundle, &m, warnings);
        out.insert(id, Arc::new(r));
    }
    for id in referenced_ids(bundle) {
        if out.contains_key(&id) {
            continue;
        }
        let srgb = parse_hex(&id).unwrap_or_else(|| {
            let probe = game_core::GameObject::new(game_core::ObjectId(1), "probe")
                .with(Component::Material(game_core::MaterialRef { id: id.clone(), ..Default::default() }));
            object_color(&probe)
        });
        out.insert(id.clone(), Arc::new(color_material(&id, srgb)));
    }
    out
}
