//! Purchasing master data: suppliers, approved sources per item, price breaks, purchase units,
//! exchange rates and subcontracted operations, and the rules that turn a net requirement into
//! purchase orders.
//!
//! A [`Supplier`] has a lead time, a currency, freight and duty, a deterministic reliability
//! and optional split deliveries. An item's [`Sourcing`] lists its [`ApprovedSource`]s (the
//! preferred one has the lowest `priority`, the others are alternates) and a [`SourcingRule`]:
//! preferred (falling back to the next source when the preferred is on hold or blocked),
//! cheapest landed cost, fastest lead time, or a split by share. Each source sizes orders in its
//! own purchase unit ([`PurchaseUnit`]: a sheet of 23.55 kg, a reel of 5000 pieces), always in
//! whole purchase units, at least the minimum order quantity and in whole order multiples, and
//! prices them by quantity tier ([`PriceBreak`]).
//!
//! Money in a foreign currency is converted to credits with the catalog's fixed exchange table
//! (`Catalog::fx`, millionths of a credit per unit), rounded half away from zero.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Currency, ItemId, SupplierId, check_duration, check_name, limits};
use crate::error::ErpError;
use crate::qty::{Millis, Money, Qty, is_false, u32_is_zero};

/// How an item is procured, for reports and spend analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcurementClass {
    /// Made in house.
    Make,
    /// A raw material (sheet, bar, granulate, ore).
    Raw,
    /// A finished part bought in (a motor, a bearing).
    BoughtIn,
    /// Used up without being part of the product (gas, coolant, abrasives).
    Consumable,
}

impl ProcurementClass {
    /// A short label for reports.
    pub fn label(self) -> &'static str {
        match self {
            ProcurementClass::Make => "make",
            ProcurementClass::Raw => "raw",
            ProcurementClass::BoughtIn => "bought-in",
            ProcurementClass::Consumable => "consumable",
        }
    }
}

/// How firm a price is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriceKind {
    /// A guess (a catalogue price, a designer's estimate).
    Estimate,
    /// Quoted by the supplier.
    #[default]
    Quote,
    /// Agreed in a contract.
    Contract,
}

impl PriceKind {
    /// A short label for reports.
    pub fn label(self) -> &'static str {
        match self {
            PriceKind::Estimate => "estimate",
            PriceKind::Quote => "quote",
            PriceKind::Contract => "contract",
        }
    }
}

/// A company that sells items or performs operations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Supplier {
    /// Its id.
    pub id: SupplierId,
    /// A display name.
    pub name: String,
    /// The currency it invoices in (none: credits).
    #[serde(default)]
    pub currency: Option<Currency>,
    /// From placing an order to its (first) delivery.
    #[serde(default)]
    pub lead_time_ms: Millis,
    /// The last part of the lead time, when the goods are in transit (at most the lead time).
    #[serde(default)]
    pub transit_ms: Millis,
    /// Deliveries on time, in thousandths (1000: always; the default). A delivery that rolls late
    /// (from the economy's seed, the order and the delivery, so every peer agrees) arrives 1 to
    /// `late_spread_ms` late.
    #[serde(default = "full_reliability")]
    pub reliability_permille: u32,
    /// How late a late delivery can be.
    #[serde(default)]
    pub late_spread_ms: Millis,
    /// Freight per purchase order, in the supplier's currency.
    #[serde(default)]
    pub freight_per_po: Money,
    /// Import duty in thousandths of the goods value.
    #[serde(default)]
    pub duty_permille: u32,
    /// Orders are delivered in this many equal parts (0 or 1: one delivery).
    #[serde(default)]
    pub deliveries_per_po: u32,
    /// Time between split deliveries.
    #[serde(default)]
    pub delivery_interval_ms: Millis,
    /// Takes no new orders (sourcing falls back to the next approved source).
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_hold: bool,
}

fn full_reliability() -> u32 {
    1000
}

