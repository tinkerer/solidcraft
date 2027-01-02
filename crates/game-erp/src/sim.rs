//! The factory simulation: work orders, purchase orders from resource nodes, and a
//! discrete-time [`Economy::step`].
//!
//! The simulation is event-exact. A step of `dt` is cut into chunks at every moment something can
//! change (an operation finishes, a shift starts or ends, a purchase order is filled), and at the
//! start of every chunk the economy:
//!
//! 1. finishes operations whose time is done, moving the work order to its next operation or, after
//!    the last one, backflushing its reserved components and receiving the output;
//! 2. starts released work orders whose components are all available (reserving them all at once,
//!    so competing orders cannot deadlock on half a kit), or reports a shortage;
//! 3. gives each staffed work centre's machines to the waiting work orders in priority order
//!    (earliest due date, then lowest id), one machine per work order.
//!
//! Before those, deliveries from suppliers that are due arrive (and purchase orders go into
//! transit or are reported late), and expired lots of shelf-life items are scrapped. Work orders
//! whose current operation is subcontracted are sent to the supplier (paid for on sending) and
//! come back after its lead time, without using a work centre.
//!
//! Because state changes only at chunk boundaries and each decision depends on the state alone,
//! `step(a)` then `step(b)` ends in the same state as `step(a + b)`: clients in a lockstep game may
//! step with different frame times and still agree (see [`Economy::checksum`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Currency, ItemId, LocationId, NodeId, SupplierId, WorkCentreId, limits};
use crate::error::ErpError;
use crate::inventory::Inventory;
use crate::mrp::{MrpResult, OrderKind, ScheduledReceipt};
use crate::purchasing::{PriceKind, Supplier};
use crate::qty::{Millis, Money, Qty, div_ceil_i128, fnv, is_false, money_is_zero, qty_is_zero, u64_is_zero};

/// The longest single step: 30 days.
pub const MAX_STEP_MS: Millis = 30 * 24 * 3_600_000;
/// Chunks one step may take before it gives up (hostile data could otherwise spin).
pub const MAX_CHUNKS_PER_STEP: usize = 1_000_000;
/// Open work and purchase orders together.
pub const MAX_OPEN_ORDERS: usize = 100_000;
/// Resource nodes in one economy.
pub const MAX_NODES: usize = 10_000;
/// Bytes in a save game.
pub const MAX_SAVE_BYTES: usize = 64 * 1024 * 1024;

/// A resource node: a mine, well or supplier that sells one item at a fixed rate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceNode {
    /// Its id.
    pub id: NodeId,
    /// A display name ("North ore field").
    pub name: String,
    /// What it yields.
    pub item: ItemId,
    /// What is left (`None` never runs out: an off-map supplier).
    pub remaining: Option<Qty>,
    /// Units delivered per second while it has open orders.
    pub rate_per_s: Qty,
    /// Price per unit.
    pub price: Money,
    /// Thousandths of a milli-unit mined but not yet delivered (keeps the rate exact across
    /// steps).
    #[serde(default)]
    pub carry: i64,
}

impl ResourceNode {
    /// A new node.
    pub fn new(id: &str, name: &str, item: &ItemId, remaining: Option<Qty>, rate_per_s: Qty, price: Money) -> Result<ResourceNode, ErpError> {
        Ok(ResourceNode { id: NodeId::new(id)?, name: name.into(), item: item.clone(), remaining, rate_per_s, price, carry: 0 })
    }
}

/// Where a work order is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WoStatus {
    /// Waiting for its components.
    Released,
    /// Components reserved; running or queued at its current operation.
    InProgress,
    /// Output received, components issued.
    Completed,
    /// Withdrawn; reservations returned.
    Cancelled,
}

/// An order to make an item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkOrder {
    /// Its id.
    pub id: u64,
    /// What.
    pub item: ItemId,
    /// Which factory (components come from and output goes to this location).
    pub location: LocationId,
    /// How much.
    pub qty: Qty,
    /// When it is wanted (the priority: earliest first).
    pub due_ms: Millis,
    /// Status.
    pub status: WoStatus,
    /// The current operation in the item's routing.
    pub op_index: usize,
    /// Machine time spent on the current operation.
    pub op_progress_ms: Millis,
    /// Components reserved for backflushing at completion.
    #[serde(default)]
    pub reserved: Vec<(ItemId, Qty)>,
    /// A shortage has been reported and not yet resolved.
    #[serde(default)]
    pub shortage_reported: bool,
    /// When it was released.
    pub released_ms: Millis,
    /// When its components were reserved.
    #[serde(default)]
    pub started_ms: Option<Millis>,
    /// When it completed.
    #[serde(default)]
    pub completed_ms: Option<Millis>,
    /// Work in progress at a subcontractor for the current operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<OutsideWork>,
    /// Credits paid to subcontractors so far.
    #[serde(default, skip_serializing_if = "money_is_zero")]
    pub subcontract_cost: Money,
    /// Units started beyond the good quantity and lost to operation yields (set on completion).
    #[serde(default, skip_serializing_if = "qty_is_zero")]
    pub scrapped: Qty,
    /// A subcontract operation is waiting for credits and that has been reported.
    #[serde(default, skip_serializing_if = "is_false")]
    pub held_reported: bool,
}

/// Work in progress sent to a subcontractor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideWork {
    /// Who has it.
    pub supplier: SupplierId,
    /// The operation (index in the routing) they perform.
    pub op: usize,
    /// Units sent.
    pub qty: Qty,
    /// When it left.
    pub sent_ms: Millis,
    /// When it comes back.
    pub back_ms: Millis,
    /// What was paid, in credits.
    pub cost: Money,
}

/// Where a supplier purchase order is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoStatus {
    /// Placed; the supplier is making or picking it.
    Open,
    /// The next delivery is on its way.
    InTransit,
    /// Some deliveries have arrived.
    PartiallyReceived,
    /// Everything arrived.
    Received,
    /// Withdrawn; the undelivered part was refunded.
    Cancelled,
}

impl SpoStatus {
    /// Still expecting deliveries.
    pub fn is_open(self) -> bool {
        matches!(self, SpoStatus::Open | SpoStatus::InTransit | SpoStatus::PartiallyReceived)
    }

    /// A short label for reports.
    pub fn label(self) -> &'static str {
        match self {
            SpoStatus::Open => "open",
            SpoStatus::InTransit => "in transit",
            SpoStatus::PartiallyReceived => "part received",
            SpoStatus::Received => "received",
            SpoStatus::Cancelled => "cancelled",
        }
    }
}

/// One scheduled delivery of a supplier purchase order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    /// Stock units.
    pub qty: Qty,
    /// When the supplier promised it.
    pub promised_ms: Millis,
    /// When it actually arrives (the promise plus the supplier's seeded lateness; games should
    /// show `promised_ms`).
    pub arrive_ms: Millis,
    /// It has left the supplier.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shipped: bool,
    /// It has arrived.
    #[serde(default, skip_serializing_if = "is_false")]
    pub received: bool,
}

