//! Where a tile is, and where it sits in the order of an archive.

use std::fmt;

/// The highest zoom level a tile id fits in: zoom 27 would need ids the specification does
/// not reserve.
pub const MAX_ZOOM: u8 = 26;

/// The number of tiles at every zoom level below the index, `(4^z - 1) / 3`. The last
/// entry is the number of tiles at every zoom level there is, so it is one past the last
/// valid id. Tabulated so that the zoom level of an id is a search.
const ZOOM_OFFSETS: [u64; MAX_ZOOM as usize + 2] = zoom_offsets();

const fn zoom_offsets() -> [u64; MAX_ZOOM as usize + 2] {
    let mut offsets = [0; MAX_ZOOM as usize + 2];
    let mut z = 1;
    while z < offsets.len() {
        offsets[z] = offsets[z - 1] + (1 << (2 * (z - 1)));
        z += 1;
    }
    offsets
}

/// The zoom, column and row of a tile.
///
/// Well formed by construction: [`new`](Self::new) is the one place a zoom or a column is
/// checked, so past it every coordinate has a [`TileId`] and every conversion is
/// infallible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileCoord {
    z: u8,
    x: u32,
    y: u32,
}

impl TileCoord {
    /// A coordinate, or `None` when the zoom is above [`MAX_ZOOM`] or the column or row
    /// is outside the zoom level.
    #[must_use]
    pub fn new(z: u8, x: u32, y: u32) -> Option<Self> {
        if z > MAX_ZOOM {
            return None;
        }
        let size = 1u64 << z;
        (u64::from(x) < size && u64::from(y) < size).then_some(TileCoord { z, x, y })
    }

    /// The zoom level.
    #[must_use]
    pub fn z(self) -> u8 {
        self.z
    }

    /// The column, from the west.
    #[must_use]
    pub fn x(self) -> u32 {
        self.x
    }

    /// The row, from the north.
    #[must_use]
    pub fn y(self) -> u32 {
        self.y
    }
}

impl fmt::Display for TileCoord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.z, self.x, self.y)
    }
}

/// The position of a tile in the order of an archive.
///
/// Tiles are numbered zoom level by zoom level, and within a level along a Hilbert curve,
/// which keeps neighbouring tiles close in the ordering: a viewport maps to a few
/// contiguous ranges of the archive. The order is the archive's own, and it is public
/// because a producer that hands tiles to a writer in this order gets a clustered archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId(u64);

impl TileId {
    /// The number of ids there are: one past the last.
    pub(crate) const COUNT: u64 = ZOOM_OFFSETS[MAX_ZOOM as usize + 1];

    /// An id, or `None` when the number addresses no tile at or below [`MAX_ZOOM`].
    #[must_use]
    pub fn new(id: u64) -> Option<Self> {
        (id < Self::COUNT).then_some(TileId(id))
    }

    /// An id already known to be in range, as one decoded from a validated directory is.
    pub(crate) fn unchecked(id: u64) -> Self {
        debug_assert!(id < Self::COUNT);
        TileId(id)
    }