impl Supplier {
    /// A supplier invoicing in credits, always on time, one delivery per order.
    pub fn new(id: &str, name: &str, lead_time_ms: Millis) -> Result<Supplier, ErpError> {
        let s = Supplier {
            id: SupplierId::new(id)?,
            name: name.to_string(),
            currency: None,
            lead_time_ms,
            transit_ms: 0,
            reliability_permille: 1000,
            late_spread_ms: 0,
            freight_per_po: Money::ZERO,
            duty_permille: 0,
            deliveries_per_po: 0,
            delivery_interval_ms: 0,
            on_hold: false,
        };
        s.validate_alone()?;
        Ok(s)
    }

    /// Invoicing in a currency.
    pub fn currency(mut self, c: &str) -> Result<Supplier, ErpError> {
        self.currency = Some(Currency::new(c)?);
        Ok(self)
    }

    /// With freight per order and duty.
    pub fn landed(mut self, freight_per_po: Money, duty_permille: u32) -> Supplier {
        self.freight_per_po = freight_per_po;
        self.duty_permille = duty_permille;
        self
    }

    /// With a reliability and the spread of late deliveries.
    pub fn reliability(mut self, permille: u32, late_spread_ms: Millis) -> Supplier {
        self.reliability_permille = permille;
        self.late_spread_ms = late_spread_ms;
        self
    }

    /// Number of deliveries per order (at least one).
    pub fn deliveries(&self) -> u32 {
        self.deliveries_per_po.max(1)
    }

    fn validate_alone(&self) -> Result<(), ErpError> {
        check_name(&self.name)?;
        for (ms, what) in [
            (self.lead_time_ms, "supplier lead time"),
            (self.transit_ms, "transit time"),
            (self.late_spread_ms, "late spread"),
            (self.delivery_interval_ms, "delivery interval"),
        ] {
            check_duration(ms, what)?;
        }
        let id = &self.id;
        if self.transit_ms > self.lead_time_ms {
            return Err(ErpError::Invalid(format!("supplier `{id}` has a transit time longer than its lead time")));
        }
        if self.reliability_permille > 1000 {
            return Err(ErpError::Invalid(format!("supplier `{id}` reliability is over 1000 permille")));
        }
        if self.duty_permille > limits::MAX_DUTY_PERMILLE {
            return Err(ErpError::Invalid(format!("supplier `{id}` duty is over {} permille", limits::MAX_DUTY_PERMILLE)));
        }
        if self.deliveries_per_po > limits::MAX_DELIVERIES {
            return Err(ErpError::TooLarge { what: format!("deliveries per order of `{id}`"), limit: u64::from(limits::MAX_DELIVERIES) });
        }
        if self.freight_per_po < Money::ZERO {
            return Err(ErpError::Invalid(format!("supplier `{id}` has negative freight")));
        }
        Ok(())
    }
}

/// The unit an item is bought in, when it differs from the unit it is stocked and consumed in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurchaseUnit {
    /// Its symbol ("sheet", "bar", "coil", "box", "reel").
    pub symbol: String,
    /// Stock units in one purchase unit (a 3000 x 1500 x 2 mm steel sheet: 70.65 kg).
    pub per: Qty,
}

/// A price per purchase unit from a quantity (in purchase units) up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceBreak {
    /// The smallest quantity, in purchase units, this price applies to.
    #[serde(default)]
    pub min_qty: Qty,
    /// Price per purchase unit, in the source's currency.
    pub price: Money,
}

/// One approved supplier of an item, with its commercial terms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedSource {
    /// The supplier.
    pub supplier: SupplierId,
    /// 0 is the preferred source; alternates (second sources) have higher numbers.
    #[serde(default)]
    pub priority: u32,
    /// The supplier's own part number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier_part: Option<String>,
    /// The unit it sells in (none: the item's own unit, any quantity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<PurchaseUnit>,
    /// Lead time for this item (none: the supplier's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time_ms: Option<Millis>,
    /// Minimum order quantity, in purchase units.
    #[serde(default)]
    pub moq: Qty,
    /// Orders are whole multiples of this, in purchase units (zero: any).
    #[serde(default)]
    pub multiple: Qty,
    /// Price breaks, ascending by `min_qty`; below the first break its price applies. None:
    /// the item's standard cost in credits.
    #[serde(default)]
    pub prices: Vec<PriceBreak>,
    /// The price currency (none: the supplier's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<Currency>,
    /// How firm the prices are.
    #[serde(default)]
    pub price_kind: PriceKind,
    /// When the prices were given (simulation time).
    #[serde(default)]
    pub price_date_ms: Millis,
    /// When they stop being valid (reports flag expired prices).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_valid_until_ms: Option<Millis>,
    /// Share of the requirement under the split rule, in thousandths (shares are normalised).
    #[serde(default, skip_serializing_if = "u32_is_zero")]
    pub share_permille: u32,
    /// Not to be used for new orders.
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocked: bool,
}

