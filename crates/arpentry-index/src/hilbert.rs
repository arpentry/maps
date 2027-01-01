//! The order a packed index wants its entries in.

/// The position of a point along a Hilbert curve that fills the whole `u32` grid.
///
/// A Hilbert curve visits every cell of a grid in an order where cells that are close
/// along the curve are close on the grid. Sorting what an index holds by the key of its
/// centre therefore places neighbours next to each other, which is what makes a packed
/// index tight -- a node covers a compact patch rather than a stripe -- and what makes the
/// records it points at, written in the same order, share pages on disk.
///
/// Distinct points have distinct keys, so a sort by key is a total order up to points that
/// coincide; a caller that needs determinism breaks those ties itself.
#[must_use]
pub fn hilbert(x: u32, y: u32) -> u64 {
    // The curve fills a square by filling its quarters in turn, in the shape of a U: up the
    // left side and down the right. Within the first and the last it does so turned, which
    // for the bits below amounts to trading the axes, and in the last to also counting both
    // from the far side. So two flags carried down the bits say how the quarter is turned,
    // and no coordinate is ever moved.
    let (mut traded, mut mirrored) = (false, false);
    (0..u32::BITS).rev().fold(0, |key, bit| {
        let side = |value: u32| (value >> bit & 1 == 1) != mirrored;
        let (right, top) = if traded {
            (side(y), side(x))
        } else {
            (side(x), side(y))
        };
        if !top {
            traded = !traded;
            mirrored ^= right;
        }
        key << 2 | u64::from(right) << 1 | u64::from(right != top)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The curve of order one visits the four quadrants in the shape of a U.
    #[test]
    fn visits_the_quadrants_in_order() {
        let half = 1u32 << 31;
        let order: Vec<u64> = [(0, 0), (0, half), (half, half), (half, 0)]
            .iter()
            .map(|&(x, y)| hilbert(x, y))
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
    }

    /// Consecutive keys are always adjacent cells: the curve never jumps.
    #[test]
    fn steps_between_neighbours() {
        // A 16 by 16 corner of the grid is visited whole before the curve leaves it, because
        // the grid is a power of two.
        let mut cells: Vec<(u64, u32, u32)> = (0..16u32)
            .flat_map(|x| (0..16u32).map(move |y| (hilbert(x, y), x, y)))
            .collect();
        cells.sort_unstable();
        for pair in cells.windows(2) {
            let (_, x0, y0) = pair[0];
            let (_, x1, y1) = pair[1];
            assert_eq!(x0.abs_diff(x1) + y0.abs_diff(y1), 1, "{pair:?}");
        }
        assert_eq!(cells[0].0, 0);
        assert_eq!(cells[255].0, 255, "the corner fills the first 256 keys");
    }

    #[test]
    fn distinct_points_have_distinct_keys() {
        let corners = [(0, 0), (u32::MAX, 0), (0, u32::MAX), (u32::MAX, u32::MAX)];
        let mut keys: Vec<u64> = corners.iter().map(|&(x, y)| hilbert(x, y)).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 4);
    }
}
