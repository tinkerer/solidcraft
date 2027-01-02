//! Timers in game time: "in 2 s, spawn the next wave", "every 0.5 s, fire". A [`crate::World`]
//! fires due timers at the start of each step as [`crate::GameEvent::Message`]s, in due-time
//! order (ties by creation order), so every platform sees them in the same order.
use serde::{Deserialize, Serialize};

use crate::{GameError, ObjectId};

/// The most timers one world may hold.
pub const MAX_TIMERS: usize = 100_000;
/// The shortest repeat period, in seconds (a zero period would fire forever).
pub const MIN_TIMER_PERIOD: f64 = 1e-4;
/// The most times one repeating timer fires in one step; it then skips ahead.
pub const MAX_FIRES_PER_STEP: u32 = 64;
/// The longest delay or period, in seconds (about 31 years).
pub const MAX_TIMER_DELAY: f64 = 1e9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TimerId(pub u64);

/// One pending timer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    pub id: TimerId,
    /// The message name sent when it fires.
    pub name: String,
    /// The object it belongs to (sent as the message's `from`); despawning the object cancels it.
    pub target: Option<ObjectId>,
    /// Game time, in seconds, when it fires next.
    pub due: f64,
    /// Seconds between firings for a repeating timer.
    pub period: Option<f64>,
}

/// A timer that fired, with the game time it was due.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FiredTimer {
    pub id: TimerId,
    pub name: String,
    pub target: Option<ObjectId>,
    pub due: f64,
}

/// The pending timers of a world.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Timers {
    timers: Vec<Timer>,
    next: u64,
}

fn check_delay(v: f64, field: &'static str) -> Result<f64, GameError> {
    if !v.is_finite() {
        return Err(GameError::NotFinite { field });
    }
    if !(0.0..=MAX_TIMER_DELAY).contains(&v) {
        return Err(GameError::Invalid(format!("{field} {v} is outside 0..{MAX_TIMER_DELAY} s")));
    }
    Ok(v)
}

impl Timers {
    fn push(&mut self, name: String, target: Option<ObjectId>, due: f64, period: Option<f64>) -> Result<TimerId, GameError> {
        if self.timers.len() >= MAX_TIMERS {
            return Err(GameError::Invalid(format!("more than {MAX_TIMERS} timers")));
        }
        self.next = self.next.saturating_add(1);
        let id = TimerId(self.next);
        self.timers.push(Timer { id, name, target, due, period });
        Ok(id)
    }

    /// Fires once, `delay` seconds after `now`.
    pub fn after(&mut self, now: f64, delay: f64, name: impl Into<String>, target: Option<ObjectId>) -> Result<TimerId, GameError> {
        let delay = check_delay(delay, "timer delay")?;
        let now = if now.is_finite() { now } else { 0.0 };
        self.push(name.into(), target, now + delay, None)
    }

    /// Fires every `period` seconds, first at `now + period`.
    pub fn every(&mut self, now: f64, period: f64, name: impl Into<String>, target: Option<ObjectId>) -> Result<TimerId, GameError> {
        let period = check_delay(period, "timer period")?;
        if period < MIN_TIMER_PERIOD {
            return Err(GameError::Invalid(format!("timer period {period} s is shorter than {MIN_TIMER_PERIOD} s")));
        }
        let now = if now.is_finite() { now } else { 0.0 };
        self.push(name.into(), target, now + period, Some(period))
    }

    /// Stops a timer; false if there was none.
    pub fn cancel(&mut self, id: TimerId) -> bool {
        let before = self.timers.len();
        self.timers.retain(|t| t.id != id);
        self.timers.len() != before
    }

    /// Stops every timer of an object.
    pub fn cancel_target(&mut self, target: ObjectId) {
        self.timers.retain(|t| t.target != Some(target));
    }

    pub fn clear(&mut self) {
        self.timers.clear();
    }

    pub fn get(&self, id: TimerId) -> Option<&Timer> {
        self.timers.iter().find(|t| t.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Timer> {
        self.timers.iter()
    }

    pub fn len(&self) -> usize {
        self.timers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.timers.is_empty()
    }

    /// Takes every firing due at or before `now`, oldest first; repeating timers are rescheduled.
    pub fn take_due(&mut self, now: f64) -> Vec<FiredTimer> {
        // Half a microsecond of slack: game time is a sum of steps and drifts by a few ulps.
        let now = now + 5e-7;
        let mut fired = Vec::new();
        let mut keep = Vec::with_capacity(self.timers.len());
        for mut t in std::mem::take(&mut self.timers) {
            if !t.due.is_finite() {
                continue;
            }
            let mut fires = 0;
            while t.due <= now && fires < MAX_FIRES_PER_STEP {
                fired.push(FiredTimer { id: t.id, name: t.name.clone(), target: t.target, due: t.due });
                fires += 1;
                match t.period {
                    Some(p) if p.is_finite() && p >= MIN_TIMER_PERIOD => t.due += p,
                    _ => break,
                }
            }
            match t.period {
                None if fires > 0 => {}
                Some(p) if p.is_finite() && p >= MIN_TIMER_PERIOD => {
                    if t.due <= now {
                        // Fell too far behind: skip the missed firings.
                        let behind = ((now - t.due) / p).floor() + 1.0;
                        t.due += behind * p;
                    }
                    keep.push(t);
                }
                Some(_) => {}
                None => keep.push(t),
            }
        }
        self.timers = keep;
        fired.sort_by(|a, b| a.due.total_cmp(&b.due).then(a.id.cmp(&b.id)));
        fired
    }
}
