//! Where tiles come from: the capability, and the sources that are not the renderer.

use std::fs::File;
use std::ops::{Range, RangeInclusive};
use std::path::Path;

use arpentry_collection::Rect;
use arpentry_maplibre::vectortile::TileRef;
use arpentry_pmtiles::{Compression, Reader, TileCoord, TileId, TileType};

use crate::tile;

/// Anything that answers with vector tiles.
///
/// Stated as a capability so that the server and the exporter drive the renderer, an
/// archive of tiles made elsewhere, and a composition of both, through one interface.
pub trait TileSource: Send + Sync {
    /// The uncompressed vector tile at `coord`, or `None` where there is nothing.
    ///
    /// # Errors
    ///
    /// Only when a file cannot be read: whatever a source could get wrong about what it
    /// was asked to draw is refused when it is opened.
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError>;

    /// A superset of the tiles at `zoom` that are not `None`, in tile id order, among
    /// those meeting `area`, in metres.
    ///
    /// The area is a hint, not a filter: a source may look only at what lies near it, so
    /// that an export of a corner of the world costs the corner and not the world, but it
    /// may also answer with tiles outside it. [`Coverage::meeting`] keeps the ones inside,
    /// once, for the caller that needs exactly those; [`tile::world`] asks for everything.
    fn coverage(&self, zoom: u8, area: Rect) -> Coverage;
}

/// Why a tile could not be read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TileError {
    #[error(transparent)]
    Archive(#[from] arpentry_pmtiles::Error),
    /// A tile an archive holds is not a vector tile, found when it is decoded to be
    /// stretched.
    #[error("a tile of the archive is not a vector tile: {0}")]
    Decode(#[from] arpentry_maplibre::Error),
}

/// A set of tiles, iterable in tile id order.
///
/// Held as runs of consecutive tile identifiers rather than one identifier per tile. The
/// identifiers of a zoom follow a Hilbert curve, which visits the descendants of a tile one
/// after another, so the descendants of a tile any number of levels down are one run: a
/// relief stretched four levels past its archive covers 256 times the tiles and takes no
/// more room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Sorted, disjoint and not touching: two runs that meet are one.
    runs: Vec<Range<u64>>,
}

impl Coverage {
    /// The set of these tile identifiers, given in any order and with repeats.
    #[must_use]
    pub fn from_ids(mut ids: Vec<u64>) -> Self {
        ids.sort_unstable();
        Self::from_sorted_ids(ids)
    }

    /// The set of these tile identifiers, given in increasing order, repeats allowed.
    fn from_sorted_ids(ids: impl IntoIterator<Item = u64>) -> Self {
        let mut runs: Vec<Range<u64>> = Vec::new();
        for id in ids {
            match runs.last_mut() {
                Some(run) if id < run.end => {}
                Some(run) if run.end == id => run.end += 1,
                _ => runs.push(id..id + 1),
            }
        }
        Self { runs }
    }

    fn from_runs(mut runs: Vec<Range<u64>>) -> Self {
        runs.retain(|run| run.start < run.end);
        runs.sort_unstable_by_key(|run| run.start);
        let mut merged: Vec<Range<u64>> = Vec::with_capacity(runs.len());
        for run in runs {
            match merged.last_mut() {
                Some(last) if last.end >= run.start => last.end = last.end.max(run.end),
                _ => merged.push(run),
            }
        }
        Self { runs: merged }
    }