impl ApprovedSource {
    /// A source with one price (in the supplier's currency), any quantity, no purchase unit.
    pub fn new(supplier: &SupplierId, priority: u32, price: Money) -> ApprovedSource {
        ApprovedSource {
            supplier: supplier.clone(),
            priority,
            supplier_part: None,
            unit: None,
            lead_time_ms: None,
            moq: Qty::ZERO,
            multiple: Qty::ZERO,
            prices: vec![PriceBreak { min_qty: Qty::ZERO, price }],
            currency: None,
            price_kind: PriceKind::Quote,
            price_date_ms: 0,
            price_valid_until_ms: None,
            share_permille: 0,
            blocked: false,
        }
    }

    /// Bought in a purchase unit of `per` stock units.
    pub fn unit(mut self, symbol: &str, per: Qty) -> ApprovedSource {
        self.unit = Some(PurchaseUnit { symbol: symbol.to_string(), per });
        self
    }

    /// With a minimum order quantity and an order multiple, in purchase units.
    pub fn moq(mut self, moq: Qty, multiple: Qty) -> ApprovedSource {
        self.moq = moq;
        self.multiple = multiple;
        self
    }

    /// With price breaks (replacing the single price).
    pub fn breaks(mut self, breaks: &[(Qty, Money)]) -> ApprovedSource {
        self.prices = breaks.iter().map(|&(min_qty, price)| PriceBreak { min_qty, price }).collect();
        self
    }

    /// With its own lead time.
    pub fn lead_time(mut self, ms: Millis) -> ApprovedSource {
        self.lead_time_ms = Some(ms);
        self
    }

    /// With a share for the split rule.
    pub fn share(mut self, permille: u32) -> ApprovedSource {
        self.share_permille = permille;
        self
    }

    /// The purchase unit's symbol, if any.
    pub fn unit_symbol(&self) -> Option<&str> {
        self.unit.as_ref().map(|u| u.symbol.as_str())
    }

    /// Purchase units for `stock` stock units: whole purchase units when a unit is set, at least
    /// the minimum order, rounded up to the order multiple. Returns (purchase units, stock units
    /// delivered).
    pub fn size(&self, stock: Qty) -> Result<(Qty, Qty), ErpError> {
        let mut pu = match &self.unit {
            Some(u) => stock.packs_of(u.per)?,
            None => stock,
        };
        if pu < self.moq {
            pu = self.moq;
        }
        pu = pu.round_up_to(self.multiple)?;
        match &self.unit {
            Some(u) => {
                pu = pu.ceil_units()?;
                Ok((pu, pu.times_qty(u.per)?))
            }
            None => Ok((pu, pu)),
        }
    }

    /// Stock units in `pu` purchase units.
    pub fn to_stock(&self, pu: Qty) -> Result<Qty, ErpError> {
        match &self.unit {
            Some(u) => pu.times_qty(u.per),
            None => Ok(pu),
        }
    }

    /// Purchase units in `stock` stock units, rounded down to the thousandth (for reports).
    pub fn to_purchase(&self, stock: Qty) -> Qty {
        match &self.unit {
            Some(u) if !u.per.is_zero() => {
                let v = i128::from(stock.as_milli()) * 1000 / i128::from(u.per.as_milli());
                Qty::milli(i64::try_from(v).unwrap_or(i64::MAX)).unwrap_or(Qty::MAX)
            }
            _ => stock,
        }
    }

    /// The price break for `pu` purchase units (none when the source has no prices).
    pub fn unit_price(&self, pu: Qty) -> Option<Money> {
        let first = self.prices.first()?;
        Some(self.prices.iter().rev().find(|b| b.min_qty <= pu).unwrap_or(first).price)
    }

