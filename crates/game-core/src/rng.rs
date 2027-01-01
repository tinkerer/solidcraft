//! A seeded random number generator that gives the same numbers on every platform, so replays
//! and lockstep multiplayer agree. It never asks the platform for randomness: the seed is the
//! only source. Its state saves with a game, so a loaded save continues the same sequence.
//!
//! The generator is xoshiro256** (Blackman and Vigna, public domain), seeded through SplitMix64.
//! Its transcendental maths (angles, Gaussian samples) goes through `cad_geom::det`.
use serde::{Deserialize, Serialize};

use crate::Vec3;

/// A deterministic random number generator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rng {
    state: [u64; 4],
}

impl Default for Rng {
    fn default() -> Self {
        Rng::new(0)
    }
}

fn splitmix64(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Rng {
    /// A generator whose sequence depends only on `seed`.
    pub fn new(seed: u64) -> Rng {
        let mut x = seed;
        let mut state = [splitmix64(&mut x), splitmix64(&mut x), splitmix64(&mut x), splitmix64(&mut x)];
        if state == [0; 4] {
            state[0] = 1;
        }
        Rng { state }
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        // An all-zero state (only from a hand-edited save) would repeat zero forever.
        if self.state == [0; 4] {
            *self = Rng::new(0);
        }
        let s = &mut self.state;
        let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        result
    }

    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// A number in `0.0..1.0` (53 random bits).
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// A number in `lo..hi` (the bounds in either order; `lo` if either is not finite).
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        if !(lo.is_finite() && hi.is_finite()) {
            return if lo.is_finite() { lo } else { 0.0 };
        }
        let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let v = a + (b - a) * self.next_f64();
        if v.is_finite() { v.clamp(a, b) } else { a }
    }

    /// A whole number in `0..n`, without bias (0 when `n` is 0).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        // Lemire's multiply-and-reject.
        let threshold = n.wrapping_neg() % n;
        loop {
            let m = u128::from(self.next_u64()) * u128::from(n);
            if (m as u64) >= threshold {
                return (m >> 64) as u64;
            }
        }
    }

    /// A whole number in `lo..=hi` (the bounds in either order).
    pub fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let span = b.wrapping_sub(a) as u64;
        if span == u64::MAX {
            return self.next_u64() as i64;
        }
        a.wrapping_add(self.below(span + 1) as i64)
    }

    /// True with probability `p` (clamped to 0..1; NaN is never).
    pub fn chance(&mut self, p: f64) -> bool {
        if p.is_nan() {
            return false;
        }
        self.next_f64() < p.clamp(0.0, 1.0)
    }

    /// One item, or `None` for an empty slice.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        let i = self.below(items.len() as u64) as usize;
        items.get(i)
    }

    /// Shuffles in place (Fisher–Yates).
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            items.swap(i, j);
        }
    }

    /// An angle in `0..2π`.
    pub fn angle(&mut self) -> f64 {
        self.next_f64() * std::f64::consts::TAU
    }

    /// A direction spread evenly over the unit sphere.
    pub fn unit_vector(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let (s, c) = cad_geom::det::sin_cos(self.angle());
        let r = cad_geom::det::sqrt((1.0 - z * z).max(0.0));
        [r * c, r * s, z]
    }

    /// A point spread evenly inside the unit disc, as `[x, y]`.
    pub fn in_unit_disc(&mut self) -> [f64; 2] {
        let r = cad_geom::det::sqrt(self.next_f64());
        let (s, c) = cad_geom::det::sin_cos(self.angle());
        [r * c, r * s]
    }

    /// A sample of the normal distribution (Box–Muller); `mean` if either argument is not finite.
    pub fn normal(&mut self, mean: f64, std_dev: f64) -> f64 {
        if !(mean.is_finite() && std_dev.is_finite()) {
            return if mean.is_finite() { mean } else { 0.0 };
        }
        let u1 = 1.0 - self.next_f64(); // 0 < u1 <= 1, so ln is finite
        let u2 = self.next_f64();
        let r = cad_geom::det::sqrt(-2.0 * cad_geom::det::ln(u1));
        let v = mean + std_dev * r * cad_geom::det::cos(std::f64::consts::TAU * u2);
        if v.is_finite() { v } else { mean }
    }

    /// A new generator seeded from this one, for a sub-system that should not disturb this
    /// one's sequence when it draws more or fewer numbers.
    pub fn fork(&mut self) -> Rng {
        Rng::new(self.next_u64())
    }
}