    /// The tiles, in tile id order.
    pub fn iter(&self) -> impl Iterator<Item = TileCoord> + '_ {
        // Every identifier here was made from a tile, so none is skipped.
        self.runs
            .iter()
            .flat_map(Clone::clone)
            .filter_map(|id| TileId::new(id).map(TileCoord::from))
    }

    /// Whether the set holds a tile.
    #[must_use]
    pub fn contains(&self, coord: TileCoord) -> bool {
        let id = TileId::from(coord).get();
        let index = self.runs.partition_point(|run| run.end <= id);
        self.runs.get(index).is_some_and(|run| run.start <= id)
    }

    /// The tiles of both.
    #[must_use]
    pub fn union(self, other: &Coverage) -> Coverage {
        let mut runs = self.runs;
        runs.extend(other.runs.iter().cloned());
        Coverage::from_runs(runs)
    }

    /// The tiles `levels` zooms below these: every descendant of each of them.
    ///
    /// The descendants of a tile at a given depth are one run of identifiers, because the
    /// curve the identifiers follow visits a tile's quarters one after another, and each of
    /// theirs, all the way down.
    #[must_use]
    pub fn descendants(&self, levels: u8) -> Coverage {
        let first = |zoom: u8| TileCoord::new(zoom, 0, 0).map(|origin| TileId::from(origin).get());
        let runs = self
            .runs
            .iter()
            .filter_map(|run| {
                let zoom = TileCoord::from(TileId::new(run.start)?).z();
                let (above, below) = (first(zoom)?, first(zoom.checked_add(levels)?)?);
                let shift = 2 * u32::from(levels);
                Some(((run.start - above) << shift) + below..((run.end - above) << shift) + below)
            })
            .collect();
        Coverage::from_runs(runs)
    }

    /// The tiles among these at `zoom` whose area meets `area`, in metres.
    ///
    /// The whole zoom costs a copy of the runs; a part of it costs a walk over whichever
    /// is smaller, the block of tiles the area covers or the tiles held.
    #[must_use]
    pub fn meeting(&self, zoom: u8, area: Rect) -> Coverage {
        let Some((columns, rows)) = tile::span(area, zoom, 0.0) else {
            return Coverage::default();
        };
        let last = (1u64 << zoom) - 1;
        let whole =
            |range: &RangeInclusive<u32>| *range.start() == 0 && u64::from(*range.end()) == last;
        if whole(&columns) && whole(&rows) {
            return self.clone();
        }
        Coverage::from_sorted_ids(
            self.within(zoom, columns, rows)
                .into_iter()
                .map(|coord| TileId::from(coord).get()),
        )
    }

    /// The tiles among these at `zoom` whose column and row lie in a block, in tile id
    /// order. Walks whichever of the two is smaller: the block, asking of each tile whether
    /// it is held, or the tiles held, asking of each whether it is in the block.
    fn within(
        &self,
        zoom: u8,
        columns: RangeInclusive<u32>,
        rows: RangeInclusive<u32>,
    ) -> Vec<TileCoord> {
        let side =
            |range: &RangeInclusive<u32>| u64::from(range.end().saturating_sub(*range.start())) + 1;
        if side(&columns) * side(&rows) < self.len() {
            let mut coords: Vec<TileCoord> = columns
                .flat_map(|x| rows.clone().filter_map(move |y| TileCoord::new(zoom, x, y)))
                .filter(|coord| self.contains(*coord))
                .collect();
            coords.sort_by_key(|coord| TileId::from(*coord));
            coords
        } else {
            self.iter()
                .filter(|coord| {
                    coord.z() == zoom && columns.contains(&coord.x()) && rows.contains(&coord.y())
                })
                .collect()
        }
    }

    /// The number of tiles.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.runs.iter().map(|run| run.end - run.start).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
}

/// Compresses a tile the way every tile leaves this crate, served or exported, so that a
/// tile has the same bytes whichever way it was made.
///
/// # Errors
///
/// Never in practice: compressing into memory cannot fail.
pub fn gzip(tile: &[u8]) -> Result<Vec<u8>, TileError> {
    Ok(Compression::Gzip.compress(tile)?)
}

/// The tiles of an archive, made elsewhere -- relief traced from elevation -- and read back
/// decompressed.
#[derive(Debug)]
pub struct Archive {
    reader: Reader<File>,
    /// The tiles the archive holds, by zoom, read once when it is opened.
    coverage: Vec<Coverage>,
}

