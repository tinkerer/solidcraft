//! Physical materials: what a body weighs and how it touches others.
//!
//! The CAD side names materials (`Steel`, `ABS Plastic`, `Oak`...) and gives each a density in
//! g/cm³ (`solidcraft_doc::MATERIALS`, plus a design's own user materials). A game needs more:
//! friction, bounce and hardness. [`PhysicalMaterial::for_cad_material`] maps a CAD material
//! name to a full physical material. The names are the CAD library's; the densities agree with
//! it; friction, restitution and hardness are rough textbook figures chosen for play (against
//! steel or the same material, dry, room temperature), not engineering data.
use serde::{Deserialize, Serialize};

use crate::{MaterialError, Result};

/// How a game body behaves physically. SI units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicalMaterial {
    /// kg/m³ (CAD densities are g/cm³: multiply by 1000).
    pub density: f64,
    /// The friction coefficient that holds a resting contact.
    pub static_friction: f64,
    /// The friction coefficient of a sliding contact (at most the static one).
    pub dynamic_friction: f64,
    /// Bounce: the fraction of the approach speed kept after an impact, 0..=1.
    pub restitution: f64,
    /// Scratch hardness on the Mohs scale, 0..=10. Games use it to decide what dents, cracks
    /// or penetrates what (a shell against armour, a ball against a brick).
    pub hardness: f64,
}

impl Default for PhysicalMaterial {
    fn default() -> Self {
        PhysicalMaterial::DEFAULT
    }
}

/// The most a density may be (kg/m³); the densest elements are about 22 600.
pub const MAX_DENSITY: f64 = 1.0e6;
/// The most a friction coefficient may be.
pub const MAX_FRICTION: f64 = 10.0;

/// How two materials' coefficients combine at a contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombineRule {
    /// √(a·b): a slippery side makes the pair slippery. The default for friction.
    #[default]
    GeometricMean,
    Average,
    Min,
    /// The default for restitution: a bouncy ball bounces off anything.
    Max,
    Multiply,
}

impl CombineRule {
    pub fn combine(self, a: f64, b: f64) -> f64 {
        match self {
            CombineRule::GeometricMean => cad_geom::det::sqrt((a * b).max(0.0)),
            CombineRule::Average => (a + b) * 0.5,
            CombineRule::Min => a.min(b),
            CombineRule::Max => a.max(b),
            CombineRule::Multiply => a * b,
        }
    }
}

/// The coefficients of one contact between two materials.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactPair {
    pub static_friction: f64,
    pub dynamic_friction: f64,
    pub restitution: f64,
    /// Positive: `a` is harder than `b` (Mohs difference).
    pub hardness_difference: f64,
}

impl PhysicalMaterial {
    /// What a body with no usable material is made of: the CAD default (1.29 g/cm³).
    pub const DEFAULT: PhysicalMaterial = PhysicalMaterial::new(1290.0, 0.5, 0.4, 0.4, 2.0);

    pub const fn new(density: f64, static_friction: f64, dynamic_friction: f64, restitution: f64, hardness: f64) -> Self {
        PhysicalMaterial { density, static_friction, dynamic_friction, restitution, hardness }
    }

    /// Every number finite and in range; dynamic friction at most static.
    pub fn validate(&self) -> Result<()> {
        let all = [self.density, self.static_friction, self.dynamic_friction, self.restitution, self.hardness];
        if all.iter().any(|v| !v.is_finite()) {
            return Err(MaterialError::NotFinite("physical material"));
        }
        if !(self.density > 0.0 && self.density <= MAX_DENSITY) {
            return Err(MaterialError::Invalid(format!("density {} kg/m³ is not in (0, {MAX_DENSITY}]", self.density)));
        }
        for (name, v) in [("static friction", self.static_friction), ("dynamic friction", self.dynamic_friction)] {
            if !(0.0..=MAX_FRICTION).contains(&v) {
                return Err(MaterialError::Invalid(format!("{name} {v} is not in 0..={MAX_FRICTION}")));
            }
        }
        if self.dynamic_friction > self.static_friction {
            return Err(MaterialError::Invalid("dynamic friction is above static friction".into()));
        }
        if !(0.0..=1.0).contains(&self.restitution) {
            return Err(MaterialError::Invalid(format!("restitution {} is not in 0..=1", self.restitution)));
        }
        if !(0.0..=10.0).contains(&self.hardness) {
            return Err(MaterialError::Invalid(format!("hardness {} is not in 0..=10 (Mohs)", self.hardness)));
        }
        Ok(())
    }

