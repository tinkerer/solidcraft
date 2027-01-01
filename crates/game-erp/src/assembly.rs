//! Bills of materials built from a CAD assembly tree.
//!
//! [`AssemblyNode`] mirrors what a SolidCraft design knows about an assembly: each component's
//! name, how many instances the parent holds, the material of its body and its mass. The build
//! step (`crates/game-build`) fills it from a design (see `docs/game-engine/wiki/erp.md`, "From a
//! design to a BOM"); this crate stays standalone and never reads designs itself.
//!
//! [`build_catalog`] turns the tree into catalog entries:
//!
//! - A node with children is a made subassembly (the root is an end unit). Its bill of
//!   materials lists each distinct child with the instance count, and its routing is one
//!   assembly operation whose run time grows with the number of instances fitted.
//! - A leaf with a material is a made part. Its bill of materials is its own mass of that
//!   material (a raw item `mat-<material>` in kilograms) plus a scrap allowance for offcuts, and
//!   its routing is one fabrication operation whose run time grows with the mass.
//! - A leaf marked `purchased`, or with no material, is a purchased part.
//!
//! Components with the same name become one item; if two of them differ (another material, mass
//! or structure) the build is rejected, because one item number cannot mean two parts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::{Bom, BomLine, Catalog, Item, ItemId, ItemKind, LotSizing, Operation, Routing, Uom, WorkCentreId, check_id, limits};
use crate::error::ErpError;
use crate::qty::{Millis, Money, Qty};

/// Nodes in one assembly tree.
pub const MAX_ASSEMBLY_NODES: usize = 10_000;
/// Instances of one component in its parent.
pub const MAX_INSTANCE_COUNT: u32 = 1_000_000;

/// A component of a CAD assembly, as the build step reads it from a design.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyNode {
    /// The component's name in the design ("Road wheel").
    pub name: String,
    /// Instances of it in the parent (1 for the root).
    #[serde(default = "one")]
    pub count: u32,
    /// The body's material ("Armour steel"), for parts made in house.
    #[serde(default)]
    pub material: Option<String>,
    /// Mass of one instance in grams, from the design's mass properties.
    #[serde(default)]
    pub mass_g: u64,
    /// Bought finished rather than made (an engine, an optic).
    #[serde(default)]
    pub purchased: bool,
    /// Subcomponents.
    #[serde(default)]
    pub children: Vec<AssemblyNode>,
}

fn one() -> u32 {
    1
}

impl AssemblyNode {
    /// A part made from a material.
    pub fn part(name: &str, count: u32, material: &str, mass_g: u64) -> AssemblyNode {
        AssemblyNode { name: name.into(), count, material: Some(material.into()), mass_g, purchased: false, children: Vec::new() }
    }

    /// A purchased part.
    pub fn bought(name: &str, count: u32, mass_g: u64) -> AssemblyNode {
        AssemblyNode { name: name.into(), count, material: None, mass_g, purchased: true, children: Vec::new() }
    }

    /// A subassembly.
    pub fn assembly(name: &str, count: u32, children: Vec<AssemblyNode>) -> AssemblyNode {
        AssemblyNode { name: name.into(), count, material: None, mass_g: 0, purchased: false, children }
    }

    /// Total mass in grams (own mass for leaves, the sum of instances for assemblies).
    pub fn total_mass_g(&self) -> u64 {
        if self.children.is_empty() {
            return self.mass_g;
        }
        self.children.iter().fold(0u64, |acc, c| acc.saturating_add(c.total_mass_g().saturating_mul(u64::from(c.count))))
    }
}

/// How a tree becomes catalog entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildOptions {
    /// Offcut allowance on material, in thousandths.
    pub material_scrap_permille: u32,
    /// Price per kilogram by material name.
    pub material_costs: BTreeMap<String, Money>,
    /// Price per piece of purchased parts by component name.
    pub purchased_costs: BTreeMap<String, Money>,
    /// Lead time of purchased parts.
    pub purchased_lead_time_ms: Millis,
    /// Where parts are fabricated (no routing when `None`).
    pub fabrication: Option<WorkCentreId>,
    /// Setup per fabrication work order.
    pub fab_setup_ms: Millis,
    /// Fabrication time per kilogram of part.
    pub fab_ms_per_kg: Millis,
    /// Where subassemblies are put together (no routing when `None`).
    pub assembly: Option<WorkCentreId>,
    /// Setup per assembly work order.
    pub asm_setup_ms: Millis,
    /// Assembly time per component instance fitted.
    pub asm_ms_per_component: Millis,
}

