//! A deterministic spread of rectangles, shared by the tests and the benchmark example.
//!
//! Under `tests/common/` so that Cargo treats it as a module rather than a test binary of
//! its own; the example reaches it with `#[path]`, which is how an example and a test share
//! a fixture without either the fixture or the crate growing a public interface for it.

/// A reproducible source of coordinates.
///
/// Not random: a linear congruential sequence with a stated seed, which puts rectangles in
/// an order no index can anticipate while letting a failing run be repeated exactly.
pub(crate) struct Spread(u64);

impl Spread {
    /// A spread that will produce the same values for the same seed, every run.
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next value, in `[0, 1]`.
    pub(crate) fn next(&mut self) -> f64 {
        // Take the high half, which is the part that mixes. Thirty-two bits, which an f64
        // holds exactly, so the spread is reproducible across platforms.
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let bits = u32::try_from(self.0 >> 32).expect("the high half of a u64");
        f64::from(bits) / f64::from(u32::MAX)
    }

    /// The next rectangle: a corner anywhere in a hundred-unit square, and sides up to
    /// `size`.
    pub(crate) fn rect(&mut self, size: f64) -> arpentry_index::Rect {
        let x = self.next() * 100.0;
        let y = self.next() * 100.0;
        arpentry_index::Rect::new([x, y], [x + self.next() * size, y + self.next() * size])
    }
}
