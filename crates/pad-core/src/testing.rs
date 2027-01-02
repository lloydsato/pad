//! Helpers shared by the tests.

/// A tiny deterministic generator, so a failing fuzz case is always the same
/// failing fuzz case.
pub struct Rng(u64);

impl Rng {
    /// With the environment variable `SEED`, every test takes another path. What
    /// fails then fails again with the same number.
    pub fn new(seed: u64) -> Self {
        let other = std::env::var("SEED").map_or(0, |seed| seed.parse::<u64>().unwrap());
        let seed = seed.wrapping_add(other.wrapping_mul(1_000_003));
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit.max(1) as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}
