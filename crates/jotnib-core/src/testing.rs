//! Helpers shared by the tests.

mod odd_texts;

/// Much of this is what code tends to forget.
const PIECES: &[&str] = &[
    "fn a() {\n",
    "}\n",
    "    b\n",
    "x",
    "a, b",
    " ",
    "\t",
    "(",
    "]",
    "\"",
    "'",
    "\r\n",
    "\r",
    "\n",
    "日本",
    "é",
    "e\u{301}",
    "👨‍👩‍👧",
    "\u{a0}",
    "\u{3000}",
    "/*/",
    "<!-->",
    "\u{200b}",
    "\u{2028}",
    "\u{feff}",
    "ß",
    "ﬁ",
    "İ",
    "عرب",
    "// c\n",
    "/* d",
    "*/",
    "# e\n",
    "- f\n",
    "1. g\n",
    "- [ ] h\n",
    "<p class=\"i\">",
    "</p>",
    "{\"k\": [1, 2]}",
    "if l:\n",
    "else:\n",
    "12",
    "-3.5",
    "0xff",
];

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

/// A text of up to so many pieces.
pub fn odd_text(rng: &mut Rng, most: usize) -> String {
    (0..rng.below(most)).map(|_| *rng.pick(PIECES)).collect()
}