impl Default for BuildOptions {
    fn default() -> BuildOptions {
        BuildOptions {
            material_scrap_permille: 100,
            material_costs: BTreeMap::new(),
            purchased_costs: BTreeMap::new(),
            purchased_lead_time_ms: 0,
            fabrication: None,
            fab_setup_ms: 0,
            fab_ms_per_kg: 0,
            assembly: None,
            asm_setup_ms: 0,
            asm_ms_per_component: 0,
        }
    }
}

/// What [`build_catalog`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltAssembly {
    /// The end unit.
    pub root: ItemId,
    /// Items added to the catalog, in the order they were added.
    pub created: Vec<ItemId>,
}

/// An item id from a component or material name: lower case, runs of other characters become
/// one `-`.
pub fn slug(name: &str) -> Result<String, ErpError> {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
        if s.len() >= 100 {
            break;
        }
    }
    let s = s.trim_end_matches('-').to_string();
    check_id(&s, "component name")?;
    Ok(s)
}

/// Adds the items, bills of materials and routings of an assembly tree to `catalog`. On error the
/// catalog is unchanged.
pub fn build_catalog(root: &AssemblyNode, opts: &BuildOptions, catalog: &mut Catalog) -> Result<BuiltAssembly, ErpError> {
    for wc in [&opts.fabrication, &opts.assembly].into_iter().flatten() {
        catalog.work_centre(wc)?;
    }
    let mut work = catalog.clone();
    let mut b = Builder { opts, cat: &mut work, created: Vec::new(), signatures: BTreeMap::new(), nodes: 0 };
    let root_id = b.visit(root, 0, true)?;
    let created = b.created;
    *catalog = work;
    Ok(BuiltAssembly { root: root_id, created })
}

/// What makes two components with one name the same item.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Signature {
    kind: ItemKind,
    material: Option<String>,
    mass_g: u64,
    children: Vec<(ItemId, u32)>,
}

struct Builder<'a> {
    opts: &'a BuildOptions,
    cat: &'a mut Catalog,
    created: Vec<ItemId>,
    signatures: BTreeMap<ItemId, Signature>,
    nodes: usize,
}