impl Archive {
    /// Opens an archive of vector tiles.
    ///
    /// Reads its directories whole, which checks them and gives the coverage of every zoom
    /// up front, so that nothing but reading a tile can fail later.
    ///
    /// # Errors
    ///
    /// When the archive cannot be read, or holds tiles other than vector tiles.
    pub fn open(path: &Path) -> Result<Self, arpentry_pmtiles::Error> {
        let reader = Reader::open(path)?;
        if reader.header().tile_type != TileType::Mvt {
            return Err(arpentry_pmtiles::Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} does not hold vector tiles", path.display()),
            )));
        }
        let mut ids: Vec<Vec<u64>> = Vec::new();
        for entry in reader.entries() {
            for id in entry?.tiles() {
                let zoom = usize::from(TileCoord::from(id).z());
                if ids.len() <= zoom {
                    ids.resize(zoom + 1, Vec::new());
                }
                ids[zoom].push(id.get());
            }
        }
        Ok(Self {
            reader,
            coverage: ids.into_iter().map(Coverage::from_ids).collect(),
        })
    }

    /// The deepest zoom the archive holds, which its header states.
    #[must_use]
    pub fn max_zoom(&self) -> u8 {
        self.reader.header().max_zoom
    }
}

impl TileSource for Archive {
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        let Some(stored) = self.reader.tile(coord)? else {
            return Ok(None);
        };
        Ok(Some(
            self.reader.header().tile_compression.decompress(&stored)?,
        ))
    }

    /// The archive's whole coverage at the zoom: it is held ready, so knowing the area
    /// would make nothing cheaper here.
    fn coverage(&self, zoom: u8, _: Rect) -> Coverage {
        self.coverage
            .get(usize::from(zoom))
            .cloned()
            .unwrap_or_default()
    }
}

/// The tiles of a source with each of its layers kept over a range of zooms, and the
/// layers it was given no range for dropped.
///
/// A relief archive is traced at every zoom it can be, and a map draws each of its layers
/// over fewer: the contours only once the interval between them reads as more than a line
/// across every hillside. What the archive holds outside those zooms would be bytes in every
/// tile that a reader downloads and throws away, so a map lays in only the layers it draws
/// at each zoom, as its tileset describes them. The layers kept are copied as they are
/// written, not decoded.
pub struct Drawn {
    source: Box<dyn TileSource>,
    layers: Vec<(String, RangeInclusive<u8>)>,
}

impl Drawn {
    /// The tiles of `source`, each of `layers` kept over its zooms.
    #[must_use]
    pub fn new(source: Box<dyn TileSource>, layers: Vec<(String, RangeInclusive<u8>)>) -> Self {
        Self { source, layers }
    }

    fn draws(&self, name: &str, zoom: u8) -> bool {
        self.layers
            .iter()
            .any(|(layer, zooms)| layer == name && zooms.contains(&zoom))
    }

    fn draws_any(&self, zoom: u8) -> bool {
        self.layers.iter().any(|(_, zooms)| zooms.contains(&zoom))
    }
}

impl TileSource for Drawn {
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        let zoom = coord.z();
        if !self.draws_any(zoom) {
            return Ok(None);
        }
        let Some(tile) = self.source.tile(coord)? else {
            return Ok(None);
        };
        let kept = TileRef::new(&tile).retain_layers(|name| self.draws(name, zoom))?;
        Ok((!kept.is_empty()).then_some(kept))
    }

    /// The source's coverage at the zooms some layer is drawn at, and nothing at the
    /// others: an export does not visit a tile only to find it empty.
    fn coverage(&self, zoom: u8, area: Rect) -> Coverage {
        if self.draws_any(zoom) {
            self.source.coverage(zoom, area)
        } else {
            Coverage::default()
        }
    }
}

impl std::fmt::Debug for Drawn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Drawn")
            .field("layers", &self.layers)
            .finish_non_exhaustive()
    }
}

/// The tiles of several sources, laid end to end.
///
/// A vector tile is nothing but a sequence of layers, so two tiles laid end to end are one
/// tile holding the layers of both. No source layer appears in two sources -- a map refuses
/// a source layer declared twice -- so relief joins the rest of a map without either being
/// decoded.
pub struct Concat {
    sources: Vec<Box<dyn TileSource>>,
}

