//! Errors. Every input is hostile (save games, mods, assembly trees from designs), so every
//! failure is a value, never a panic.

use thiserror::Error;

/// What went wrong in the economy.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ErpError {
    /// A quantity was negative or otherwise meaningless.
    #[error("invalid quantity: {0}")]
    InvalidQuantity(String),
    /// A number went past the economy's limits.
    #[error("overflow: {0}")]
    Overflow(String),
    /// An item was named that the catalog does not have.
    #[error("unknown item `{0}`")]
    UnknownItem(String),
    /// A work centre was named that the catalog does not have.
    #[error("unknown work centre `{0}`")]
    UnknownWorkCentre(String),
    /// A resource node was named that the economy does not have.
    #[error("unknown resource node `{0}`")]
    UnknownNode(String),
    /// An order id that does not exist.
    #[error("unknown order {0}")]
    UnknownOrder(u64),
    /// Something was defined twice.
    #[error("duplicate {0}")]
    Duplicate(String),
    /// A bill of materials contains its own parent, directly or further down.
    #[error("bill of materials cycle: {}", .0.join(" -> "))]
    BomCycle(Vec<String>),
    /// A structure is deeper or larger than the economy allows.
    #[error("too large: {what} (limit {limit})")]
    TooLarge {
        /// What was too large.
        what: String,
        /// The limit that was exceeded.
        limit: u64,
    },
    /// Not enough unreserved stock for an issue or reservation.
    #[error("not enough `{item}` at `{location}`: need {needed}, have {available}")]
    InsufficientStock {
        /// The item.
        item: String,
        /// The stock location.
        location: String,
        /// What was asked for.
        needed: String,
        /// What was free.
        available: String,
    },
    /// Not enough credits to buy.
    #[error("not enough credits: need {needed}, have {available}")]
    InsufficientFunds {
        /// The price.
        needed: String,
        /// The balance.
        available: String,
    },
    /// The request does not fit the current state (for example releasing a completed order).
    #[error("invalid state: {0}")]
    InvalidState(String),
    /// Master data that does not make sense.
    #[error("invalid: {0}")]
    Invalid(String),
}