    fn validate(&self, cat: &Catalog, item: &ItemId) -> Result<(), ErpError> {
        let s = cat.supplier(&self.supplier)?;
        if let Some(p) = &self.supplier_part {
            check_name(p)?;
        }
        if let Some(u) = &self.unit {
            if u.symbol.is_empty() || u.symbol.len() > limits::MAX_UNIT_SYMBOL_LEN {
                return Err(ErpError::Invalid(format!("purchase unit of `{item}` must be 1 to {} bytes", limits::MAX_UNIT_SYMBOL_LEN)));
            }
            if u.per.is_zero() {
                return Err(ErpError::InvalidQuantity(format!("purchase unit `{}` of `{item}` holds nothing", u.symbol)));
            }
        }
        check_duration(self.lead_time_ms.unwrap_or(0), "source lead time")?;
        if self.lead_time_ms.is_some_and(|l| l < s.transit_ms) {
            return Err(ErpError::Invalid(format!("source `{}` of `{item}` has a lead time shorter than the transit time", self.supplier)));
        }
        if self.prices.len() > limits::MAX_PRICE_BREAKS {
            return Err(ErpError::TooLarge { what: format!("price breaks of `{item}`"), limit: limits::MAX_PRICE_BREAKS as u64 });
        }
        let mut last: Option<Qty> = None;
        for b in &self.prices {
            if b.price < Money::ZERO {
                return Err(ErpError::Invalid(format!("negative price for `{item}` from `{}`", self.supplier)));
            }
            if last.is_some_and(|l| b.min_qty <= l) {
                return Err(ErpError::Invalid(format!("price breaks of `{item}` from `{}` must ascend", self.supplier)));
            }
            last = Some(b.min_qty);
        }
        if let Some(c) = self.currency.as_ref().or(s.currency.as_ref()) {
            cat.fx_rate(c)?;
        }
        if self.share_permille > 1000 {
            return Err(ErpError::Invalid(format!("share of `{}` for `{item}` is over 1000 permille", self.supplier)));
        }
        Ok(())
    }
}

/// How an item's requirement is spread over its approved sources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourcingRule {
    /// The usable source with the lowest priority (the preferred, else the next alternate).
    #[default]
    Preferred,
    /// The lowest landed cost in credits for the quantity (goods at its price break, duty,
    /// freight); ties by priority.
    Cheapest,
    /// The shortest lead time; ties by priority.
    Fastest,
    /// Every usable source with a share gets its share of the quantity, each sized by its own
    /// terms (no shares: preferred).
    Split,
}

impl SourcingRule {
    /// A short label for reports.
    pub fn label(self) -> &'static str {
        match self {
            SourcingRule::Preferred => "preferred",
            SourcingRule::Cheapest => "cheapest",
            SourcingRule::Fastest => "fastest",
            SourcingRule::Split => "split",
        }
    }
}

/// The approved supplier list of one bought item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sourcing {
    /// How a requirement is sourced.
    #[serde(default)]
    pub rule: SourcingRule,
    /// Declared single-source (a patented part); reports list it as a risk whatever the count.
    #[serde(default, skip_serializing_if = "is_false")]
    pub single_source: bool,
    /// The approved sources.
    #[serde(default)]
    pub sources: Vec<ApprovedSource>,
}

/// An operation performed by a supplier: the work in progress is sent out, comes back after the
/// lead time and is charged per piece.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subcontract {
    /// Who does it.
    pub supplier: SupplierId,
    /// From sending out to getting back (before the supplier's reliability delay).
    #[serde(default)]
    pub lead_time_ms: Millis,
    /// Charge per unit sent, in the supplier's currency.
    #[serde(default)]
    pub cost_per_unit: Money,
    /// Charge per batch sent, in the supplier's currency.
    #[serde(default)]
    pub setup_cost: Money,
}

impl Subcontract {
    /// An outside operation.
    pub fn new(supplier: &SupplierId, lead_time_ms: Millis, cost_per_unit: Money) -> Subcontract {
        Subcontract { supplier: supplier.clone(), lead_time_ms, cost_per_unit, setup_cost: Money::ZERO }
    }

