//! Fixed-point quantities and money.
//!
//! Lockstep multiplayer needs every client to compute the same economy bit for bit, so no state
//! here is a float. A [`Qty`] counts thousandths of its item's unit of measure (1 kg is 1000
//! milli-kg, so grams map exactly), and [`Money`] counts thousandths of a credit. Every operation
//! is checked: a result past [`Qty::MAX`] or [`Money::MAX`] is an [`ErpError::Overflow`], never a
//! wrap or a panic.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::ErpError;

/// Thousandths per whole unit.
pub const SCALE: i64 = 1000;

/// A non-negative quantity in thousandths of a unit of measure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct Qty(i64);

impl Qty {
    /// Zero.
    pub const ZERO: Qty = Qty(0);
    /// One whole unit.
    pub const ONE: Qty = Qty(SCALE);
    /// The largest quantity the economy accepts: a trillion units.
    pub const MAX: Qty = Qty(1_000_000_000_000_000);

    /// A quantity of whole units.
    pub fn units(n: i64) -> Result<Qty, ErpError> {
        n.checked_mul(SCALE).ok_or_else(|| ErpError::Overflow(format!("{n} units"))).and_then(Qty::milli)
    }

    /// A quantity in thousandths (grams when the unit is kilograms).
    pub fn milli(n: i64) -> Result<Qty, ErpError> {
        if n < 0 {
            return Err(ErpError::InvalidQuantity(format!("negative quantity {n}/1000")));
        }
        if n > Self::MAX.0 {
            return Err(ErpError::Overflow(format!("quantity {n}/1000 is over the limit")));
        }
        Ok(Qty(n))
    }

    /// The raw count of thousandths.
    pub fn as_milli(self) -> i64 {
        self.0
    }

    /// Whether this is zero.
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// `self + other`, checked against [`Qty::MAX`].
    pub fn plus(self, other: Qty) -> Result<Qty, ErpError> {
        Qty::milli(self.0.saturating_add(other.0))
    }

    /// `self - other`, or zero when `other` is larger.
    pub fn sub_floor(self, other: Qty) -> Qty {
        Qty(self.0.saturating_sub(other.0).max(0))
    }

    /// `self - other`, an error when `other` is larger.
    pub fn minus(self, other: Qty) -> Result<Qty, ErpError> {
        if other.0 > self.0 {
            return Err(ErpError::InvalidQuantity(format!("{self} minus {other} is negative")));
        }
        Ok(Qty(self.0 - other.0))
    }

    /// `self * other` (both in units), rounded up to the next thousandth so a requirement is never
    /// understated.
    pub fn times_qty(self, other: Qty) -> Result<Qty, ErpError> {
        let p = i128::from(self.0) * i128::from(other.0);
        from_i128(div_ceil_i128(p, i128::from(SCALE)))
    }

    /// `self * (1000 + permille) / 1000`, rounded up: a quantity grossed up for scrap.
    pub fn with_scrap(self, scrap_permille: u32) -> Result<Qty, ErpError> {
        let p = i128::from(self.0) * (1000 + i128::from(scrap_permille));
        from_i128(div_ceil_i128(p, 1000))
    }

    /// The smallest multiple of `step` that is at least `self` (`self` when `step` is zero).
    pub fn round_up_to(self, step: Qty) -> Result<Qty, ErpError> {
        if step.0 == 0 {
            return Ok(self);
        }
        let n = div_ceil_i128(i128::from(self.0), i128::from(step.0));
        from_i128(n * i128::from(step.0))
    }

    /// The smaller of two quantities.
    pub fn min(self, other: Qty) -> Qty {
        Qty(self.0.min(other.0))
    }

    /// The larger of two quantities.
    pub fn max(self, other: Qty) -> Qty {
        Qty(self.0.max(other.0))
    }

    /// Rounded up to a whole number of units.
    pub fn ceil_units(self) -> Result<Qty, ErpError> {
        self.round_up_to(Qty::ONE)
    }

    /// `ceil(self / per)` in whole units: how many packs of `per` hold `self` (zero when `per`
    /// is zero).
    pub fn packs_of(self, per: Qty) -> Result<Qty, ErpError> {
        if per.0 <= 0 {
            return Ok(Qty::ZERO);
        }
        let n = div_ceil_i128(i128::from(self.0), i128::from(per.0));
        from_i128(n * i128::from(SCALE))
    }
}

fn from_i128(v: i128) -> Result<Qty, ErpError> {
    let n = i64::try_from(v).map_err(|_| ErpError::Overflow(format!("quantity {v}/1000")))?;
    Qty::milli(n)
}

/// Ceiling division for non-negative numerators and positive denominators.
pub(crate) fn div_ceil_i128(n: i128, d: i128) -> i128 {
    if d <= 0 {
        return 0;
    }
    if n <= 0 {
        return n / d;
    }
    (n + d - 1) / d
}

impl TryFrom<i64> for Qty {
    type Error = ErpError;
    fn try_from(v: i64) -> Result<Qty, ErpError> {
        Qty::milli(v)
    }
}

impl From<Qty> for i64 {
    fn from(q: Qty) -> i64 {
        q.0
    }
}

impl fmt::Display for Qty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_fixed(f, self.0)
    }
}