impl Builder<'_> {
    fn visit(&mut self, n: &AssemblyNode, depth: u32, is_root: bool) -> Result<ItemId, ErpError> {
        self.nodes += 1;
        if self.nodes > MAX_ASSEMBLY_NODES {
            return Err(ErpError::TooLarge { what: "assembly nodes".into(), limit: MAX_ASSEMBLY_NODES as u64 });
        }
        if depth > limits::MAX_DEPTH {
            return Err(ErpError::TooLarge { what: "assembly depth".into(), limit: u64::from(limits::MAX_DEPTH) });
        }
        if n.count == 0 || n.count > MAX_INSTANCE_COUNT {
            return Err(ErpError::InvalidQuantity(format!("`{}` has {} instances", n.name, n.count)));
        }
        let id = ItemId::new(slug(&n.name)?)?;
        if n.children.is_empty() { self.leaf(n, id, is_root) } else { self.assembly(n, id, depth, is_root) }
    }

    fn assembly(&mut self, n: &AssemblyNode, id: ItemId, depth: u32, is_root: bool) -> Result<ItemId, ErpError> {
        let mut lines: Vec<(ItemId, u32)> = Vec::new();
        for c in &n.children {
            let cid = self.visit(c, depth + 1, false)?;
            match lines.iter_mut().find(|(i, _)| *i == cid) {
                Some((_, k)) => *k = k.saturating_add(c.count),
                None => lines.push((cid, c.count)),
            }
        }
        let kind = if is_root { ItemKind::EndUnit } else { ItemKind::Manufactured };
        let sig = Signature { kind, material: None, mass_g: n.total_mass_g(), children: lines.clone() };
        if self.seen(&id, &sig)? {
            return Ok(id);
        }
        let mut item = Item::new(id.as_str(), &n.name, kind, Uom::Each)?;
        item.unit_mass_kg = Qty::milli(i64::try_from(n.total_mass_g()).unwrap_or(i64::MAX)).ok();
        self.add_item(item)?;
        let bom = Bom { lines: lines.iter().map(|(c, k)| Ok(BomLine::new(c, Qty::units(i64::from(*k))?, 0))).collect::<Result<_, ErpError>>()? };
        self.cat.set_bom(&id, bom)?;
        if let Some(wc) = &self.opts.assembly {
            let fitted: u64 = lines.iter().map(|(_, k)| u64::from(*k)).sum();
            let run = self.opts.asm_ms_per_component.saturating_mul(fitted);
            let op = Operation::new(&format!("assemble {}", n.name), wc, self.opts.asm_setup_ms, run);
            self.cat.set_routing(&id, Routing { operations: vec![op] })?;
        }
        Ok(id)
    }

    fn leaf(&mut self, n: &AssemblyNode, id: ItemId, is_root: bool) -> Result<ItemId, ErpError> {
        let mass = Qty::milli(i64::try_from(n.mass_g).unwrap_or(i64::MAX))?;
        let material = if n.purchased { None } else { n.material.clone() };
        let Some(material) = material else {
            let sig = Signature { kind: ItemKind::Purchased, material: None, mass_g: n.mass_g, children: Vec::new() };
            if self.seen(&id, &sig)? {
                return Ok(id);
            }
            let cost = self.opts.purchased_costs.get(&n.name).copied().unwrap_or(Money::ZERO);
            let mut item = Item::new(id.as_str(), &n.name, ItemKind::Purchased, Uom::Each)?.cost(cost).lead_time(self.opts.purchased_lead_time_ms);
            item.unit_mass_kg = Some(mass);
            self.add_item(item)?;
            return Ok(id);
        };
        if mass.is_zero() {
            return Err(ErpError::Invalid(format!("`{}` is made of {material} but has no mass", n.name)));
        }
        let kind = if is_root { ItemKind::EndUnit } else { ItemKind::Manufactured };
        let sig = Signature { kind, material: Some(material.clone()), mass_g: n.mass_g, children: Vec::new() };
        if self.seen(&id, &sig)? {
            return Ok(id);
        }
        let mat_id = ItemId::new(format!("mat-{}", slug(&material)?))?;
        if !self.cat.items.contains_key(&mat_id) {
            let cost = self.opts.material_costs.get(&material).copied().unwrap_or(Money::ZERO);
            let raw = Item::new(mat_id.as_str(), &material, ItemKind::Raw, Uom::Kilogram)?.cost(cost);
            self.add_item(raw)?;
        } else if self.cat.item(&mat_id)?.kind != ItemKind::Raw {
            return Err(ErpError::Duplicate(format!("`{mat_id}` exists and is not a raw material")));
        }
        let mut item = Item::new(id.as_str(), &n.name, kind, Uom::Each)?.lot(LotSizing::LOT_FOR_LOT);
        item.unit_mass_kg = Some(mass);
        self.add_item(item)?;
        self.cat.set_bom(&id, Bom { lines: vec![BomLine::new(&mat_id, mass, self.opts.material_scrap_permille)] })?;
        if let Some(wc) = &self.opts.fabrication {
            let run = crate::qty::div_ceil_i128(i128::from(self.opts.fab_ms_per_kg) * i128::from(mass.as_milli()), 1000);
            let run = u64::try_from(run).map_err(|_| ErpError::Overflow("fabrication time".into()))?;
            let op = Operation::new(&format!("make {}", n.name), wc, self.opts.fab_setup_ms, run);
            self.cat.set_routing(&id, Routing { operations: vec![op] })?;
        }
        Ok(id)
    }

    /// Whether `id` was already built in this tree (same signature), an error when it differs or
    /// when the catalog already had an item of that id from elsewhere.
    fn seen(&mut self, id: &ItemId, sig: &Signature) -> Result<bool, ErpError> {
        if let Some(prev) = self.signatures.get(id) {
            if prev == sig {
                return Ok(true);
            }
            return Err(ErpError::Duplicate(format!("component `{id}` appears twice with different contents")));
        }
        if let Some(existing) = self.cat.items.get(id) {
            // A purchased part shared with units built earlier (one engine type in two tanks).
            if sig.kind == ItemKind::Purchased && existing.kind == ItemKind::Purchased {
                self.signatures.insert(id.clone(), sig.clone());
                return Ok(true);
            }
            return Err(ErpError::Duplicate(format!("item `{id}` is already in the catalog")));
        }
        self.signatures.insert(id.clone(), sig.clone());
        Ok(false)
    }

    fn add_item(&mut self, item: Item) -> Result<(), ErpError> {
        self.created.push(item.id.clone());
        self.cat.add_item(item)
    }
}