    pub(crate) fn validate(&self, cat: &Catalog) -> Result<(), ErpError> {
        cat.supplier(&self.supplier)?;
        check_duration(self.lead_time_ms, "subcontract lead time")?;
        if self.cost_per_unit < Money::ZERO || self.setup_cost < Money::ZERO {
            return Err(ErpError::Invalid(format!("negative subcontract cost at `{}`", self.supplier)));
        }
        Ok(())
    }

    /// The charge in credits for `qty` units sent.
    pub fn cost(&self, cat: &Catalog, qty: Qty) -> Result<Money, ErpError> {
        let s = cat.supplier(&self.supplier)?;
        let local = self.cost_per_unit.times(qty)?.plus(self.setup_cost)?;
        cat.to_credits(local, s.currency.as_ref())
    }
}

/// One purchase order MRP proposes (or [`Catalog::source`] sizes) for one supplier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcedQty {
    /// The supplier.
    pub supplier: SupplierId,
    /// Stock units delivered (after purchase-unit rounding, MOQ and multiple).
    pub qty: Qty,
    /// In purchase units.
    pub purchase_qty: Qty,
    /// The purchase unit's symbol, if any.
    pub unit: Option<String>,
    /// The source's lead time.
    pub lead_ms: Millis,
    /// Landed cost: goods, duty and freight, in the invoice currency.
    pub landed: Landed,
}

/// The cost of one purchase order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landed {
    /// The invoice currency (none: credits).
    pub currency: Option<Currency>,
    /// Goods at the price break.
    pub goods: Money,
    /// Duty on the goods.
    pub duty: Money,
    /// Freight.
    pub freight: Money,
    /// Everything, converted to credits.
    pub total_credits: Money,
    /// How firm the price is.
    pub price_kind: PriceKind,
}

impl Catalog {
    /// The supplier, or an error naming it.
    pub fn supplier(&self, id: &SupplierId) -> Result<&Supplier, ErpError> {
        self.suppliers.get(id).ok_or_else(|| ErpError::Invalid(format!("unknown supplier `{id}`")))
    }

    /// Adds a supplier; its id must be new and its currency known.
    pub fn add_supplier(&mut self, s: Supplier) -> Result<(), ErpError> {
        s.validate_alone()?;
        if let Some(c) = &s.currency {
            self.fx_rate(c)?;
        }
        if self.suppliers.len() >= limits::MAX_SUPPLIERS {
            return Err(ErpError::TooLarge { what: "suppliers".into(), limit: limits::MAX_SUPPLIERS as u64 });
        }
        if self.suppliers.contains_key(&s.id) {
            return Err(ErpError::Duplicate(format!("supplier `{}`", s.id)));
        }
        self.suppliers.insert(s.id.clone(), s);
        Ok(())
    }

    /// Sets a fixed exchange rate: `credits_per_unit_micro` millionths of a credit per unit.
    pub fn set_fx_rate(&mut self, currency: &str, credits_per_unit_micro: i64) -> Result<(), ErpError> {
        let c = Currency::new(currency)?;
        check_fx(&c, credits_per_unit_micro)?;
        if !self.fx.contains_key(&c) && self.fx.len() >= limits::MAX_CURRENCIES {
            return Err(ErpError::TooLarge { what: "currencies".into(), limit: limits::MAX_CURRENCIES as u64 });
        }
        self.fx.insert(c, credits_per_unit_micro);
        Ok(())
    }

    /// The rate of a currency, or an error when the table lacks it.
    pub fn fx_rate(&self, c: &Currency) -> Result<i64, ErpError> {
        self.fx.get(c).copied().ok_or_else(|| ErpError::Invalid(format!("no exchange rate for `{c}`")))
    }

    /// `m` in currency `c` (none: credits) as credits.
    pub fn to_credits(&self, m: Money, c: Option<&Currency>) -> Result<Money, ErpError> {
        match c {
            None => Ok(m),
            Some(c) => m.ratio(i128::from(self.fx_rate(c)?), 1_000_000),
        }
    }