    /// The id as a number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for TileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// How the curve enters a square. A Hilbert curve fills a square a quarter at a time, up the
/// left side and down the right, and the first and the last quarter it fills turned: with
/// the axes traded, and in the last with both counted from the far side.
#[derive(Clone, Copy, Default)]
struct Turn {
    traded: bool,
    mirrored: bool,
}

impl Turn {
    /// The quarter the curve meets as its `place`-th, from 0 to 3, as its column and its row
    /// of two, and how the curve enters it.
    fn quarter(self, place: u64) -> ((bool, bool), Turn) {
        let (right, top) = (place >= 2, place == 1 || place == 2);
        let (column, row) = if self.traded {
            (top, right)
        } else {
            (right, top)
        };
        let turn = Turn {
            traded: self.traded == top,
            mirrored: self.mirrored ^ (right && !top),
        };
        ((column ^ self.mirrored, row ^ self.mirrored), turn)
    }
}

impl From<TileCoord> for TileId {
    fn from(coord: TileCoord) -> Self {
        let mut turn = Turn::default();
        let position = (0..coord.z).rev().fold(0, |position, bit| {
            let held = (coord.x >> bit & 1 == 1, coord.y >> bit & 1 == 1);
            let place = (0..4)
                .find(|&place| turn.quarter(place).0 == held)
                .expect("the four quarters are the square");
            turn = turn.quarter(place).1;
            position << 2 | place
        });
        TileId(ZOOM_OFFSETS[usize::from(coord.z)] + position)
    }
}

impl From<TileId> for TileCoord {
    fn from(id: TileId) -> Self {
        let z = ZOOM_OFFSETS.partition_point(|&offset| offset <= id.0) - 1;
        let position = id.0 - ZOOM_OFFSETS[z];
        let mut turn = Turn::default();
        let (x, y) = (0..z).rev().fold((0, 0), |(x, y), level| {
            let ((right, top), next) = turn.quarter(position >> (2 * level) & 3);
            turn = next;
            (x << 1 | u32::from(right), y << 1 | u32::from(top))
        });
        #[expect(clippy::cast_possible_truncation, reason = "bounded by MAX_ZOOM")]
        TileCoord { z: z as u8, x, y }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(z: u8, x: u32, y: u32) -> u64 {
        TileId::from(TileCoord::new(z, x, y).unwrap()).get()
    }

    fn coord(id: u64) -> (u8, u32, u32) {
        let c = TileCoord::from(TileId::new(id).unwrap());
        (c.z(), c.x(), c.y())
    }

    #[test]
    fn offsets_count_the_tiles_below_each_zoom() {
        assert_eq!(ZOOM_OFFSETS[0], 0);
        assert_eq!(ZOOM_OFFSETS[1], 1);
        assert_eq!(ZOOM_OFFSETS[2], 5);
        assert_eq!(ZOOM_OFFSETS[3], 21);
        assert_eq!(ZOOM_OFFSETS[26], 1_501_199_875_790_165);
        assert_eq!(TileId::COUNT, 6_004_799_503_160_661);
    }

    #[test]
    fn coordinates_to_ids() {
        assert_eq!(id(0, 0, 0), 0);
        assert_eq!(id(1, 0, 0), 1);
        assert_eq!(id(1, 0, 1), 2);
        assert_eq!(id(1, 1, 1), 3);
        assert_eq!(id(1, 1, 0), 4);
        assert_eq!(id(2, 0, 0), 5);
    }

    #[test]
    fn ids_to_coordinates() {
        assert_eq!(coord(0), (0, 0, 0));
        assert_eq!(coord(1), (1, 0, 0));
        assert_eq!(coord(2), (1, 0, 1));
        assert_eq!(coord(3), (1, 1, 1));
        assert_eq!(coord(4), (1, 1, 0));
        assert_eq!(coord(5), (2, 0, 0));
    }

    #[test]
    fn round_trips_every_tile_up_to_zoom_eight() {
        for z in 0..9 {
            for x in 0..1 << z {
                for y in 0..1 << z {
                    let c = TileCoord::new(z, x, y).unwrap();
                    assert_eq!(TileCoord::from(TileId::from(c)), c);
                }
            }
        }
    }

    #[test]
    fn ids_within_a_zoom_are_a_permutation() {
        let z = 6;
        let mut seen = vec![false; 1 << (2 * z)];
        for x in 0..1 << z {
            for y in 0..1 << z {
                let offset = usize::try_from(id(z, x, y) - ZOOM_OFFSETS[usize::from(z)]).unwrap();
                assert!(!seen[offset]);
                seen[offset] = true;
            }
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn round_trips_the_corners_of_every_zoom() {
        for z in 0..=MAX_ZOOM {
            let last = (1u32 << z) - 1;
            for (x, y) in [(0, 0), (last, 0), (0, last), (last, last)] {
                let c = TileCoord::new(z, x, y).unwrap();
                assert_eq!(TileCoord::from(TileId::from(c)), c);
            }
        }
    }

    #[test]
    fn rejects_coordinates_outside_their_zoom() {
        assert!(TileCoord::new(27, 0, 0).is_none());
        assert!(TileCoord::new(0, 1, 0).is_none());
        assert!(TileCoord::new(0, 0, 1).is_none());
        assert!(TileCoord::new(1, 2, 0).is_none());
        assert!(TileCoord::new(26, 1 << 26, 0).is_none());
        assert!(TileCoord::new(26, (1 << 26) - 1, (1 << 26) - 1).is_some());
    }

    #[test]
    fn rejects_ids_beyond_the_last_zoom() {
        assert!(TileId::new(TileId::COUNT - 1).is_some());
        assert!(TileId::new(TileId::COUNT).is_none());
        assert!(TileId::new(u64::MAX).is_none());
    }
}