    /// The same material with another density (a CAD user material of its own weight).
    pub fn with_density(mut self, density: f64) -> Self {
        if density.is_finite() && density > 0.0 && density <= MAX_DENSITY {
            self.density = density;
        }
        self
    }

    /// Kilograms for a volume in m³ (0 for a volume that is not finite or below zero).
    pub fn mass(&self, volume_m3: f64) -> f64 {
        if volume_m3.is_finite() && volume_m3 > 0.0 { volume_m3 * self.density } else { 0.0 }
    }

    /// Kilograms for a CAD volume in mm³.
    pub fn mass_from_mm3(&self, volume_mm3: f64) -> f64 {
        self.mass(volume_mm3 * 1e-9)
    }

    /// The contact between `self` and `other` with the usual rules: friction by geometric mean,
    /// restitution by maximum.
    pub fn contact(&self, other: &PhysicalMaterial) -> ContactPair {
        self.contact_with(other, CombineRule::GeometricMean, CombineRule::Max)
    }

    pub fn contact_with(&self, other: &PhysicalMaterial, friction: CombineRule, restitution: CombineRule) -> ContactPair {
        ContactPair {
            static_friction: friction.combine(self.static_friction, other.static_friction),
            dynamic_friction: friction.combine(self.dynamic_friction, other.dynamic_friction),
            restitution: restitution.combine(self.restitution, other.restitution).clamp(0.0, 1.0),
            hardness_difference: self.hardness - other.hardness,
        }
    }

    /// A built-in physical material by the name the CAD side uses (case and surrounding spaces
    /// ignored). Besides the exact CAD names it understands common spellings and grades
    /// (`Aluminium`, `6061 Aluminum`, `304 Stainless Steel`, `ABS`), appearance names
    /// (`Steel - Satin`) and a few game materials CAD lacks (rubber, concrete, brick, ice).
    /// Returns the canonical name with the material.
    pub fn for_cad_material(name: &str) -> Option<(&'static str, PhysicalMaterial)> {
        let wanted = name.trim();
        if wanted.is_empty() || wanted.len() > 256 {
            return None;
        }
        let exact = |n: &str| CAD_PHYSICAL.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).copied();
        if let Some(hit) = exact(wanted) {
            return Some(hit);
        }
        // An appearance name: `Steel - Satin`, `Glass - Clear`.
        if let Some((head, _)) = wanted.split_once(" - ")
            && let Some(hit) = exact(head.trim())
        {
            return Some(hit);
        }
        let lower = wanted.to_ascii_lowercase();
        let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let has = |w: &str| words.contains(&w);
        // The most specific keyword first: "stainless steel" before "steel", "cast iron" before "iron".
        let canonical = if has("stainless") {
            "Stainless Steel"
        } else if has("cast") && has("iron") {
            "Cast Iron"
        } else if has("steel") || has("iron") {
            "Steel"
        } else if has("aluminum") || has("aluminium") || has("alu") {
            "Aluminum"
        } else if has("brass") || has("bronze") {
            "Brass"
        } else if has("copper") {
            "Copper"
        } else if has("titanium") {
            "Titanium"
        } else if has("abs") {
            "ABS Plastic"
        } else if has("pla") || has("petg") {
            "PLA"
        } else if has("nylon") || has("pa6") || has("pa12") {
            "Nylon"
        } else if has("polycarbonate") || has("pc") {
            "Polycarbonate"
        } else if has("oak") || has("wood") || has("plywood") || has("pine") || has("maple") {
            "Oak"
        } else if has("glass") {
            "Glass"
        } else if has("rubber") || has("tpu") || has("silicone") {
            "Rubber"
        } else if has("concrete") || has("cement") {
            "Concrete"
        } else if has("brick") || has("clay") {
            "Brick"
        } else if has("ice") {
            "Ice"
        } else {
            return None;
        };
        exact(canonical)
    }

    /// The physical material for a CAD body: its material name and, for a design's own user
    /// material, the density the design stores (g/cm³). A known name gives its friction and
    /// bounce; the stored density wins over the built-in one. An unknown name with a density
    /// gets the default behaviour at that weight; with neither, the CAD default.
    pub fn from_cad(name: Option<&str>, density_g_cm3: Option<f64>) -> PhysicalMaterial {
        let base = name.and_then(Self::for_cad_material).map(|(_, m)| m).unwrap_or(PhysicalMaterial::DEFAULT);
        match density_g_cm3 {
            Some(d) => base.with_density(d * 1000.0),
            None => base,
        }
    }
}