    /// Sets the approved sources of a bought item. Rejected (catalog unchanged) when the item is
    /// made or unknown, a supplier is unknown or listed twice, or the terms make no sense.
    pub fn set_sourcing(&mut self, item: &ItemId, sourcing: Sourcing) -> Result<(), ErpError> {
        self.check_sourcing(item, &sourcing)?;
        self.sourcing.insert(item.clone(), sourcing);
        Ok(())
    }

    fn check_sourcing(&self, item: &ItemId, s: &Sourcing) -> Result<(), ErpError> {
        if self.item(item)?.kind.is_made() {
            return Err(ErpError::Invalid(format!("`{item}` is made; subcontract its operations instead of sourcing it")));
        }
        if s.sources.len() > limits::MAX_SOURCES {
            return Err(ErpError::TooLarge { what: format!("sources of `{item}`"), limit: limits::MAX_SOURCES as u64 });
        }
        let mut seen = BTreeSet::new();
        for src in &s.sources {
            if !seen.insert(&src.supplier) {
                return Err(ErpError::Duplicate(format!("source `{}` of `{item}`", src.supplier)));
            }
            src.validate(self, item)?;
        }
        Ok(())
    }

    pub(crate) fn validate_purchasing(&self) -> Result<(), ErpError> {
        if self.fx.len() > limits::MAX_CURRENCIES {
            return Err(ErpError::TooLarge { what: "currencies".into(), limit: limits::MAX_CURRENCIES as u64 });
        }
        for (c, r) in &self.fx {
            crate::catalog::check_id(c.as_str(), "currency code")?;
            check_fx(c, *r)?;
        }
        if self.suppliers.len() > limits::MAX_SUPPLIERS {
            return Err(ErpError::TooLarge { what: "suppliers".into(), limit: limits::MAX_SUPPLIERS as u64 });
        }
        for (id, s) in &self.suppliers {
            crate::catalog::check_id(id.as_str(), "supplier id")?;
            if *id != s.id {
                return Err(ErpError::Invalid(format!("supplier filed under `{id}` has id `{}`", s.id)));
            }
            s.validate_alone()?;
            if let Some(c) = &s.currency {
                self.fx_rate(c)?;
            }
        }
        for (item, s) in &self.sourcing {
            self.check_sourcing(item, s)?;
        }
        Ok(())
    }

    /// The lead time of a source.
    pub fn source_lead(&self, src: &ApprovedSource) -> Millis {
        src.lead_time_ms.or_else(|| self.suppliers.get(&src.supplier).map(|s| s.lead_time_ms)).unwrap_or(0)
    }

