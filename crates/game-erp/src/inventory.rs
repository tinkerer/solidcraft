//! Stock per location (factory): on hand, reserved, and a ledger of every movement.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::catalog::{ItemId, LocationId};
use crate::error::ErpError;
use crate::qty::{Millis, Qty};

/// The ledger keeps this many recent movements; older ones are dropped (the balances stay exact).
pub const LEDGER_CAPACITY: usize = 4_096;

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

    /// Removes unreserved stock.
    pub fn issue(&mut self, at: Millis, loc: &LocationId, item: &ItemId, qty: Qty, reference: &str) -> Result<(), ErpError> {
        let s = self.get(loc, item);
        if s.available() < qty {
            return Err(short(loc, item, qty, s.available()));
        }
        let e = self.entry(loc, item);
        e.on_hand = e.on_hand.minus(qty)?;
        self.log(at, Movement::Issue, loc, item, qty, reference);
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
        Ok(())
    }

    /// Moves unreserved stock between locations.
    pub fn transfer(&mut self, at: Millis, from: &LocationId, to: &LocationId, item: &ItemId, qty: Qty) -> Result<(), ErpError> {
        // Check the receiving side first so a failed receipt cannot lose the issued stock.
        self.get(to, item).on_hand.plus(qty)?;
        self.issue(at, from, item, qty, &format!("transfer to {to}"))?;
        self.receive(at, to, item, qty, &format!("transfer from {from}"))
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
        Ok(())
    }
}

fn short(loc: &LocationId, item: &ItemId, needed: Qty, available: Qty) -> ErpError {
    ErpError::InsufficientStock { item: item.to_string(), location: loc.to_string(), needed: needed.to_string(), available: available.to_string() }
}