impl Concat {
    /// The sources, in the order their layers are laid.
    #[must_use]
    pub fn new(sources: Vec<Box<dyn TileSource>>) -> Self {
        Self { sources }
    }
}

impl TileSource for Concat {
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        let mut tile: Option<Vec<u8>> = None;
        for source in &self.sources {
            if let Some(bytes) = source.tile(coord)? {
                tile.get_or_insert_with(Vec::new).extend_from_slice(&bytes);
            }
        }
        Ok(tile)
    }

    fn coverage(&self, zoom: u8, area: Rect) -> Coverage {
        self.sources
            .iter()
            .map(|source| source.coverage(zoom, area))
            .fold(Coverage::default(), |all, coverage| all.union(&coverage))
    }
}

impl std::fmt::Debug for Concat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Concat")
            .field("sources", &self.sources.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(Option<&'static [u8]>, Vec<u64>);

    impl TileSource for Fixed {
        fn tile(&self, _: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
            Ok(self.0.map(<[u8]>::to_vec))
        }

        fn coverage(&self, _: u8, _: Rect) -> Coverage {
            Coverage::from_ids(self.1.clone())
        }
    }

    #[test]
    fn concatenates_tiles_and_unites_coverage() {
        let coord = TileCoord::new(1, 0, 0).unwrap();
        let concat = Concat::new(vec![
            Box::new(Fixed(Some(b"ab"), vec![3, 1])),
            Box::new(Fixed(None, vec![2])),
            Box::new(Fixed(Some(b"cd"), vec![1])),
        ]);
        assert_eq!(concat.tile(coord).unwrap().as_deref(), Some(&b"abcd"[..]));
        let ids: Vec<u64> = concat
            .coverage(1, tile::world())
            .iter()
            .map(|c| TileId::from(c).get())
            .collect();
        assert_eq!(ids, [1, 2, 3]);
        let nothing = Concat::new(vec![Box::new(Fixed(None, vec![]))]);
        assert_eq!(nothing.tile(coord).unwrap(), None);
    }

    #[test]
    fn keeps_each_layer_over_the_zooms_it_is_drawn_at() {
        use arpentry_maplibre::vectortile::{self, Feature, Layer, Tile};

        struct Relief(Vec<u8>);
        impl TileSource for Relief {
            fn tile(&self, _: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
                Ok(Some(self.0.clone()))
            }
            fn coverage(&self, _: u8, _: Rect) -> Coverage {
                Coverage::from_ids(vec![1])
            }
        }
        let layer = |name: &str| Layer {
            name: name.to_owned(),
            extent: 4096,
            features: vec![Feature {
                id: None,
                tags: vec![],
                geometry: geo::Point::new(1.0, 2.0).into(),
            }],
        };
        let relief = vectortile::encode(&Tile {
            layers: vec![layer("hillshade"), layer("contour")],
        });
        let drawn = Drawn::new(
            Box::new(Relief(relief.clone())),
            vec![
                ("hillshade".to_owned(), 0..=16),
                ("contour".to_owned(), 12..=16),
            ],
        );
        let names = |zoom: u8| {
            let coord = TileCoord::new(zoom, 0, 0).unwrap();
            let tile = vectortile::decode(&drawn.tile(coord).unwrap().unwrap()).unwrap();
            tile.layers.into_iter().map(|l| l.name).collect::<Vec<_>>()
        };
        assert_eq!(names(4), ["hillshade"]);
        assert_eq!(names(12), ["hillshade", "contour"]);
        assert_eq!(
            drawn.tile(TileCoord::new(12, 0, 0).unwrap()).unwrap(),
            Some(relief),
            "a tile drawn whole is the archive's bytes"
        );

        // Where nothing is drawn there is no tile, and no coverage to visit.
        let late = Drawn::new(
            Box::new(Relief(vectortile::encode(&Tile {
                layers: vec![layer("contour")],
            }))),
            vec![
                ("contour".to_owned(), 12..=16),
                ("hillshade".to_owned(), 13..=16),
            ],
        );
        assert_eq!(late.tile(TileCoord::new(4, 0, 0).unwrap()).unwrap(), None);
        assert!(late.coverage(4, tile::world()).is_empty());
        assert_eq!(
            late.tile(TileCoord::new(13, 0, 0).unwrap())
                .unwrap()
                .map(|t| t.is_empty()),
            Some(false)
        );
        assert!(!late.coverage(12, tile::world()).is_empty());
    }

    fn id(z: u8, x: u32, y: u32) -> u64 {
        TileId::from(TileCoord::new(z, x, y).unwrap()).get()
    }

    #[test]
    fn keeps_consecutive_tiles_as_one_run() {
        let coverage = Coverage::from_ids(vec![9, 7, 8, 12, 8]);
        assert_eq!(coverage.runs, [7..10, 12..13]);
        assert_eq!(coverage.len(), 4);
        assert!(coverage.contains(TileCoord::from(TileId::new(8).unwrap())));
        assert!(!coverage.contains(TileCoord::from(TileId::new(10).unwrap())));
        let united = coverage.union(&Coverage::from_ids(vec![10, 11]));
        assert_eq!(united, Coverage::from_ids((7..13).collect()));
    }

    /// What `descendants` relies on: the tiles under one tile are one run of identifiers.
    #[test]
    fn the_descendants_of_a_tile_are_every_tile_under_it() {
        for (z, x, y) in [(0, 0, 0), (3, 5, 2), (8, 133, 90), (12, 2130, 1449)] {
            for levels in [1u8, 2, 4] {
                let coverage = Coverage::from_ids(vec![id(z, x, y)]).descendants(levels);
                let scale = 1u32 << levels;
                let mut expected: Vec<u64> = (x * scale..(x + 1) * scale)
                    .flat_map(|cx| {
                        (y * scale..(y + 1) * scale).map(move |cy| id(z + levels, cx, cy))
                    })
                    .collect();
                expected.sort_unstable();
                let found: Vec<u64> = coverage.iter().map(|c| TileId::from(c).get()).collect();
                assert_eq!(found, expected, "{z}/{x}/{y} {levels} levels down");
                assert_eq!(coverage.runs.len(), 1, "one run");
            }
        }
    }

    #[test]
    fn keeps_the_tiles_meeting_an_area() {
        let coverage = Coverage::from_ids(vec![id(4, 0, 0)]).descendants(4);
        assert_eq!(coverage.meeting(8, tile::world()), coverage);
        // The area of one tile: it and, by the shared edges, its eight neighbours.
        let one = tile::area(TileCoord::new(8, 3, 5).unwrap());
        let met = coverage.meeting(8, one);
        assert!(met.contains(TileCoord::new(8, 3, 5).unwrap()));
        assert_eq!(met.len(), 9);
        assert_eq!(
            met,
            Coverage::from_ids(met.iter().map(|c| TileId::from(c).get()).collect())
        );
        let outside = tile::area(TileCoord::new(8, 200, 200).unwrap());
        assert!(coverage.meeting(8, outside).is_empty());
    }

    #[test]
    fn builds_runs_from_sorted_ids_with_repeats() {
        let coverage = Coverage::from_sorted_ids([3, 3, 4, 5, 9, 9]);
        assert_eq!(coverage.runs, [3..6, 9..10]);
    }

    #[test]
    fn keeps_the_tiles_within_a_block_whichever_way_it_walks() {
        let coverage = Coverage::from_ids(vec![id(4, 0, 0)]).descendants(4);
        let small = coverage.within(8, 3..=4, 5..=5);
        assert_eq!(small.len(), 2);
        assert!(
            small
                .windows(2)
                .all(|w| TileId::from(w[0]) < TileId::from(w[1]))
        );
        let large = coverage.within(8, 0..=200, 0..=200);
        assert_eq!(large.len(), 256);
        assert!(
            coverage.within(8, 16..=20, 0..=3).is_empty(),
            "outside the ancestor"
        );
    }
}