    /// Sources that can take an order now (not blocked, supplier not on hold), preferred first
    /// (by priority, then supplier id).
    pub fn usable_sources(&self, item: &ItemId) -> Vec<&ApprovedSource> {
        let Some(s) = self.sourcing.get(item) else { return Vec::new() };
        let mut v: Vec<&ApprovedSource> =
            s.sources.iter().filter(|x| !x.blocked && self.suppliers.get(&x.supplier).is_some_and(|s| !s.on_hold)).collect();
        v.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.supplier.cmp(&b.supplier)));
        v
    }

    /// The approved source of `item` at `supplier`.
    pub fn source_of(&self, item: &ItemId, supplier: &SupplierId) -> Result<&ApprovedSource, ErpError> {
        self.sourcing
            .get(item)
            .and_then(|s| s.sources.iter().find(|x| x.supplier == *supplier))
            .ok_or_else(|| ErpError::Invalid(format!("`{supplier}` is not an approved source of `{item}`")))
    }

    /// Sizes and prices an order of at least `stock` stock units of `item` from one source.
    pub fn quote(&self, item: &ItemId, src: &ApprovedSource, stock: Qty, freight: Option<Money>) -> Result<SourcedQty, ErpError> {
        let it = self.item(item)?;
        let sup = self.supplier(&src.supplier)?;
        let (pu, qty) = src.size(stock)?;
        let (goods, currency) = match src.unit_price(pu) {
            Some(p) => (p.times(pu)?, src.currency.clone().or_else(|| sup.currency.clone())),
            None => (it.standard_cost.times(qty)?, None),
        };
        // Duty and freight are in the supplier's currency; goods may be priced in another.
        let goods_cr = self.to_credits(goods, currency.as_ref())?;
        let duty = goods.ratio(i128::from(sup.duty_permille), 1000)?;
        let duty_cr = self.to_credits(duty, currency.as_ref())?;
        let freight = freight.unwrap_or(sup.freight_per_po);
        if freight < Money::ZERO {
            return Err(ErpError::Invalid("negative freight".into()));
        }
        let freight_cr = self.to_credits(freight, sup.currency.as_ref())?;
        let total_credits = goods_cr.plus(duty_cr)?.plus(freight_cr)?;
        Ok(SourcedQty {
            supplier: src.supplier.clone(),
            qty,
            purchase_qty: pu,
            unit: src.unit_symbol().map(str::to_string),
            lead_ms: self.source_lead(src),
            landed: Landed { currency, goods, duty, freight, total_credits, price_kind: src.price_kind },
        })
    }

    /// Spreads a requirement of `stock` stock units of a bought item over its usable sources by
    /// its sourcing rule. Empty when the item has no usable source (MRP then buys from resource
    /// nodes, as before suppliers existed).
    pub fn source(&self, item: &ItemId, stock: Qty) -> Result<Vec<SourcedQty>, ErpError> {
        let usable = self.usable_sources(item);
        let Some(first) = usable.first() else { return Ok(Vec::new()) };
        if stock.is_zero() {
            return Ok(Vec::new());
        }
        let rule = self.sourcing.get(item).map(|s| s.rule).unwrap_or_default();
        match rule {
            SourcingRule::Preferred => Ok(vec![self.quote(item, first, stock, None)?]),
            SourcingRule::Cheapest => {
                let mut best: Option<SourcedQty> = None;
                for src in &usable {
                    let q = self.quote(item, src, stock, None)?;
                    if best.as_ref().is_none_or(|b| q.landed.total_credits < b.landed.total_credits) {
                        best = Some(q);
                    }
                }
                Ok(best.into_iter().collect())
            }
            SourcingRule::Fastest => {
                let src = usable.iter().min_by_key(|s| self.source_lead(s)).unwrap_or(first);
                Ok(vec![self.quote(item, src, stock, None)?])
            }
            SourcingRule::Split => {
                let shared: Vec<&&ApprovedSource> = usable.iter().filter(|s| s.share_permille > 0).collect();
                let total: i128 = shared.iter().map(|s| i128::from(s.share_permille)).sum();
                if total == 0 {
                    return Ok(vec![self.quote(item, first, stock, None)?]);
                }
                let mut out = Vec::new();
                let mut given: i128 = 0;
                for (i, src) in shared.iter().enumerate() {
                    let want = i128::from(stock.as_milli());
                    let part = if i + 1 == shared.len() { want - given } else { want * i128::from(src.share_permille) / total };
                    given += part;
                    let part = Qty::milli(i64::try_from(part).unwrap_or(i64::MAX))?;
                    if !part.is_zero() {
                        out.push(self.quote(item, src, part, None)?);
                    }
                }
                Ok(out)
            }
        }
    }

    /// Whether a bought item depends on one supplier: declared single-source, or one approved
    /// source (or none usable).
    pub fn single_source(&self, item: &ItemId) -> bool {
        match self.sourcing.get(item) {
            Some(s) => s.single_source || s.sources.iter().filter(|x| !x.blocked).count() <= 1,
            None => false,
        }
    }

    /// The purchase unit stock of an item is reported in: the first usable source's unit.
    pub fn report_unit(&self, item: &ItemId) -> Option<&ApprovedSource> {
        self.usable_sources(item).into_iter().find(|s| s.unit.is_some())
    }
}

fn check_fx(c: &Currency, r: i64) -> Result<(), ErpError> {
    if r <= 0 || r > limits::MAX_FX_MICRO {
        return Err(ErpError::Invalid(format!("exchange rate of `{c}` must be 1 to {} millionths", limits::MAX_FX_MICRO)));
    }
    Ok(())
}