/// An order to a supplier, delivered after the supplier's lead time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupplierPo {
    /// Its id (shared with work and resource-node orders).
    pub id: u64,
    /// What.
    pub item: ItemId,
    /// From whom.
    pub supplier: SupplierId,
    /// Delivered to which factory.
    pub location: LocationId,
    /// Ordered, in stock units.
    pub qty: Qty,
    /// Ordered, in purchase units.
    pub purchase_qty: Qty,
    /// The purchase unit's symbol, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Arrived so far, in stock units.
    #[serde(default)]
    pub received: Qty,
    /// Invoice currency (none: credits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<Currency>,
    /// Goods, in the invoice currency.
    pub goods: Money,
    /// Duty, in the invoice currency.
    #[serde(default)]
    pub duty: Money,
    /// Freight, in the supplier's currency.
    #[serde(default)]
    pub freight: Money,
    /// Everything in credits, paid when placed.
    pub total_credits: Money,
    /// How firm the price was.
    #[serde(default)]
    pub price_kind: PriceKind,
    /// Status.
    pub status: SpoStatus,
    /// When it was placed.
    pub created_ms: Millis,
    /// When the material is needed (from MRP), for expedite reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_ms: Option<Millis>,
    /// Deliveries, in promised order.
    pub deliveries: Vec<Delivery>,
    /// Lateness has been reported.
    #[serde(default, skip_serializing_if = "is_false")]
    pub late_reported: bool,
    /// When it was received in full or cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_ms: Option<Millis>,
}

impl SupplierPo {
    /// The next delivery still to come.
    pub fn next_delivery(&self) -> Option<&Delivery> {
        self.deliveries.iter().find(|d| !d.received)
    }

    /// The promised date of the next delivery (the ETA a game shows).
    pub fn eta_ms(&self) -> Option<Millis> {
        self.next_delivery().map(|d| d.promised_ms)
    }

    /// Still to come, in stock units.
    pub fn outstanding(&self) -> Qty {
        if self.status.is_open() { self.qty.sub_floor(self.received) } else { Qty::ZERO }
    }
}

/// A purchase order to place with [`Economy::place_po`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoRequest {
    /// What.
    pub item: ItemId,
    /// From whom (an approved source of the item).
    pub supplier: SupplierId,
    /// Delivered where.
    pub location: LocationId,
    /// At least this many stock units (sized up by the source's purchase unit, MOQ, multiple).
    pub qty: Qty,
    /// When it is needed.
    #[serde(default)]
    pub need_ms: Option<Millis>,
    /// Freight for this order, in the supplier's currency (none: the supplier's per-order rate).
    #[serde(default)]
    pub freight: Option<Money>,
}

impl PoRequest {
    /// An order for `qty` stock units.
    pub fn new(item: &ItemId, supplier: &SupplierId, location: &LocationId, qty: Qty) -> PoRequest {
        PoRequest { item: item.clone(), supplier: supplier.clone(), location: location.clone(), qty, need_ms: None, freight: None }
    }
}

/// The current stage of a work order.
enum Stage {
    /// At a work centre, with the machine time of the operation.
    Machine(WorkCentreId, Millis),
    /// At an outside operation: not yet sent (`None`) or out for this long.
    Outside(Option<Millis>),
    /// Past the last operation.
    Done,
}

/// How late a supplier's delivery is, from the seed and the order: deterministic on every peer.
fn late_by(seed: u64, order: u64, part: u64, s: &Supplier) -> Millis {
    if s.reliability_permille >= 1000 || s.late_spread_ms == 0 {
        return 0;
    }
    let h = fnv(&[seed, order, part], s.id.as_str());
    if h % 1000 < u64::from(s.reliability_permille) {
        return 0;
    }
    1 + (h / 1000) % s.late_spread_ms
}

/// Where a purchase order is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoStatus {
    /// Being delivered.
    Open,
    /// Fully delivered.
    Received,
    /// The node ran dry; the undelivered part was refunded.
    Cancelled,
}

/// An order to a resource node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurchaseOrder {
    /// Its id.
    pub id: u64,
    /// What.
    pub item: ItemId,
    /// From which node.
    pub node: NodeId,
    /// Delivered to which factory.
    pub location: LocationId,
    /// Ordered.
    pub qty: Qty,
    /// Delivered so far.
    pub received: Qty,
    /// Paid per unit.
    pub price: Money,
    /// Status.
    pub status: PoStatus,
    /// When it was placed.
    pub created_ms: Millis,
    /// When it was filled or cancelled.
    #[serde(default)]
    pub closed_ms: Option<Millis>,
}

/// Run-time state of one work centre.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WcState {
    /// Machine time spent on operations since the start.
    pub busy_ms: Millis,
    /// Staffed with nothing to do (an `Idle` event was sent).
    pub idle: bool,
    /// Work orders on its machines in the current chunk.
    pub running: Vec<u64>,
}

/// Something that happened in a step, for the game's UI, AI and sounds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum Event {
    /// A work order reserved its components and joined its first work centre's queue.
    WorkOrderStarted {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// Time.
        at: Millis,
    },
    /// An operation finished.
    OperationCompleted {
        /// Order.
        id: u64,
        /// Index in the routing.
        op: usize,
        /// Where.
        work_centre: WorkCentreId,
        /// Time.
        at: Millis,
    },
    /// A work order finished: components issued, output received.
    WorkOrderCompleted {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// Quantity made.
        qty: Qty,
        /// Factory.
        location: LocationId,
        /// Time.
        at: Millis,
    },
    /// A released work order cannot start: a component is short.
    Shortage {
        /// Order.
        id: u64,
        /// The short component.
        item: ItemId,
        /// Factory.
        location: LocationId,
        /// Needed.
        needed: Qty,
        /// Available.
        available: Qty,
        /// Time.
        at: Millis,
    },
    /// A staffed work centre has nothing to run.
    WorkCentreIdle {
        /// Where.
        work_centre: WorkCentreId,
        /// Time.
        at: Millis,
    },
    /// A purchase order was fully delivered.
    PurchaseReceived {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// Quantity.
        qty: Qty,
        /// Factory.
        location: LocationId,
        /// Time.
        at: Millis,
    },
    /// A resource node ran dry.
    NodeDepleted {
        /// Node.
        node: NodeId,
        /// Time.
        at: Millis,
    },
    /// A purchase order could not be filled because its node ran dry; the rest was refunded.
    PurchaseCancelled {
        /// Order.
        id: u64,
        /// Undelivered quantity.
        short: Qty,
        /// Refund.
        refund: Money,
        /// Time.
        at: Millis,
    },
    /// A delivery of a supplier purchase order left the supplier.
    PoShipped {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// Quantity in this delivery.
        qty: Qty,
        /// When it is promised.
        eta: Millis,
        /// Time.
        at: Millis,
    },
    /// A delivery of a supplier purchase order arrived and was put in stock.
    PoDelivered {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// Quantity in this delivery.
        qty: Qty,
        /// Factory.
        location: LocationId,
        /// The order is now complete.
        complete: bool,
        /// How late against the promise.
        late_by_ms: Millis,
        /// Time.
        at: Millis,
    },
    /// A promised delivery has not arrived.
    PoLate {
        /// Order.
        id: u64,
        /// Item.
        item: ItemId,
        /// The promise that was missed.
        promised_ms: Millis,
        /// Time.
        at: Millis,
    },
    /// Dated stock of a shelf-life item expired and was scrapped.
    LotExpired {
        /// Item.
        item: ItemId,
        /// Factory.
        location: LocationId,
        /// Scrapped.
        qty: Qty,
        /// Time.
        at: Millis,
    },
    /// A work order's material went to a subcontractor for an outside operation.
    SentToSubcontractor {
        /// Order.
        id: u64,
        /// Index in the routing.
        op: usize,
        /// Who.
        supplier: SupplierId,
        /// Units sent.
        qty: Qty,
        /// When it is due back.
        back_ms: Millis,
        /// What was paid.
        cost: Money,
        /// Time.
        at: Millis,
    },
    /// Work came back from a subcontractor.
    ReturnedFromSubcontractor {
        /// Order.
        id: u64,
        /// Index in the routing.
        op: usize,
        /// Who.
        supplier: SupplierId,
        /// Time.
        at: Millis,
    },
    /// An outside operation waits: the credits cannot pay the subcontractor.
    SubcontractHeld {
        /// Order.
        id: u64,
        /// Who.
        supplier: SupplierId,
        /// The charge.
        needed: Money,
        /// Time.
        at: Millis,
    },
}