/// Built-in physical materials by CAD name: the CAD library's names and densities (g/cm³ × 1000),
/// then game-only materials. (name, density kg/m³, static friction, dynamic friction,
/// restitution, Mohs hardness.)
pub const CAD_PHYSICAL: &[(&str, PhysicalMaterial)] = &[
    ("Default", PhysicalMaterial::DEFAULT),
    ("Steel", PhysicalMaterial::new(7850.0, 0.74, 0.57, 0.6, 4.5)),
    ("Stainless Steel", PhysicalMaterial::new(8000.0, 0.7, 0.5, 0.6, 5.5)),
    ("Aluminum", PhysicalMaterial::new(2700.0, 0.61, 0.47, 0.5, 2.75)),
    ("Brass", PhysicalMaterial::new(8500.0, 0.51, 0.44, 0.5, 3.5)),
    ("Copper", PhysicalMaterial::new(8960.0, 0.53, 0.36, 0.45, 3.0)),
    ("Titanium", PhysicalMaterial::new(4430.0, 0.36, 0.3, 0.55, 6.0)),
    ("Cast Iron", PhysicalMaterial::new(7200.0, 0.4, 0.23, 0.4, 4.5)),
    ("ABS Plastic", PhysicalMaterial::new(1060.0, 0.5, 0.35, 0.5, 1.5)),
    ("PLA", PhysicalMaterial::new(1240.0, 0.5, 0.35, 0.45, 1.5)),
    ("Nylon", PhysicalMaterial::new(1140.0, 0.25, 0.2, 0.5, 1.5)),
    ("Polycarbonate", PhysicalMaterial::new(1200.0, 0.5, 0.4, 0.55, 1.5)),
    ("Oak", PhysicalMaterial::new(750.0, 0.62, 0.48, 0.5, 2.0)),
    ("Glass", PhysicalMaterial::new(2500.0, 0.9, 0.4, 0.65, 5.5)),
    // Game materials with no CAD row.
    ("Rubber", PhysicalMaterial::new(1100.0, 1.0, 0.8, 0.8, 0.5)),
    ("Concrete", PhysicalMaterial::new(2400.0, 0.7, 0.6, 0.2, 5.0)),
    ("Brick", PhysicalMaterial::new(1900.0, 0.65, 0.55, 0.25, 4.5)),
    ("Ice", PhysicalMaterial::new(917.0, 0.1, 0.03, 0.3, 1.5)),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The CAD library's names and densities (g/cm³), as `solidcraft_doc::MATERIALS` has them.
    /// game-material sits below doc, so it keeps its own table; this pins the two together.
    const CAD_NAMES: &[(&str, f64)] = &[
        ("Default", 1.29),
        ("Steel", 7.85),
        ("Stainless Steel", 8.0),
        ("Aluminum", 2.70),
        ("Brass", 8.50),
        ("Copper", 8.96),
        ("Titanium", 4.43),
        ("Cast Iron", 7.20),
        ("ABS Plastic", 1.06),
        ("PLA", 1.24),
        ("Nylon", 1.14),
        ("Polycarbonate", 1.20),
        ("Oak", 0.75),
        ("Glass", 2.50),
    ];

    #[test]
    fn every_cad_material_has_a_physical_material_of_the_same_density() {
        for (name, g_cm3) in CAD_NAMES {
            let hit = PhysicalMaterial::for_cad_material(name);
            assert!(hit.is_some_and(|(n, m)| n == *name && (m.density - g_cm3 * 1000.0).abs() < 1e-9), "{name}");
        }
    }

    #[test]
    fn the_table_is_valid() {
        for (name, m) in CAD_PHYSICAL {
            assert!(m.validate().is_ok(), "{name}");
        }
    }

    #[test]
    fn lookup_understands_spellings_grades_and_appearances() {
        let canon = |s: &str| PhysicalMaterial::for_cad_material(s).map(|(n, _)| n);
        assert_eq!(canon("  steel "), Some("Steel"));
        assert_eq!(canon("Steel - Satin"), Some("Steel"));
        assert_eq!(canon("Stainless Steel - Brushed"), Some("Stainless Steel"));
        assert_eq!(canon("304 Stainless Steel"), Some("Stainless Steel"));
        assert_eq!(canon("6061 Aluminum"), Some("Aluminum"));
        assert_eq!(canon("Aluminium"), Some("Aluminum"));
        assert_eq!(canon("Aluminum - Anodized Black"), Some("Aluminum"));
        assert_eq!(canon("ABS"), Some("ABS Plastic"));
        assert_eq!(canon("ABS - Red"), Some("ABS Plastic"));
        assert_eq!(canon("PETG"), Some("PLA"));
        assert_eq!(canon("Rubber - Black"), Some("Rubber"));
        assert_eq!(canon("Wood - Oak"), Some("Oak"));
        assert_eq!(canon("Glass - Smoked"), Some("Glass"));
        assert_eq!(canon("Cast iron GG25"), Some("Cast Iron"));
        assert_eq!(canon("unobtainium"), None);
        assert_eq!(canon(""), None);
        assert_eq!(canon(&"x".repeat(10_000)), None);
    }

    #[test]
    fn from_cad_prefers_the_designs_density() {
        let m = PhysicalMaterial::from_cad(Some("Steel"), Some(7.0));
        assert!((m.density - 7000.0).abs() < 1e-9 && (m.static_friction - 0.74).abs() < 1e-12);
        let m = PhysicalMaterial::from_cad(Some("My foam"), Some(0.03));
        assert!((m.density - 30.0).abs() < 1e-9);
        assert_eq!(PhysicalMaterial::from_cad(None, None), PhysicalMaterial::DEFAULT);
        // A hostile density keeps the material's own.
        assert!((PhysicalMaterial::from_cad(Some("Oak"), Some(f64::NAN)).density - 750.0).abs() < 1e-9);
    }

    #[test]
    fn mass_and_contacts() {
        let steel = PhysicalMaterial::for_cad_material("Steel").map(|(_, m)| m).unwrap_or_default();
        let rubber = PhysicalMaterial::for_cad_material("Rubber").map(|(_, m)| m).unwrap_or_default();
        // A 10 mm steel cube: 1000 mm³ -> 7.85 g.
        assert!((steel.mass_from_mm3(1000.0) - 0.00785).abs() < 1e-12);
        assert_eq!(steel.mass(f64::NAN), 0.0);
        let c = steel.contact(&rubber);
        assert!((c.static_friction - (0.74f64 * 1.0).sqrt()).abs() < 1e-12);
        assert!((c.restitution - 0.8).abs() < 1e-12);
        assert!(c.hardness_difference > 0.0);
        assert!((CombineRule::Min.combine(0.2, 0.5) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn hostile_values_are_rejected() {
        let mut m = PhysicalMaterial::DEFAULT;
        m.density = f64::INFINITY;
        assert!(m.validate().is_err());
        let mut m = PhysicalMaterial::DEFAULT;
        m.dynamic_friction = 0.9;
        assert!(m.validate().is_err());
        let mut m = PhysicalMaterial::DEFAULT;
        m.restitution = 1.5;
        assert!(m.validate().is_err());
        let m: PhysicalMaterial = serde_json::from_str(r#"{"density": 7850}"#).unwrap_or_default();
        assert!((m.density - 7850.0).abs() < 1e-9 && m.validate().is_ok());
        assert!(serde_json::from_str::<PhysicalMaterial>(r#"{"densty": 1}"#).is_err());
    }
}
