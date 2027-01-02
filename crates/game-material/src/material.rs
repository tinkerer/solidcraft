//! A game material: one JSON file (`materials/<id>.json` in a game) holding the physical
//! material, the PBR surface, the texture set, the shader and the UV mapping, and its
//! compilation to WGSL for the renderer.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::graph::{ShaderGraph, surface_graph};
use crate::wgsl::{INTERFACE_VERSION, MAX_TEXTURES, SURFACE_INTERFACE, compile_custom, sampler_binding, texture_binding, valid_texture_name};
use crate::{AlphaMode, MaterialError, PbrSurface, PhysicalMaterial, Result, TextureRef, UvMapping};

/// The largest material file.
pub const MAX_MATERIAL_JSON: usize = 1024 * 1024;

/// How the surface is shaded.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShaderSource {
    /// The PBR surface as it is.
    #[default]
    Pbr,
    /// A shader graph; outputs it leaves unconnected take the PBR surface's values.
    Graph { graph: ShaderGraph },
    /// Hand-written WGSL defining `sc_material` (see [`crate::wgsl`]).
    Wgsl { source: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameMaterial {
    /// Lower-case letters, digits, `-` and `_`; the file name without `.json`.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The CAD material this stands for: the physical material comes from it unless
    /// `physical` is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cad_material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical: Option<PhysicalMaterial>,
    #[serde(default)]
    pub surface: PbrSurface,
    /// The texture set, by name (the names maps, graphs and WGSL use). Slot order is name order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub textures: BTreeMap<String, TextureRef>,
    #[serde(default)]
    pub shader: ShaderSource,
    /// How the build step fills the UVs of meshes that use this material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<UvMapping>,
}

/// One texture the renderer binds for a material.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureBinding {
    pub name: String,
    pub slot: u32,
    /// In [`crate::wgsl::MATERIAL_GROUP`].
    pub texture_binding: u32,
    pub sampler_binding: u32,
    pub texture: TextureRef,
}

/// What the renderer needs to draw a material.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledMaterial {
    pub id: String,
    /// Material code defining `sc_material`, to follow [`SURFACE_INTERFACE`] in a fragment
    /// shader. Already validated with naga.
    pub wgsl: String,
    pub textures: Vec<TextureBinding>,
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
    /// [`crate::wgsl::INTERFACE_VERSION`] it was compiled against.
    pub interface_version: u32,
}

impl CompiledMaterial {
    /// The interface structs and the material code together.
    pub fn full_source(&self) -> String {
        format!("{SURFACE_INTERFACE}{}", self.wgsl)
    }
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

impl GameMaterial {
    /// A plain PBR material.
    pub fn new(id: &str, name: &str, surface: PbrSurface) -> Self {
        GameMaterial {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            cad_material: None,
            physical: None,
            surface,
            textures: BTreeMap::new(),
            shader: ShaderSource::Pbr,
            uv: None,
        }
    }

    /// Reads and validates a material file.
    pub fn from_json(json: &str) -> Result<Self> {
        if json.len() > MAX_MATERIAL_JSON {
            return Err(MaterialError::TooLarge { what: "material JSON", size: json.len(), max: MAX_MATERIAL_JSON });
        }
        let m: GameMaterial = serde_json::from_str(json).map_err(|e| MaterialError::Json(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(|e| MaterialError::Json(e.to_string()))
    }

    /// The physical material: as given, else from the CAD material name, else the default.
    pub fn physical(&self) -> PhysicalMaterial {
        self.physical.unwrap_or_else(|| PhysicalMaterial::from_cad(self.cad_material.as_deref(), None))
    }

    /// Everything but the shader code (see [`GameMaterial::compile`] for that).
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(MaterialError::Invalid(format!("material id {:?} is not 1 to 64 of a-z, 0-9, '-', '_'", self.id)));
        }
        if self.name.len() > 256 || self.description.len() > 4096 {
            return Err(MaterialError::Invalid("a material's name or description is too long".into()));
        }
        if let Some(c) = &self.cad_material
            && c.len() > 256
        {
            return Err(MaterialError::Invalid("the CAD material name is too long".into()));
        }
        if let Some(p) = &self.physical {
            p.validate()?;
        }
        self.surface.validate()?;
        if self.textures.len() > MAX_TEXTURES {
            return Err(MaterialError::TooLarge { what: "material textures", size: self.textures.len(), max: MAX_TEXTURES });
        }
        for (name, t) in &self.textures {
            if !valid_texture_name(name) {
                return Err(MaterialError::Invalid(format!("texture name {name:?} is not 1 to 32 of a-z, 0-9, '_' starting with a letter")));
            }
            t.validate().map_err(|e| MaterialError::Invalid(format!("texture {name:?}: {e}")))?;
        }
        if let Some(missing) = self.surface.maps().find(|m| !self.textures.contains_key(*m)) {
            return Err(MaterialError::Invalid(format!("the surface uses texture {missing:?}, which is not in the texture set")));
        }
        if let Some(uv) = &self.uv {
            uv.validate()?;
        }
        Ok(())
    }

