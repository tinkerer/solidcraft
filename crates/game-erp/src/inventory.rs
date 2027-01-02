//! Stock per location (factory): on hand, reserved, and a ledger of every movement.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::catalog::{ItemId, LocationId};
use crate::error::ErpError;
use crate::qty::{Millis, Qty};

/// The ledger keeps this many recent movements; older ones are dropped (the balances stay exact).
pub const LEDGER_CAPACITY: usize = 4_096;
/// Dated lots of one item at one location; past this, a new receipt joins the lot that expires
/// first (its stock then expires early, never late).
pub const MAX_LOTS: usize = 1_000;

/// Stock of a shelf-life item received together, expiring together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lot {
    /// When it arrived.
    pub received_ms: Millis,
    /// When it expires.
    pub expires_ms: Millis,
    /// What is left of it.
    pub qty: Qty,
}

/// Stock of one item at one location.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stock {
    /// Physically there.
    pub on_hand: Qty,
    /// Promised to work orders (part of `on_hand`).
    pub reserved: Qty,
}

impl Stock {
    /// On hand and not reserved.
    pub fn available(&self) -> Qty {
        self.on_hand.sub_floor(self.reserved)
    }
}

/// Why stock moved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Movement {
    /// Stock arrived (a purchase, a finished work order, a starting balance).
    Receipt,
    /// Stock left (consumed by a work order, delivered as a unit, scrapped).
    Issue,
    /// Stock was promised.
    Reserve,
    /// A promise was withdrawn.
    Unreserve,
}

/// One ledger entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transaction {
    /// Sequence number, from 1.
    pub seq: u64,
    /// When.
    pub at: Millis,
    /// What kind of movement.
    pub movement: Movement,
    /// Where.
    pub location: LocationId,
    /// Which item.
    pub item: ItemId,
    /// How much.
    pub qty: Qty,
    /// A short reason ("WO 3", "PO 7", "start").
    pub reference: String,
}

/// All stock of one economy.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inventory {
    /// Stock by location, then item.
    pub stock: BTreeMap<LocationId, BTreeMap<ItemId, Stock>>,
    /// Recent movements, oldest first.
    #[serde(default)]
    pub ledger: VecDeque<Transaction>,
    /// The last sequence number used.
    #[serde(default)]
    pub last_seq: u64,
    /// Dated lots of shelf-life items by location, then item, earliest expiry first. Issues
    /// consume them first-expired-first-out; stock received without a date never expires.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lots: BTreeMap<LocationId, BTreeMap<ItemId, Vec<Lot>>>,
}

impl Inventory {
    /// No stock anywhere.
    pub fn new() -> Inventory {
        Inventory::default()
    }

    /// Stock of an item at a location (zero when there is none).
    pub fn get(&self, loc: &LocationId, item: &ItemId) -> Stock {
        self.stock.get(loc).and_then(|m| m.get(item)).copied().unwrap_or_default()
    }

    /// On hand of an item across every location.
    pub fn total_on_hand(&self, item: &ItemId) -> Qty {
        let mut t = Qty::ZERO;
        for m in self.stock.values() {
            if let Some(s) = m.get(item) {
                t = t.plus(s.on_hand).unwrap_or(Qty::MAX);
            }
        }
        t
    }

    fn entry(&mut self, loc: &LocationId, item: &ItemId) -> &mut Stock {
        self.stock.entry(loc.clone()).or_default().entry(item.clone()).or_default()
    }

    fn log(&mut self, at: Millis, movement: Movement, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) {
        self.last_seq = self.last_seq.saturating_add(1);
        if self.ledger.len() >= LEDGER_CAPACITY {
            self.ledger.pop_front();
        }
        self.ledger.push_back(Transaction {
            seq: self.last_seq,
            at,
            movement,
            location: loc.clone(),
            item: item.clone(),
            qty,
            reference: reference.chars().take(64).collect(),
        });
    }

    /// Adds stock.
    pub fn receive(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        let s = self.entry(loc, item);
        s.on_hand = s.on_hand.plus(qty)?;
        self.log(at, Movement::Receipt, loc, item, qty, reference);
        Ok(())
    }