/// What [`Economy::firm`] created.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Firmed {
    /// New work orders.
    pub work_orders: Vec<u64>,
    /// New purchase orders.
    pub purchase_orders: Vec<u64>,
    /// Bought items no node sells (or that the credits could not pay for).
    pub unsourced: Vec<(ItemId, Qty)>,
}

/// One faction's economy: master data, stock, orders, resource nodes, credits and the clock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Economy {
    /// What can be made and how.
    pub catalog: Catalog,
    /// Stock.
    pub inventory: Inventory,
    /// Simulation time.
    pub clock_ms: Millis,
    /// Spendable credits.
    pub credits: Money,
    /// Resource nodes by id.
    #[serde(default)]
    pub nodes: BTreeMap<NodeId, ResourceNode>,
    /// Work orders by id.
    #[serde(default)]
    pub work_orders: BTreeMap<u64, WorkOrder>,
    /// Purchase orders by id.
    #[serde(default)]
    pub purchase_orders: BTreeMap<u64, PurchaseOrder>,
    /// Work-centre state by id.
    #[serde(default)]
    pub work_centres: BTreeMap<WorkCentreId, WcState>,
    /// The next order id.
    pub next_order_id: u64,
    /// Seed of the suppliers' deterministic lateness (peers must share it).
    #[serde(default, skip_serializing_if = "u64_is_zero")]
    pub seed: u64,
    /// Supplier purchase orders by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub supplier_pos: BTreeMap<u64, SupplierPo>,
}

impl Economy {
    /// A new economy at time zero.
    pub fn new(catalog: Catalog, credits: Money) -> Result<Economy, ErpError> {
        catalog.validate()?;
        let work_centres = catalog.work_centres.keys().map(|k| (k.clone(), WcState::default())).collect();
        Ok(Economy {
            catalog,
            inventory: Inventory::new(),
            clock_ms: 0,
            credits,
            nodes: BTreeMap::new(),
            work_orders: BTreeMap::new(),
            purchase_orders: BTreeMap::new(),
            work_centres,
            next_order_id: 1,
            seed: 0,
            supplier_pos: BTreeMap::new(),
        })
    }

    /// With a seed for the suppliers' lateness.
    pub fn with_seed(mut self, seed: u64) -> Economy {
        self.seed = seed;
        self
    }

    /// Adds a resource node.
    pub fn add_node(&mut self, node: ResourceNode) -> Result<(), ErpError> {
        if self.nodes.len() >= MAX_NODES {
            return Err(ErpError::TooLarge { what: "resource nodes".into(), limit: MAX_NODES as u64 });
        }
        if self.catalog.item(&node.item)?.kind.is_made() {
            return Err(ErpError::Invalid(format!("node `{}` cannot sell the made item `{}`", node.id, node.item)));
        }
        if self.nodes.contains_key(&node.id) {
            return Err(ErpError::Duplicate(format!("node `{}`", node.id)));
        }
        if node.price < Money::ZERO {
            return Err(ErpError::Invalid(format!("node `{}` has a negative price", node.id)));
        }
        self.nodes.insert(node.id.clone(), node);
        Ok(())
    }

    /// Adds stock (a starting balance, loot, a delivery from elsewhere).
    pub fn receive(&mut self, loc: &LocationId, item: &ItemId, qty: Qty) -> Result<(), ErpError> {
        self.catalog.item(item)?;
        self.stock_in(self.clock_ms, loc, item, qty, "receipt")
    }

    /// Puts stock in, as a dated lot when the item has a shelf life.
    fn stock_in(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        match self.catalog.items.get(item).and_then(|i| i.shelf_life_ms) {
            Some(life) => self.inventory.receive_lot(at, loc, item, qty, at.saturating_add(life), reference),
            None => self.inventory.receive(at, loc, item, qty, reference),
        }
    }

    fn open_orders(&self) -> usize {
        self.work_orders.values().filter(|w| matches!(w.status, WoStatus::Released | WoStatus::InProgress)).count()
            + self.purchase_orders.values().filter(|p| p.status == PoStatus::Open).count()
            + self.supplier_pos.values().filter(|p| p.status.is_open()).count()
    }

    fn take_id(&mut self) -> Result<u64, ErpError> {
        if self.open_orders() >= MAX_OPEN_ORDERS {
            return Err(ErpError::TooLarge { what: "open orders".into(), limit: MAX_OPEN_ORDERS as u64 });
        }
        let id = self.next_order_id;
        self.next_order_id = id.checked_add(1).ok_or_else(|| ErpError::Overflow("order ids".into()))?;
        Ok(id)
    }