    /// Validates and compiles to WGSL (checked with naga).
    pub fn compile(&self) -> Result<CompiledMaterial> {
        self.validate()?;
        let wgsl = match &self.shader {
            ShaderSource::Pbr => surface_graph(&self.surface).compile(&self.surface, &self.textures)?.wgsl,
            ShaderSource::Graph { graph } => graph.compile(&self.surface, &self.textures)?.wgsl,
            ShaderSource::Wgsl { source } => {
                let names: Vec<String> = self.textures.keys().cloned().collect();
                compile_custom(source, &names)?
            }
        };
        let textures = self
            .textures
            .iter()
            .enumerate()
            .map(|(i, (name, t))| {
                let slot = i as u32;
                TextureBinding {
                    name: name.clone(),
                    slot,
                    texture_binding: texture_binding(slot),
                    sampler_binding: sampler_binding(slot),
                    texture: t.clone(),
                }
            })
            .collect();
        Ok(CompiledMaterial {
            id: self.id.clone(),
            wgsl,
            textures,
            alpha_mode: self.surface.alpha_mode,
            double_sided: self.surface.double_sided,
            interface_version: INTERFACE_VERSION,
        })
    }
}

/// The starter library's files: (id, JSON).
const STARTERS: &[(&str, &str)] = &[
    ("brick", include_str!("../materials/brick.json")),
    ("camo", include_str!("../materials/camo.json")),
    ("concrete", include_str!("../materials/concrete.json")),
    ("energy-field", include_str!("../materials/energy-field.json")),
    ("glass", include_str!("../materials/glass.json")),
    ("painted-steel", include_str!("../materials/painted-steel.json")),
    ("rubber", include_str!("../materials/rubber.json")),
    ("steel", include_str!("../materials/steel.json")),
    ("wood", include_str!("../materials/wood.json")),
];

/// The starter materials (steel, painted steel, rubber, glass, wood, brick, concrete, camo and
/// an energy field), each with its error if it failed to load.
pub fn starter_materials() -> Vec<Result<GameMaterial>> {
    STARTERS.iter().map(|(_, json)| GameMaterial::from_json(json)).collect()
}

/// One starter material by id.
pub fn starter_material(id: &str) -> Option<Result<GameMaterial>> {
    STARTERS.iter().find(|(k, _)| *k == id).map(|(_, json)| GameMaterial::from_json(json))
}

/// The starter materials' ids and JSON, to copy into a new game's `materials/`.
pub fn starter_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    STARTERS.iter().copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ShaderGraph, TextureSource};

    #[test]
    fn every_starter_material_loads_compiles_and_generates_its_textures() {
        let all = starter_materials();
        assert_eq!(all.len(), 9);
        for m in all {
            let m = m.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(starter_material(&m.id).map(|r| r.is_ok()), Some(true));
            let c = m.compile().unwrap_or_else(|e| panic!("{}: {e}", m.id));
            assert!(c.wgsl.contains("fn sc_material"), "{}", m.id);
            assert!(m.physical().validate().is_ok());
            for b in &c.textures {
                if let TextureSource::Procedural { pattern, .. } = &b.texture.source {
                    // Small, to keep the test quick; the size does not change the pattern.
                    assert!(pattern.generate(32).is_ok(), "{} {}", m.id, b.name);
                }
            }
            // A file survives a save and load unchanged.
            let again = m.to_json().and_then(|j| GameMaterial::from_json(&j)).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(again, m);
        }
    }

    #[test]
    fn starters_are_physically_what_their_cad_material_is() {
        let density = |id: &str| starter_material(id).and_then(|r| r.ok()).map(|m| m.physical().density).unwrap_or(0.0);
        assert!((density("steel") - 7850.0).abs() < 1e-9);
        assert!((density("camo") - 7850.0).abs() < 1e-9);
        assert!((density("wood") - 750.0).abs() < 1e-9);
        assert!((density("glass") - 2500.0).abs() < 1e-9);
        assert!((density("brick") - 1900.0).abs() < 1e-9);
        assert!((density("energy-field") - 1.0).abs() < 1e-9);
    }

    #[test]
    fn texture_slots_follow_name_order() {
        let m = starter_material("brick").and_then(|r| r.ok()).unwrap_or_else(|| GameMaterial::new("x", "x", PbrSurface::default()));
        let c = m.compile().unwrap_or_else(|e| panic!("{e}"));
        let names: Vec<(&str, u32, u32)> = c.textures.iter().map(|t| (t.name.as_str(), t.texture_binding, t.sampler_binding)).collect();
        assert_eq!(names, vec![("bricks", 0, 1), ("bricks_normal", 2, 3)]);
        assert!(c.full_source().starts_with("struct ScSurfaceIn"));
    }

    #[test]
    fn hostile_material_files_are_refused() {
        let base = GameMaterial::new("ok", "OK", PbrSurface::default());
        assert!(base.compile().is_ok());
        let cases: Vec<GameMaterial> = vec![
            GameMaterial { id: "Bad Id".into(), ..base.clone() },
            GameMaterial { surface: PbrSurface { base_color_map: Some("missing".into()), ..PbrSurface::default() }, ..base.clone() },
            GameMaterial { physical: Some(PhysicalMaterial { density: -1.0, ..PhysicalMaterial::DEFAULT }), ..base.clone() },
            GameMaterial {
                textures: [("Bad".to_string(), TextureRef::file("a.png", crate::ColorSpace::Srgb))].into_iter().collect(),
                ..base.clone()
            },
            GameMaterial {
                textures: (0..=MAX_TEXTURES).map(|i| (format!("t{i}"), TextureRef::file("a.png", crate::ColorSpace::Srgb))).collect(),
                ..base.clone()
            },
            GameMaterial {
                textures: [("a".to_string(), TextureRef::file("../a.png", crate::ColorSpace::Srgb))].into_iter().collect(),
                ..base.clone()
            },
            GameMaterial { shader: ShaderSource::Graph { graph: ShaderGraph::default() }, ..base.clone() },
            GameMaterial { shader: ShaderSource::Wgsl { source: "fn x() {}".into() }, ..base.clone() },
        ];
        for m in cases {
            assert!(m.compile().is_err(), "{m:?}");
        }
        for json in [
            "",
            "{",
            "[]",
            "null",
            r#"{"id": "x"}"#,
            r#"{"id": "x", "name": "x", "bogus": 1}"#,
            r#"{"id": "x", "name": "x", "shader": {"kind": "vulkan"}}"#,
        ] {
            assert!(GameMaterial::from_json(json).is_err(), "{json}");
        }
        assert!(matches!(GameMaterial::from_json(&" ".repeat(MAX_MATERIAL_JSON + 1)), Err(MaterialError::TooLarge { .. })));
        // Deep nesting is refused by the parser, not the stack.
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(GameMaterial::from_json(&deep).is_err());
    }

    #[test]
    fn minimal_json_is_a_grey_pbr_material() {
        let m = GameMaterial::from_json(r#"{"id": "grey", "name": "Grey"}"#).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.shader, ShaderSource::Pbr);
        assert_eq!(m.physical(), PhysicalMaterial::DEFAULT);
        assert!(m.compile().is_ok());
    }
}
