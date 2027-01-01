//! A rectangle of samples.

use std::ops::{Index, IndexMut};

/// A rectangle of `f64` samples in row-major order.
///
/// The sample at `(x, y)` sits at index `y * width + x`. Nothing here says what the
/// samples mean or where they lie on the ground: an elevation grid read from a GeoTIFF and
/// a grid of shades derived from it are the same type, and both index the same way.
///
/// A grid is well-formed by construction -- its length is always `width * height` -- so
/// the algorithms that take one have no size to validate and no error to report.
///
/// A sample that is not a number stands for no data. Contours treat it as below every
/// level, and a shade or an interpolation touching one is itself not a number.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    width: usize,
    height: usize,
    values: Vec<f64>,
}

impl Grid {
    /// A grid of zeros.
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            values: vec![0.0; width * height],
        }
    }

    /// A grid over samples already in row-major order.
    ///
    /// # Panics
    ///
    /// If there are not exactly `width * height` samples.
    #[must_use]
    pub fn from_vec(width: usize, height: usize, values: Vec<f64>) -> Self {
        assert_eq!(
            values.len(),
            width * height,
            "a grid of {width} by {height} holds {} samples, not {}",
            width * height,
            values.len()
        );
        Self {
            width,
            height,
            values,
        }
    }

    /// A grid whose sample at `(x, y)` is `f(x, y)`.
    pub fn from_fn(width: usize, height: usize, mut f: impl FnMut(usize, usize) -> f64) -> Self {
        let mut values = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                values.push(f(x, y));
            }
        }
        Self {
            width,
            height,
            values,
        }
    }

    /// The number of samples in a row.
    #[must_use]
    pub fn width(&self) -> usize {
        self.width
    }

    /// The number of rows.
    #[must_use]
    pub fn height(&self) -> usize {
        self.height
    }

    /// The samples in row-major order.
    #[must_use]
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// The samples in row-major order, without copying them.
    #[must_use]
    pub fn into_values(self) -> Vec<f64> {
        self.values
    }

    /// The sample at `(x, y)`, or `None` outside the grid.
    #[must_use]
    pub fn get(&self, x: usize, y: usize) -> Option<f64> {
        (x < self.width && y < self.height).then(|| self.values[y * self.width + x])
    }

    /// A grid of the same shape with `f` applied to every sample.
    ///
    /// This is how a grid is clamped -- `grid.map(|v| v.clamp(-500.0, 9000.0))` keeps the
    /// artefacts an elevation model carries from dominating what is derived from it -- and
    /// how a shade is inverted, `shade.map(|s| 255.0 - s)`, so that the outline of the
    /// shadows can be traced like a contour.
    #[must_use]
    pub fn map(&self, f: impl FnMut(f64) -> f64) -> Self {
        Self {
            width: self.width,
            height: self.height,
            values: self.values.iter().copied().map(f).collect(),
        }
    }

    /// The smallest and the largest sample, ignoring those that are not a number, or `None`
    /// if there is no such sample.
    ///
    /// This is what decides which levels are worth tracing: only the ones the grid crosses.
    #[must_use]
    pub fn range(&self) -> Option<(f64, f64)> {
        self.values
            .iter()
            .copied()
            .filter(|value| !value.is_nan())
            .fold(None, |range, value| match range {
                None => Some((value, value)),
                Some((min, max)) => Some((min.min(value), max.max(value))),
            })
    }
}

impl Index<(usize, usize)> for Grid {
    type Output = f64;

    /// The sample at `(x, y)`.
    ///
    /// # Panics
    ///
    /// If `(x, y)` is outside the grid.
    fn index(&self, (x, y): (usize, usize)) -> &f64 {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) is outside the grid"
        );
        &self.values[y * self.width + x]
    }
}

impl IndexMut<(usize, usize)> for Grid {
    fn index_mut(&mut self, (x, y): (usize, usize)) -> &mut f64 {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) is outside the grid"
        );
        &mut self.values[y * self.width + x]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::*;

    #[test]
    fn indexes_row_major() {
        let grid = Grid::from_vec(3, 2, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(grid[(0, 0)], 1.0);
        assert_eq!(grid[(2, 0)], 3.0);
        assert_eq!(grid[(0, 1)], 4.0);
        assert_eq!(grid.get(3, 0), None);
        assert_eq!(grid.get(2, 1), Some(6.0));
    }

    #[test]
    fn from_fn_matches_indexing() {
        let grid = Grid::from_fn(4, 3, |x, y| (x * 10 + y) as f64);
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(grid[(x, y)], (x * 10 + y) as f64);
            }
        }
    }

    #[test]
    fn range_ignores_nan() {
        let grid = Grid::from_vec(2, 2, vec![f64::NAN, 3.0, -1.0, 2.0]);
        assert_eq!(grid.range(), Some((-1.0, 3.0)));
        assert_eq!(Grid::new(0, 0).range(), None);
        assert_eq!(Grid::from_vec(1, 1, vec![f64::NAN]).range(), None);
    }

    #[test]
    fn map_keeps_the_shape_and_nan() {
        let grid = Grid::from_vec(3, 1, vec![-10_000.0, f64::NAN, 10_000.0])
            .map(|v| v.clamp(-500.0, 9000.0));
        assert_eq!((grid.width(), grid.height()), (3, 1));
        assert_eq!(grid[(0, 0)], -500.0);
        assert!(grid[(1, 0)].is_nan());
        assert_eq!(grid[(2, 0)], 9000.0);
    }

    #[test]
    #[should_panic(expected = "holds 6 samples, not 5")]
    fn from_vec_checks_length() {
        let _ = Grid::from_vec(3, 2, vec![0.0; 5]);
    }
}