    /// Releases a work order to make `qty` of a made item at `loc`.
    pub fn release_work_order(&mut self, item: &ItemId, loc: &LocationId, qty: Qty, due_ms: Millis) -> Result<u64, ErpError> {
        let it = self.catalog.item(item)?;
        if !it.kind.is_made() {
            return Err(ErpError::Invalid(format!("`{item}` is bought, not made")));
        }
        if qty.is_zero() {
            return Err(ErpError::InvalidQuantity("a work order of zero".into()));
        }
        // Reject orders whose kit or machine time cannot be computed, before they exist.
        self.kit(item, qty)?;
        self.catalog.lead_time(item, qty)?;
        let id = self.take_id()?;
        self.work_orders.insert(
            id,
            WorkOrder {
                id,
                item: item.clone(),
                location: loc.clone(),
                qty,
                due_ms,
                status: WoStatus::Released,
                op_index: 0,
                op_progress_ms: 0,
                reserved: Vec::new(),
                shortage_reported: false,
                released_ms: self.clock_ms,
                started_ms: None,
                completed_ms: None,
                outside: None,
                subcontract_cost: Money::ZERO,
                scrapped: Qty::ZERO,
                held_reported: false,
            },
        );
        Ok(id)
    }

    /// Cancels a work order that has not completed, returning its reservations.
    pub fn cancel_work_order(&mut self, id: u64) -> Result<(), ErpError> {
        let wo = self.work_orders.get_mut(&id).ok_or(ErpError::UnknownOrder(id))?;
        if matches!(wo.status, WoStatus::Completed | WoStatus::Cancelled) {
            return Err(ErpError::InvalidState(format!("work order {id} is closed")));
        }
        wo.status = WoStatus::Cancelled;
        wo.completed_ms = Some(self.clock_ms);
        let (loc, res) = (wo.location.clone(), std::mem::take(&mut wo.reserved));
        for (item, q) in res {
            self.inventory.unreserve(self.clock_ms, &loc, &item, q, &format!("WO {id} cancelled"));
        }
        Ok(())
    }

    /// Buys `qty` from a resource node for delivery to `loc`, paying up front.
    pub fn purchase(&mut self, node: &NodeId, loc: &LocationId, qty: Qty) -> Result<u64, ErpError> {
        let n = self.nodes.get(node).ok_or_else(|| ErpError::UnknownNode(node.to_string()))?;
        if qty.is_zero() {
            return Err(ErpError::InvalidQuantity("a purchase of zero".into()));
        }
        if n.remaining.is_some_and(|r| r.is_zero()) || n.rate_per_s.is_zero() {
            return Err(ErpError::InvalidState(format!("node `{node}` has nothing to sell")));
        }
        let (item, price) = (n.item.clone(), n.price);
        let cost = price.times(qty)?;
        if cost > self.credits {
            return Err(ErpError::InsufficientFunds { needed: cost.to_string(), available: self.credits.to_string() });
        }
        let id = self.take_id()?;
        self.credits = self.credits.minus(cost)?;
        self.purchase_orders.insert(
            id,
            PurchaseOrder {
                id,
                item,
                node: node.clone(),
                location: loc.clone(),
                qty,
                received: Qty::ZERO,
                price,
                status: PoStatus::Open,
                created_ms: self.clock_ms,
                closed_ms: None,
            },
        );
        Ok(id)
    }

    /// Places a purchase order with a supplier, sized by the item's source terms and paid in
    /// credits (goods, duty and freight at the fixed exchange rates) up front. Its deliveries are
    /// promised after the source's lead time and arrive then, or later when the supplier's
    /// seeded reliability says so.
    pub fn place_po(&mut self, req: &PoRequest) -> Result<u64, ErpError> {
        if req.qty.is_zero() {
            return Err(ErpError::InvalidQuantity("a purchase of zero".into()));
        }
        if self.catalog.item(&req.item)?.kind.is_made() {
            return Err(ErpError::Invalid(format!("`{}` is made, not bought", req.item)));
        }
        let sup = self.catalog.supplier(&req.supplier)?.clone();
        let src = self.catalog.source_of(&req.item, &req.supplier)?;
        if sup.on_hold || src.blocked {
            return Err(ErpError::InvalidState(format!("`{}` takes no orders for `{}`", req.supplier, req.item)));
        }
        let q = self.catalog.quote(&req.item, src, req.qty, req.freight)?;
        let cost = q.landed.total_credits;
        if cost > self.credits {
            return Err(ErpError::InsufficientFunds { needed: cost.to_string(), available: self.credits.to_string() });
        }
        let id = self.take_id()?;
        let n = sup.deliveries();
        let mut deliveries = Vec::new();
        let mut given = 0i64;
        for k in 0..n {
            let part = if k + 1 == n { q.qty.as_milli() - given } else { q.qty.as_milli() / i64::from(n) };
            given += part;
            let promised = self.clock_ms.saturating_add(q.lead_ms).saturating_add(sup.delivery_interval_ms.saturating_mul(u64::from(k)));
            let arrive = promised.saturating_add(late_by(self.seed, id, u64::from(k), &sup));
            deliveries.push(Delivery { qty: Qty::milli(part)?, promised_ms: promised, arrive_ms: arrive, shipped: false, received: false });
        }
        deliveries.retain(|d| !d.qty.is_zero());
        self.credits = self.credits.minus(cost)?;
        self.supplier_pos.insert(
            id,
            SupplierPo {
                id,
                item: req.item.clone(),
                supplier: req.supplier.clone(),
                location: req.location.clone(),
                qty: q.qty,
                purchase_qty: q.purchase_qty,
                unit: q.unit,
                received: Qty::ZERO,
                currency: q.landed.currency,
                goods: q.landed.goods,
                duty: q.landed.duty,
                freight: q.landed.freight,
                total_credits: cost,
                price_kind: q.landed.price_kind,
                status: SpoStatus::Open,
                created_ms: self.clock_ms,
                need_ms: req.need_ms,
                deliveries,
                late_reported: false,
                closed_ms: None,
            },
        );
        Ok(id)
    }

    /// Cancels what is still to come of a supplier purchase order, refunding its share of the
    /// order's credits. Returns the refund.
    pub fn cancel_po(&mut self, id: u64) -> Result<Money, ErpError> {
        let po = self.supplier_pos.get_mut(&id).ok_or(ErpError::UnknownOrder(id))?;
        if !po.status.is_open() {
            return Err(ErpError::InvalidState(format!("purchase order {id} is closed")));
        }
        let left = po.qty.sub_floor(po.received);
        let refund = po.total_credits.ratio(i128::from(left.as_milli()), i128::from(po.qty.as_milli()))?;
        po.status = SpoStatus::Cancelled;
        po.closed_ms = Some(self.clock_ms);
        self.credits = self.credits.plus(refund)?;
        Ok(refund)
    }