fn write_fixed(f: &mut fmt::Formatter<'_>, v: i64) -> fmt::Result {
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    let whole = a / 1000;
    let frac = a % 1000;
    if frac == 0 {
        write!(f, "{sign}{whole}")
    } else {
        let s = format!("{frac:03}");
        write!(f, "{sign}{whole}.{}", s.trim_end_matches('0'))
    }
}

/// An amount of credits in thousandths. Money may be negative only as a difference; balances and
/// prices are checked to stay within ±[`Money::MAX`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct Money(i64);

impl Money {
    /// No money.
    pub const ZERO: Money = Money(0);
    /// The largest amount the economy accepts: a quadrillion credits.
    pub const MAX: Money = Money(1_000_000_000_000_000_000);

    /// Whole credits.
    pub fn credits(n: i64) -> Result<Money, ErpError> {
        n.checked_mul(SCALE).ok_or_else(|| ErpError::Overflow(format!("{n} credits"))).and_then(Money::milli)
    }

    /// Thousandths of a credit.
    pub fn milli(n: i64) -> Result<Money, ErpError> {
        if n.checked_abs().is_none_or(|a| a > Self::MAX.0) {
            return Err(ErpError::Overflow(format!("money {n}/1000 is over the limit")));
        }
        Ok(Money(n))
    }

    /// The raw count of thousandths.
    pub fn as_milli(self) -> i64 {
        self.0
    }

    /// `self + other`, checked.
    pub fn plus(self, other: Money) -> Result<Money, ErpError> {
        Money::milli(self.0.saturating_add(other.0))
    }

    /// `self - other`, checked.
    pub fn minus(self, other: Money) -> Result<Money, ErpError> {
        Money::milli(self.0.saturating_sub(other.0))
    }

    /// The price of `qty` at `self` per unit, rounded half up to the nearest thousandth.
    pub fn times(self, qty: Qty) -> Result<Money, ErpError> {
        let p = i128::from(self.0) * i128::from(qty.as_milli());
        money_from_i128(round_div(p, i128::from(SCALE)))
    }

    /// `self * num / den`, rounded half up. `den` of zero gives zero.
    pub fn ratio(self, num: i128, den: i128) -> Result<Money, ErpError> {
        if den == 0 {
            return Ok(Money::ZERO);
        }
        money_from_i128(round_div(i128::from(self.0) * num, den))
    }
}

fn money_from_i128(v: i128) -> Result<Money, ErpError> {
    let n = i64::try_from(v).map_err(|_| ErpError::Overflow(format!("money {v}/1000")))?;
    Money::milli(n)
}

/// Division rounding half away from zero.
fn round_div(n: i128, d: i128) -> i128 {
    if d == 0 {
        return 0;
    }
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    if n >= 0 { (n + d / 2) / d } else { -((-n + d / 2) / d) }
}

impl TryFrom<i64> for Money {
    type Error = ErpError;
    fn try_from(v: i64) -> Result<Money, ErpError> {
        Money::milli(v)
    }
}

impl From<Money> for i64 {
    fn from(m: Money) -> i64 {
        m.0
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_fixed(f, self.0)?;
        f.write_str(" cr")
    }
}

/// Simulation time in milliseconds since the economy started.
pub type Millis = u64;

/// Milliseconds in an hour.
pub const HOUR_MS: Millis = 3_600_000;
/// Milliseconds in a minute.
pub const MINUTE_MS: Millis = 60_000;
/// Milliseconds in a day.
pub const DAY_MS: Millis = 24 * HOUR_MS;

/// For `skip_serializing_if`: new fields are left out of saves while unused, so old saves stay
/// byte-identical and hash the same.
pub(crate) fn qty_is_zero(q: &Qty) -> bool {
    q.is_zero()
}

/// For `skip_serializing_if`.
pub(crate) fn money_is_zero(m: &Money) -> bool {
    *m == Money::ZERO
}

/// For `skip_serializing_if`.
pub(crate) fn u32_is_zero(n: &u32) -> bool {
    *n == 0
}

/// For `skip_serializing_if`.
pub(crate) fn u64_is_zero(n: &u64) -> bool {
    *n == 0
}

/// For `skip_serializing_if`.
pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// `ceil(q * 1000 / permille)`: the input that yields `q` when `permille` thousandths survive.
/// `permille` of 0 (unset) or 1000 and above leaves `q` unchanged.
pub(crate) fn gross_for_yield(q: Qty, permille: u32) -> Result<Qty, ErpError> {
    if permille == 0 || permille >= 1000 {
        return Ok(q);
    }
    let n = div_ceil_i128(i128::from(q.as_milli()) * 1000, i128::from(permille));
    from_i128(n)
}

/// A 64-bit FNV-1a hash of some words, for deterministic, seeded variance (supplier reliability).
pub(crate) fn fnv(words: &[u64], text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for w in words {
        for b in w.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// `h:mm` (and `dN` for later days) for reports.
pub fn fmt_time(ms: Millis) -> String {
    let day = ms / (24 * HOUR_MS);
    let h = (ms / HOUR_MS) % 24;
    let m = (ms / MINUTE_MS) % 60;
    if day == 0 { format!("{h:02}:{m:02}") } else { format!("d{day} {h:02}:{m:02}") }
}