    /// Adds stock that expires at `expires_ms`, as a dated lot.
    pub fn receive_lot(
        &mut self,
        at: Millis,
        loc: &LocationId,
        item: &ItemId,
        qty: Qty,
        expires_ms: Millis,
        reference: &str,
    ) -> Result<(), ErpError> {
        self.receive(at, loc, item, qty, reference)?;
        self.add_lot(loc, item, Lot { received_ms: at, expires_ms, qty })
    }

    fn add_lot(&mut self, loc: &LocationId, item: &ItemId, lot: Lot) -> Result<(), ErpError> {
        if lot.qty.is_zero() {
            return Ok(());
        }
        let lots = self.lots.entry(loc.clone()).or_default().entry(item.clone()).or_default();
        if lots.len() >= MAX_LOTS {
            if let Some(first) = lots.first_mut() {
                first.qty = first.qty.plus(lot.qty)?;
            }
            return Ok(());
        }
        let pos = lots.partition_point(|l| (l.expires_ms, l.received_ms) <= (lot.expires_ms, lot.received_ms));
        lots.insert(pos, lot);
        Ok(())
    }

    /// Takes `qty` from the dated lots, earliest expiry first, and returns what was taken.
    fn take_lots(&mut self, loc: &LocationId, item: &ItemId, qty: Qty) -> Vec<Lot> {
        let mut taken = Vec::new();
        let Some(m) = self.lots.get_mut(loc) else { return taken };
        let Some(lots) = m.get_mut(item) else { return taken };
        let mut left = qty;
        while !left.is_zero() {
            let Some(first) = lots.first_mut() else { break };
            let q = first.qty.min(left);
            taken.push(Lot { qty: q, ..*first });
            first.qty = first.qty.sub_floor(q);
            left = left.sub_floor(q);
            if first.qty.is_zero() {
                lots.remove(0);
            }
        }
        if lots.is_empty() {
            m.remove(item);
        }
        if m.is_empty() {
            self.lots.remove(loc);
        }
        taken
    }

    /// Dated lots of an item at a location, earliest expiry first.
    pub fn lots_of(&self, loc: &LocationId, item: &ItemId) -> &[Lot] {
        self.lots.get(loc).and_then(|m| m.get(item)).map_or(&[], Vec::as_slice)
    }

    /// The earliest expiry after `now` (for the simulation's next event).
    pub fn next_expiry(&self, now: Millis) -> Option<Millis> {
        self.lots.values().flat_map(|m| m.values()).flat_map(|v| v.iter()).map(|l| l.expires_ms).filter(|&e| e > now).min()
    }

    /// Scraps the unreserved stock of every lot expired by `at` and drops those lots (stock
    /// already promised to a work order is used, not scrapped). Returns what was scrapped.
    pub fn expire(&mut self, at: Millis) -> Result<Vec<(LocationId, ItemId, Qty)>, ErpError> {
        let mut due: Vec<(LocationId, ItemId, Qty)> = Vec::new();
        for (loc, m) in &self.lots {
            for (item, lots) in m {
                let q = lots.iter().filter(|l| l.expires_ms <= at).fold(Qty::ZERO, |a, l| a.plus(l.qty).unwrap_or(Qty::MAX));
                if lots.iter().any(|l| l.expires_ms <= at) {
                    due.push((loc.clone(), item.clone(), q));
                }
            }
        }
        let mut out = Vec::new();
        for (loc, item, q) in due {
            if let Some(lots) = self.lots.get_mut(&loc).and_then(|m| m.get_mut(&item)) {
                lots.retain(|l| l.expires_ms > at);
            }
            if let Some(m) = self.lots.get_mut(&loc) {
                m.retain(|_, v| !v.is_empty());
            }
            self.lots.retain(|_, m| !m.is_empty());
            let scrap = q.min(self.get(&loc, &item).available());
            if !scrap.is_zero() {
                let e = self.entry(&loc, &item);
                e.on_hand = e.on_hand.minus(scrap)?;
                self.log(at, Movement::Issue, &loc, &item, scrap, "expired");
                out.push((loc, item, scrap));
            }
        }
        Ok(out)
    }