    /// Turns MRP's planned orders into work orders and purchase orders. A bought item MRP sourced
    /// from a supplier is ordered from that supplier; otherwise it goes to the cheapest node that
    /// sells it and still has stock (ties by node id). Supplier order ids are listed with the
    /// purchase orders.
    pub fn firm(&mut self, plan: &MrpResult) -> Result<Firmed, ErpError> {
        let mut out = Firmed::default();
        for p in &plan.planned {
            match p.kind {
                OrderKind::Make => out.work_orders.push(self.release_work_order(&p.item, &p.location, p.qty, p.due_ms)?),
                OrderKind::Buy if p.supplier.is_some() => {
                    let Some(supplier) = p.supplier.clone() else { continue };
                    let req = PoRequest { need_ms: Some(p.due_ms), ..PoRequest::new(&p.item, &supplier, &p.location, p.qty) };
                    match self.place_po(&req) {
                        Ok(id) => out.purchase_orders.push(id),
                        Err(ErpError::InsufficientFunds { .. } | ErpError::InvalidState(_)) => out.unsourced.push((p.item.clone(), p.qty)),
                        Err(e) => return Err(e),
                    }
                }
                OrderKind::Buy => {
                    let node = self
                        .nodes
                        .values()
                        .filter(|n| n.item == p.item && n.remaining.is_none_or(|r| !r.is_zero()) && !n.rate_per_s.is_zero())
                        .min_by(|a, b| a.price.cmp(&b.price).then_with(|| a.id.cmp(&b.id)))
                        .map(|n| n.id.clone());
                    match node.map(|n| self.purchase(&n, &p.location, p.qty)) {
                        Some(Ok(id)) => out.purchase_orders.push(id),
                        Some(Err(ErpError::InsufficientFunds { .. })) | None => out.unsourced.push((p.item.clone(), p.qty)),
                        Some(Err(e)) => return Err(e),
                    }
                }
            }
        }
        Ok(out)
    }

    /// Open orders as MRP's scheduled receipts.
    pub fn scheduled_receipts(&self) -> Vec<ScheduledReceipt> {
        let mut out = Vec::new();
        for w in self.work_orders.values() {
            if matches!(w.status, WoStatus::Released | WoStatus::InProgress) {
                out.push(ScheduledReceipt { item: w.item.clone(), location: w.location.clone(), qty: w.qty, due_ms: w.due_ms, order: Some(w.id) });
            }
        }
        for p in self.purchase_orders.values() {
            if p.status == PoStatus::Open {
                let left = p.qty.sub_floor(p.received);
                let due = self.nodes.get(&p.node).map_or(self.clock_ms, |n| {
                    let rate = i128::from(n.rate_per_s.as_milli()).max(1);
                    let t = div_ceil_i128(i128::from(left.as_milli()) * 1000, rate);
                    self.clock_ms.saturating_add(u64::try_from(t).unwrap_or(u64::MAX))
                });
                out.push(ScheduledReceipt { item: p.item.clone(), location: p.location.clone(), qty: left, due_ms: due, order: Some(p.id) });
            }
        }
        for p in self.supplier_pos.values().filter(|p| p.status.is_open()) {
            for d in p.deliveries.iter().filter(|d| !d.received) {
                out.push(ScheduledReceipt {
                    item: p.item.clone(),
                    location: p.location.clone(),
                    qty: d.qty,
                    due_ms: d.promised_ms,
                    order: Some(p.id),
                });
            }
        }
        out
    }

    /// The components (scrap and yields included) a work order of `qty` good units consumes,
    /// merged per item.
    pub fn kit(&self, item: &ItemId, qty: Qty) -> Result<Vec<(ItemId, Qty)>, ErpError> {
        let mut m: BTreeMap<ItemId, Qty> = BTreeMap::new();
        let start = self.catalog.start_qty(item, qty)?;
        if let Some(bom) = self.catalog.boms.get(item) {
            for l in &bom.lines {
                let q = l.requirement(start)?;
                let e = m.entry(l.component.clone()).or_insert(Qty::ZERO);
                *e = e.plus(q)?;
            }
        }
        Ok(m.into_iter().collect())
    }

    /// Units entering a work order's current operation.
    fn op_qty(&self, wo: &WorkOrder) -> Result<Qty, ErpError> {
        match self.catalog.routings.get(&wo.item) {
            Some(r) if r.has_yield_loss() => Ok(self.catalog.op_input_qtys(&wo.item, wo.qty)?.get(wo.op_index).copied().unwrap_or(wo.qty)),
            _ => Ok(wo.qty),
        }
    }

    /// Where a work order is in its routing.
    fn stage(&self, wo: &WorkOrder) -> Result<Stage, ErpError> {
        let Some(op) = self.catalog.routings.get(&wo.item).and_then(|r| r.operations.get(wo.op_index)) else {
            return Ok(Stage::Done);
        };
        if op.subcontract.is_some() {
            let out = wo.outside.as_ref().filter(|o| o.op == wo.op_index).map(|o| o.back_ms.saturating_sub(o.sent_ms));
            return Ok(Stage::Outside(out));
        }
        Ok(Stage::Machine(op.work_centre.clone(), op.duration(self.op_qty(wo)?)?))
    }

    /// Machine time of a work order's current operation at a work centre.
    fn op_time(&self, wo: &WorkOrder) -> Result<Option<(WorkCentreId, Millis)>, ErpError> {
        match self.stage(wo)? {
            Stage::Machine(wc, t) => Ok(Some((wc, t))),
            _ => Ok(None),
        }
    }

    /// Advances the economy by `dt` milliseconds and returns what happened, in order.
    pub fn step(&mut self, dt: Millis) -> Result<Vec<Event>, ErpError> {
        if dt > MAX_STEP_MS {
            return Err(ErpError::TooLarge { what: "step".into(), limit: MAX_STEP_MS });
        }
        let end = self.clock_ms.checked_add(dt).ok_or_else(|| ErpError::Overflow("clock".into()))?;
        let mut ev = Vec::new();
        for _ in 0..MAX_CHUNKS_PER_STEP {
            self.settle(&mut ev)?;
            self.allocate(&mut ev);
            if self.clock_ms >= end {
                return Ok(ev);
            }
            let next = self.next_event(end)?;
            let chunk = next.saturating_sub(self.clock_ms);
            self.advance(chunk, &mut ev)?;
            self.clock_ms = next;
        }
        Err(ErpError::TooLarge { what: "events in one step".into(), limit: MAX_CHUNKS_PER_STEP as u64 })
    }