    /// Removes unreserved stock.
    pub fn issue(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        let s = self.get(loc, item);
        if s.available() < qty {
            return Err(short(loc, item, qty, s.available()));
        }
        let e = self.entry(loc, item);
        e.on_hand = e.on_hand.minus(qty)?;
        self.log(at, Movement::Issue, loc, item, qty, reference);
        self.take_lots(loc, item, qty);
        Ok(())
    }

    /// Promises unreserved stock.
    pub fn reserve(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        let s = self.get(loc, item);
        if s.available() < qty {
            return Err(short(loc, item, qty, s.available()));
        }
        let e = self.entry(loc, item);
        e.reserved = e.reserved.plus(qty)?;
        self.log(at, Movement::Reserve, loc, item, qty, reference);
        Ok(())
    }

    /// Withdraws a promise (at most what is reserved).
    pub fn unreserve(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) {
        let e = self.entry(loc, item);
        let q = qty.min(e.reserved);
        e.reserved = e.reserved.sub_floor(q);
        self.log(at, Movement::Unreserve, loc, item, q, reference);
    }

    /// Issues stock that was reserved for this purpose (backflushing a work order).
    pub fn issue_reserved(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        let s = self.get(loc, item);
        if s.reserved < qty || s.on_hand < qty {
            return Err(short(loc, item, qty, s.reserved));
        }
        let e = self.entry(loc, item);
        e.reserved = e.reserved.minus(qty)?;
        e.on_hand = e.on_hand.minus(qty)?;
        self.log(at, Movement::Issue, loc, item, qty, reference);
        self.take_lots(loc, item, qty);
        Ok(())
    }

    /// Moves unreserved stock between locations.
    pub fn transfer(&mut self, at: Millis, from: &LocationId, to: &LocationId, item: &ItemId, qty: Qty) -> Result<(), ErpError> {
        // Check the receiving side first so a failed receipt cannot lose the issued stock.
        self.get(to, item).on_hand.plus(qty)?;
        let s = self.get(from, item);
        if s.available() < qty {
            return Err(short(from, item, qty, s.available()));
        }
        let e = self.entry(from, item);
        e.on_hand = e.on_hand.minus(qty)?;
        self.log(at, Movement::Issue, from, item, qty, &format!("transfer to {to}"));
        // Dated lots travel with the stock and keep their expiry.
        let lots = self.take_lots(from, item, qty);
        self.receive(at, to, item, qty, &format!("transfer from {from}"))?;
        for l in lots {
            self.add_lot(to, item, l)?;
        }
        Ok(())
    }

    /// Checks every balance (after reading a save game): reserved never exceeds on hand.
    pub fn validate(&self) -> Result<(), ErpError> {
        for (loc, m) in &self.stock {
            for (item, s) in m {
                if s.reserved > s.on_hand {
                    return Err(ErpError::Invalid(format!("`{item}` at `{loc}` has more reserved than on hand")));
                }
            }
        }
        if self.ledger.len() > LEDGER_CAPACITY {
            return Err(ErpError::TooLarge { what: "ledger".into(), limit: LEDGER_CAPACITY as u64 });
        }
        for (loc, m) in &self.lots {
            for (item, lots) in m {
                if lots.len() > MAX_LOTS {
                    return Err(ErpError::TooLarge { what: format!("lots of `{item}` at `{loc}`"), limit: MAX_LOTS as u64 });
                }
                let mut sum = Qty::ZERO;
                for l in lots {
                    sum = sum.plus(l.qty)?;
                }
                if sum > self.get(loc, item).on_hand {
                    return Err(ErpError::Invalid(format!("lots of `{item}` at `{loc}` hold more than is on hand")));
                }
                if !lots.is_sorted_by_key(|l| (l.expires_ms, l.received_ms)) {
                    return Err(ErpError::Invalid(format!("lots of `{item}` at `{loc}` are out of order")));
                }
            }
        }
        Ok(())
    }
}

fn short(loc: &LocationId, item: &ItemId, needed: Qty, available: Qty) -> ErpError {
    ErpError::InsufficientStock { item: item.to_string(), location: loc.to_string(), needed: needed.to_string(), available: available.to_string() }
}