    /// Receives due deliveries, expires lots, then finishes due operations, sends work out and
    /// starts orders until nothing changes.
    fn settle(&mut self, ev: &mut Vec<Event>) -> Result<(), ErpError> {
        if !self.supplier_pos.is_empty() {
            self.deliver(ev)?;
        }
        if !self.inventory.lots.is_empty() {
            for (location, item, qty) in self.inventory.expire(self.clock_ms)? {
                ev.push(Event::LotExpired { item, location, qty, at: self.clock_ms });
            }
        }
        let bound = self.work_orders.len().saturating_mul(limits_ops()).saturating_add(2);
        for _ in 0..bound {
            let a = self.finish_ops(ev)?;
            let b = self.start_orders(ev)?;
            let c = self.send_out(ev)?;
            if !a && !b && !c {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Ships, receives and reports late supplier deliveries due by now.
    fn deliver(&mut self, ev: &mut Vec<Event>) -> Result<(), ErpError> {
        let now = self.clock_ms;
        let ids: Vec<u64> = self.supplier_pos.values().filter(|p| p.status.is_open()).map(|p| p.id).collect();
        for id in ids {
            let Some(po) = self.supplier_pos.get(&id) else { continue };
            let transit = self.catalog.suppliers.get(&po.supplier).map_or(0, |s| s.transit_ms);
            let (item, loc) = (po.item.clone(), po.location.clone());
            let mut arrived: Vec<(usize, Qty, Millis)> = Vec::new();
            let mut shipped: Vec<(usize, Qty, Millis)> = Vec::new();
            let mut late: Option<Millis> = None;
            for (k, d) in po.deliveries.iter().enumerate().filter(|(_, d)| !d.received) {
                if !d.shipped && d.arrive_ms.saturating_sub(transit) <= now {
                    shipped.push((k, d.qty, d.promised_ms));
                }
                if d.arrive_ms <= now {
                    arrived.push((k, d.qty, d.arrive_ms.saturating_sub(d.promised_ms)));
                } else if d.promised_ms <= now && !po.late_reported && late.is_none() {
                    late = Some(d.promised_ms);
                }
            }
            for &(k, qty, _) in &shipped {
                if let Some(d) = self.supplier_pos.get_mut(&id).and_then(|p| p.deliveries.get_mut(k)) {
                    d.shipped = true;
                    ev.push(Event::PoShipped { id, item: item.clone(), qty, eta: d.promised_ms, at: now });
                }
            }
            for (k, qty, late_by_ms) in arrived {
                self.stock_in(now, &loc, &item, qty, &format!("PO {id}"))?;
                let Some(po) = self.supplier_pos.get_mut(&id) else { continue };
                if let Some(d) = po.deliveries.get_mut(k) {
                    d.received = true;
                }
                po.received = po.received.plus(qty)?;
                let complete = po.deliveries.iter().all(|d| d.received);
                po.status = if complete { SpoStatus::Received } else { SpoStatus::PartiallyReceived };
                if complete {
                    po.closed_ms = Some(now);
                }
                po.late_reported = false;
                ev.push(Event::PoDelivered { id, item: item.clone(), qty, location: loc.clone(), complete, late_by_ms, at: now });
            }
            if let Some(po) = self.supplier_pos.get_mut(&id) {
                if let Some(promised_ms) = late
                    && po.status.is_open()
                {
                    po.late_reported = true;
                    ev.push(Event::PoLate { id, item: item.clone(), promised_ms, at: now });
                }
                if po.status == SpoStatus::Open && po.deliveries.iter().any(|d| d.shipped && !d.received) {
                    po.status = SpoStatus::InTransit;
                }
            }
        }
        Ok(())
    }

    /// Sends work orders at an outside operation to their subcontractor, paying on sending.
    fn send_out(&mut self, ev: &mut Vec<Event>) -> Result<bool, ErpError> {
        let mut changed = false;
        for id in self.priority_order(WoStatus::InProgress) {
            let Some(wo) = self.work_orders.get(&id) else { continue };
            if !matches!(self.stage(wo)?, Stage::Outside(None)) {
                continue;
            }
            let Some(sub) = self.catalog.routings.get(&wo.item).and_then(|r| r.operations.get(wo.op_index)).and_then(|o| o.subcontract.clone())
            else {
                continue;
            };
            let (op, qty, reported) = (wo.op_index, self.op_qty(wo)?, wo.held_reported);
            let cost = sub.cost(&self.catalog, qty)?;
            if cost > self.credits {
                if !reported {
                    ev.push(Event::SubcontractHeld { id, supplier: sub.supplier.clone(), needed: cost, at: self.clock_ms });
                    if let Some(w) = self.work_orders.get_mut(&id) {
                        w.held_reported = true;
                    }
                }
                continue;
            }
            let sup = self.catalog.supplier(&sub.supplier)?;
            let back_ms = self.clock_ms.saturating_add(sub.lead_time_ms).saturating_add(late_by(self.seed, id, 1_000_000 + op as u64, sup));
            self.credits = self.credits.minus(cost)?;
            if let Some(w) = self.work_orders.get_mut(&id) {
                w.outside = Some(OutsideWork { supplier: sub.supplier.clone(), op, qty, sent_ms: self.clock_ms, back_ms, cost });
                w.op_progress_ms = 0;
                w.held_reported = false;
                w.subcontract_cost = w.subcontract_cost.plus(cost)?;
            }
            ev.push(Event::SentToSubcontractor { id, op, supplier: sub.supplier, qty, back_ms, cost, at: self.clock_ms });
            changed = true;
        }
        Ok(changed)
    }

    fn finish_ops(&mut self, ev: &mut Vec<Event>) -> Result<bool, ErpError> {
        let mut changed = false;
        let ids: Vec<u64> = self.work_orders.values().filter(|w| w.status == WoStatus::InProgress).map(|w| w.id).collect();
        for id in ids {
            while let Some(wo) = self.work_orders.get(&id) {
                let op = wo.op_index;
                match self.stage(wo)? {
                    Stage::Machine(wc, total) => {
                        if wo.op_progress_ms < total {
                            break;
                        }
                        if let Some(w) = self.work_orders.get_mut(&id) {
                            w.op_index += 1;
                            w.op_progress_ms = 0;
                        }
                        ev.push(Event::OperationCompleted { id, op, work_centre: wc, at: self.clock_ms });
                        changed = true;
                    }
                    Stage::Outside(Some(total)) => {
                        if wo.op_progress_ms < total {
                            break;
                        }
                        let wc = self.catalog.routings.get(&wo.item).and_then(|r| r.operations.get(op)).map(|o| o.work_centre.clone());
                        let Some(w) = self.work_orders.get_mut(&id) else { break };
                        let out = w.outside.take();
                        w.op_index += 1;
                        w.op_progress_ms = 0;
                        if let Some(o) = out {
                            ev.push(Event::ReturnedFromSubcontractor { id, op, supplier: o.supplier, at: self.clock_ms });
                        }
                        if let Some(work_centre) = wc {
                            ev.push(Event::OperationCompleted { id, op, work_centre, at: self.clock_ms });
                        }
                        changed = true;
                    }
                    Stage::Outside(None) => break,
                    Stage::Done => {
                        self.complete(id, ev)?;
                        changed = true;
                        break;
                    }
                }
            }
        }
        Ok(changed)
    }

    fn complete(&mut self, id: u64, ev: &mut Vec<Event>) -> Result<(), ErpError> {
        let Some(wo) = self.work_orders.get(&id).cloned() else { return Ok(()) };
        let reference = format!("WO {id}");
        for (item, q) in &wo.reserved {
            self.inventory.issue_reserved(self.clock_ms, &wo.location, item, *q, &reference)?;
        }
        self.stock_in(self.clock_ms, &wo.location, &wo.item, wo.qty, &reference)?;
        let scrapped = self.catalog.start_qty(&wo.item, wo.qty)?.sub_floor(wo.qty);
        if let Some(w) = self.work_orders.get_mut(&id) {
            w.status = WoStatus::Completed;
            w.reserved.clear();
            w.completed_ms = Some(self.clock_ms);
            w.scrapped = scrapped;
        }
        ev.push(Event::WorkOrderCompleted { id, item: wo.item, qty: wo.qty, location: wo.location, at: self.clock_ms });
        Ok(())
    }

    fn priority_order(&self, status: WoStatus) -> Vec<u64> {
        let mut v: Vec<(Millis, u64)> = self.work_orders.values().filter(|w| w.status == status).map(|w| (w.due_ms, w.id)).collect();
        v.sort_unstable();
        v.into_iter().map(|(_, id)| id).collect()
    }

    fn start_orders(&mut self, ev: &mut Vec<Event>) -> Result<bool, ErpError> {
        let mut changed = false;
        for id in self.priority_order(WoStatus::Released) {
            let Some(wo) = self.work_orders.get(&id) else { continue };
            let (item, loc, qty, reported) = (wo.item.clone(), wo.location.clone(), wo.qty, wo.shortage_reported);
            let kit = self.kit(&item, qty)?;
            let short = kit.iter().find_map(|(c, q)| {
                let avail = self.inventory.get(&loc, c).available();
                (avail < *q).then(|| (c.clone(), *q, avail))
            });
            if let Some((c, needed, available)) = short {
                if !reported {
                    ev.push(Event::Shortage { id, item: c, location: loc, needed, available, at: self.clock_ms });
                    if let Some(w) = self.work_orders.get_mut(&id) {
                        w.shortage_reported = true;
                    }
                }
                continue;
            }
            let reference = format!("WO {id}");
            for (c, q) in &kit {
                self.inventory.reserve(self.clock_ms, &loc, c, *q, &reference)?;
            }
            if let Some(w) = self.work_orders.get_mut(&id) {
                w.status = WoStatus::InProgress;
                w.reserved = kit;
                w.shortage_reported = false;
                w.started_ms = Some(self.clock_ms);
            }
            ev.push(Event::WorkOrderStarted { id, item, at: self.clock_ms });
            changed = true;
        }
        Ok(changed)
    }

    /// Gives machines to work orders for the coming chunk and reports newly idle centres.
    fn allocate(&mut self, ev: &mut Vec<Event>) {
        let mut queues: BTreeMap<WorkCentreId, Vec<u64>> = BTreeMap::new();
        for id in self.priority_order(WoStatus::InProgress) {
            let Some(wo) = self.work_orders.get(&id) else { continue };
            if let Ok(Some((wc, _))) = self.op_time(wo) {
                queues.entry(wc).or_default().push(id);
            }
        }
        for (wc_id, wc) in &self.catalog.work_centres {
            let on = wc.shifts.is_on(self.clock_ms);
            let running: Vec<u64> =
                if on { queues.get(wc_id).map(|q| q.iter().take(wc.machines as usize).copied().collect()).unwrap_or_default() } else { Vec::new() };
            let state = self.work_centres.entry(wc_id.clone()).or_default();
            let idle = on && running.is_empty();
            if idle && !state.idle {
                ev.push(Event::WorkCentreIdle { work_centre: wc_id.clone(), at: self.clock_ms });
            }
            state.idle = idle;
            state.running = running;
        }
    }

    /// The next moment anything can change, at most `end`.
    fn next_event(&self, end: Millis) -> Result<Millis, ErpError> {
        let now = self.clock_ms;
        let mut next = end;
        for (wc_id, st) in &self.work_centres {
            if let Some(c) = self.catalog.work_centres.get(wc_id).and_then(|w| w.shifts.next_change(now)) {
                next = next.min(c);
            }
            for id in &st.running {
                let Some(wo) = self.work_orders.get(id) else { continue };
                if let Some((_, total)) = self.op_time(wo)? {
                    next = next.min(now.saturating_add(total.saturating_sub(wo.op_progress_ms)));
                }
            }
        }
        for wo in self.work_orders.values().filter(|w| w.status == WoStatus::InProgress) {
            if let Some(o) = &wo.outside {
                next = next.min(now.saturating_add(o.back_ms.saturating_sub(o.sent_ms).saturating_sub(wo.op_progress_ms)));
            }
        }
        for po in self.supplier_pos.values().filter(|p| p.status.is_open()) {
            let transit = self.catalog.suppliers.get(&po.supplier).map_or(0, |s| s.transit_ms);
            for d in po.deliveries.iter().filter(|d| !d.received) {
                let ship = d.arrive_ms.saturating_sub(transit);
                for t in [d.arrive_ms, ship, d.promised_ms] {
                    if t > now {
                        next = next.min(t);
                    }
                }
            }
        }
        if let Some(t) = self.inventory.next_expiry(now) {
            next = next.min(t);
        }
        for n in self.nodes.values() {
            let Some(po) = self.purchase_orders.values().find(|p| p.node == n.id && p.status == PoStatus::Open) else {
                continue;
            };
            let rate = i128::from(n.rate_per_s.as_milli());
            if rate <= 0 {
                continue;
            }
            let mut need = po.qty.sub_floor(po.received);
            if let Some(r) = n.remaining {
                need = need.min(r);
            }
            let t = div_ceil_i128(i128::from(need.as_milli()) * 1000 - i128::from(n.carry), rate).max(1);
            next = next.min(now.saturating_add(u64::try_from(t).unwrap_or(u64::MAX)));
        }
        Ok(next.max(now))
    }

    fn advance(&mut self, chunk: Millis, ev: &mut Vec<Event>) -> Result<(), ErpError> {
        if chunk == 0 {
            return Ok(());
        }
        let end = self.clock_ms.saturating_add(chunk);
        for w in self.work_orders.values_mut() {
            if w.status == WoStatus::InProgress && w.outside.is_some() {
                w.op_progress_ms = w.op_progress_ms.saturating_add(chunk);
            }
        }
        for st in self.work_centres.values_mut() {
            for id in &st.running {
                if let Some(w) = self.work_orders.get_mut(id) {
                    w.op_progress_ms = w.op_progress_ms.saturating_add(chunk);
                    st.busy_ms = st.busy_ms.saturating_add(chunk);
                }
            }
        }
        let node_ids: Vec<NodeId> = self.nodes.keys().cloned().collect();
        for nid in node_ids {
            self.mine(&nid, chunk, end, ev)?;
        }
        Ok(())
    }

    /// Extracts `chunk` milliseconds' worth from a node into its open orders, oldest first.
    fn mine(&mut self, nid: &NodeId, chunk: Millis, at: Millis, ev: &mut Vec<Event>) -> Result<(), ErpError> {
        let open: Vec<u64> = self.purchase_orders.values().filter(|p| p.node == *nid && p.status == PoStatus::Open).map(|p| p.id).collect();
        let Some(node) = self.nodes.get_mut(nid) else { return Ok(()) };
        if open.is_empty() {
            node.carry = 0;
            return Ok(());
        }
        let total = i128::from(node.rate_per_s.as_milli()) * i128::from(chunk) + i128::from(node.carry);
        let mut out = i64::try_from(total / 1000).unwrap_or(i64::MAX);
        node.carry = i64::try_from(total % 1000).unwrap_or(0);
        if let Some(r) = node.remaining {
            out = out.min(r.as_milli());
        }
        let mut left = out;
        let mut depleted = false;
        for id in &open {
            if left <= 0 {
                break;
            }
            let Some(po) = self.purchase_orders.get_mut(id) else { continue };
            let want = po.qty.sub_floor(po.received).as_milli();
            let give = Qty::milli(want.min(left))?;
            left -= give.as_milli();
            po.received = po.received.plus(give)?;
            let (item, loc) = (po.item.clone(), po.location.clone());
            let done = po.received >= po.qty;
            if done {
                po.status = PoStatus::Received;
                po.closed_ms = Some(at);
            }
            let qty = po.qty;
            self.stock_in(at, &loc, &item, give, &format!("PO {id}"))?;
            if done {
                ev.push(Event::PurchaseReceived { id: *id, item, qty, location: loc, at });
            }
        }
        let delivered = out - left;
        if let Some(node) = self.nodes.get_mut(nid) {
            if left > 0 {
                // Orders filled mid-chunk: the surplus stays in the ground.
                node.carry = 0;
            }
            if let Some(r) = node.remaining {
                let r = r.sub_floor(Qty::milli(delivered)?);
                node.remaining = Some(r);
                depleted = r.is_zero();
            }
        }
        if depleted {
            ev.push(Event::NodeDepleted { node: nid.clone(), at });
            for id in open {
                let Some(po) = self.purchase_orders.get_mut(&id) else { continue };
                if po.status != PoStatus::Open {
                    continue;
                }
                let short = po.qty.sub_floor(po.received);
                let refund = po.price.times(short)?;
                po.status = PoStatus::Cancelled;
                po.closed_ms = Some(at);
                self.credits = self.credits.plus(refund)?;
                ev.push(Event::PurchaseCancelled { id, short, refund, at });
            }
        }
        Ok(())
    }

    /// A 64-bit FNV-1a hash of the state, for lockstep peers to compare each turn. The inventory
    /// ledger is history, not state (how finely deliveries were split depends on step sizes), so
    /// it is left out: economies stepped by `a + b` and by `a` then `b` hash the same.
    pub fn checksum(&self) -> u64 {
        let view = (
            &self.catalog,
            &self.inventory.stock,
            self.clock_ms,
            self.credits,
            &self.nodes,
            &self.work_orders,
            &self.purchase_orders,
            &self.work_centres,
            self.next_order_id,
        );
        let mut bytes = serde_json::to_vec(&view).unwrap_or_default();
        // Purchasing state joins the hash only when used, so economies without it hash as before.
        if self.seed != 0 || !self.supplier_pos.is_empty() || !self.inventory.lots.is_empty() {
            bytes.extend(serde_json::to_vec(&(self.seed, &self.supplier_pos, &self.inventory.lots)).unwrap_or_default());
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// The save-game form.
    pub fn to_json(&self) -> Result<String, ErpError> {
        serde_json::to_string(self).map_err(|e| ErpError::Invalid(format!("save: {e}")))
    }

    /// Reads a save game, rejecting anything oversized or inconsistent.
    pub fn from_json(s: &str) -> Result<Economy, ErpError> {
        if s.len() > MAX_SAVE_BYTES {
            return Err(ErpError::TooLarge { what: "save game bytes".into(), limit: MAX_SAVE_BYTES as u64 });
        }
        let e: Economy = serde_json::from_str(s).map_err(|e| ErpError::Invalid(format!("save: {e}")))?;
        e.validate()?;
        Ok(e)
    }

    /// Checks references and bounds after loading.
    pub fn validate(&self) -> Result<(), ErpError> {
        self.catalog.validate()?;
        self.inventory.validate()?;
        if self.nodes.len() > MAX_NODES {
            return Err(ErpError::TooLarge { what: "resource nodes".into(), limit: MAX_NODES as u64 });
        }
        if self.open_orders() > MAX_OPEN_ORDERS {
            return Err(ErpError::TooLarge { what: "open orders".into(), limit: MAX_OPEN_ORDERS as u64 });
        }
        for (id, n) in &self.nodes {
            if *id != n.id || !(0..1_000_000).contains(&n.carry) {
                return Err(ErpError::Invalid(format!("node `{id}` is inconsistent")));
            }
            self.catalog.item(&n.item)?;
        }
        for (id, w) in &self.work_orders {
            if *id != w.id || *id >= self.next_order_id {
                return Err(ErpError::Invalid(format!("work order {id} is inconsistent")));
            }
            self.catalog.item(&w.item)?;
            let ops = self.catalog.routings.get(&w.item).map_or(0, |r| r.operations.len());
            if w.op_index > ops {
                return Err(ErpError::Invalid(format!("work order {id} is past its routing")));
            }
            for (c, _) in &w.reserved {
                self.catalog.item(c)?;
            }
            if let Some(o) = &w.outside {
                self.catalog.supplier(&o.supplier)?;
                if o.op != w.op_index || o.back_ms < o.sent_ms {
                    return Err(ErpError::Invalid(format!("work order {id} outside work is inconsistent")));
                }
            }
        }
        for (id, p) in &self.supplier_pos {
            if *id != p.id || *id >= self.next_order_id || self.purchase_orders.contains_key(id) || self.work_orders.contains_key(id) {
                return Err(ErpError::Invalid(format!("supplier purchase order {id} is inconsistent")));
            }
            self.catalog.item(&p.item)?;
            self.catalog.supplier(&p.supplier)?;
            if p.deliveries.len() > limits::MAX_DELIVERIES as usize || p.received > p.qty {
                return Err(ErpError::Invalid(format!("supplier purchase order {id} deliveries are inconsistent")));
            }
            let mut sum = Qty::ZERO;
            for d in &p.deliveries {
                sum = sum.plus(d.qty)?;
            }
            if sum != p.qty {
                return Err(ErpError::Invalid(format!("supplier purchase order {id} deliveries do not add up")));
            }
            if let Some(c) = &p.currency {
                self.catalog.fx_rate(c)?;
            }
        }
        for (id, p) in &self.purchase_orders {
            if *id != p.id || *id >= self.next_order_id {
                return Err(ErpError::Invalid(format!("purchase order {id} is inconsistent")));
            }
            if !self.nodes.contains_key(&p.node) {
                return Err(ErpError::UnknownNode(p.node.to_string()));
            }
        }
        for wc in self.work_centres.keys() {
            self.catalog.work_centre(wc)?;
        }
        Ok(())
    }
}

fn limits_ops() -> usize {
    crate::catalog::limits::MAX_OPERATIONS + 2
}
