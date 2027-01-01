//! Answering the zooms past the deepest one a source holds, by stretching its tiles.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use arpentry_maplibre::vectortile::{self, BUFFER, EXTENT, Feature, Layer, Tile};
use arpentry_pmtiles::TileCoord;
use geo::winding_order::WindingOrder;
use geo::{Coord, Geometry, MapCoords, Polygon, Rect, Winding};

use crate::cover::{self, Cover, Grid, Mask};
use crate::render::drawable;
use crate::source::{Coverage, TileError, TileSource};

/// How many decoded ancestors are kept, by all threads together and by each for itself.
///
/// One ancestor answers four children at the level below it and 256 four levels down, and
/// a reader asks for neighbours together, so decoding it once is the difference between a
/// decode per tile and one per neighbourhood. Sixteen because a reader looking at one place
/// is over a handful of ancestors at once, and small enough that what is held is counted in
/// tens of megabytes.
const ANCESTORS: usize = 16;

/// A source that answers the zooms past the deepest one another source holds, with the part
/// of its deepest tile that covers them, magnified to fill them.
///
/// This is what a client does with a source that stops before the zooms it is asked for,
/// done here for the relief, which travels in the tiles of a map and so cannot ask a client
/// to do it: the map's source runs as deep as the map draws, a reader never overzooms it,
/// and where the relief's archive stops, the relief would stop mid-map.
///
/// What comes out is what a stretched tile is, no better: the same shapes, magnified, so a
/// contour traced for zoom 12 stays a zoom 12 contour when it is read at 16. That is the
/// only answer tiles alone can give. A tile is cut out of its ancestor rather than copied:
/// a stretched tile carrying the whole of its ancestor would be the same bytes as its
/// siblings, and mostly outside the frame of each.
pub struct Overzoom<S> {
    source: S,
    /// The deepest zoom the source answers, and so the one stretched from.
    from: u8,
    /// The deepest zoom the subject is drawn at, past which there is nothing.
    to: u8,
    ancestors: Ancestors,
}

/// The most recently decoded ancestors of one source: those any thread decoded, and
/// before them those the asking thread used itself.
///
/// Two readers want different things of it. A page asks for a neighbourhood of tiles on
/// whichever threads answer, so what one thread decoded the others must find: the shared
/// ancestors, oldest first, read far more often than written. An export has every core
/// drawing its own run of tiles under its own ancestors, sixty-four cores under more
/// ancestors than are shared, so each would push another's out and nearly every tile
/// would decode its ancestor again and take the write lock to say so. So a thread looks
/// first at the ancestors it used last, which no other thread can push out and no lock
/// guards, and a run of tiles decodes each of its ancestors once.
///
/// Two threads arriving on a cold ancestor together both decode it, which costs a decode
/// and spares a lock held across one.
pub(crate) struct Ancestors {
    /// Which source these are the ancestors of, among all those open: what a thread kept
    /// for one source is not found for another.
    source: u64,
    shared: RwLock<Recent>,
}

/// Decoded ancestors by the source they belong to and their coordinate, oldest first.
type Recent = VecDeque<((u64, TileCoord), Arc<Ancestor>)>;

thread_local! {
    /// The ancestors this thread used last, of every source. They are let go as others
    /// come, not when their source is closed: at most [`ANCESTORS`] a thread.
    static OWN: RefCell<Recent> = RefCell::new(VecDeque::with_capacity(ANCESTORS));
}

/// Holds a decoded ancestor, letting the oldest go when there are too many.
fn keep(recent: &mut Recent, key: (u64, TileCoord), tile: Arc<Ancestor>) {
    if recent.len() == ANCESTORS {
        recent.pop_front();
    }
    recent.push_back((key, tile));
}

fn find(recent: &Recent, key: (u64, TileCoord)) -> Option<Arc<Ancestor>> {
    recent
        .iter()
        .find(|(held, _)| *held == key)
        .map(|(_, tile)| Arc::clone(tile))
}

impl Ancestors {
    pub(crate) fn new() -> Self {
        static SOURCES: AtomicU64 = AtomicU64::new(0);
        Self {
            source: SOURCES.fetch_add(1, Ordering::Relaxed),
            shared: RwLock::new(VecDeque::with_capacity(ANCESTORS)),
        }
    }

    /// The decoded ancestor at a coordinate, if this thread or any other holds it.
    pub(crate) fn get(&self, coord: TileCoord) -> Option<Arc<Ancestor>> {
        let key = (self.source, coord);
        if let Some(tile) = OWN.with_borrow(|own| find(own, key)) {
            return Some(tile);
        }
        let shared = self.shared.read().unwrap_or_else(PoisonError::into_inner);
        let tile = find(&shared, key)?;
        drop(shared);
        OWN.with_borrow_mut(|own| keep(own, key, Arc::clone(&tile)));
        Some(tile)
    }

    /// Holds a decoded ancestor, for this thread and for the others.
    pub(crate) fn insert(&self, coord: TileCoord, tile: Arc<Ancestor>) {
        let key = (self.source, coord);
        OWN.with_borrow_mut(|own| keep(own, key, Arc::clone(&tile)));
        let mut shared = self.shared.write().unwrap_or_else(PoisonError::into_inner);
        keep(&mut shared, key, tile);
    }
}

/// The tile at `from` that a deeper coordinate is cut from, or `None` when the coordinate
/// is not below that zoom.
pub(crate) fn ancestor_of(coord: TileCoord, from: u8) -> Option<TileCoord> {
    let levels = coord.z().checked_sub(from)?;
    TileCoord::new(from, coord.x() >> levels, coord.y() >> levels)
}

/// How many cells across an ancestor's grid, its border included.
///
/// A child six levels down is a sixty-fourth of the ancestor across, so at sixty-four
/// cells a child's window is a few cells, and the grid answers for it what the features
/// would have to be cut to find: an ocean floor covers it whole, or misses it.
const CELLS: u32 = 64;

/// A decoded tile that children are cut from, with each feature masked once over a grid:
/// a child asks of the cells under its window which features reach them and whether any
/// covers them whole, and an ancestor answers that for four children, or for four thousand
/// six levels down, without a vertex being looked at.
pub(crate) struct Ancestor {
    layers: Vec<AncestorLayer>,
}

impl Ancestor {
    /// Decodes a vector tile into one that children can be cut from.
    ///
    /// # Errors
    ///
    /// When the bytes are not a vector tile.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, TileError> {
        Ok(Self::from(vectortile::decode(bytes)?))
    }

    /// The part of this tile, which lies at `at`, that covers the deeper `coord`, magnified
    /// to fill it: what a stretched tile is, no better.
    pub(crate) fn cut(&self, at: TileCoord, coord: TileCoord) -> Tile {
        stretch(self, at, coord)
    }
}

struct AncestorLayer {
    name: String,
    extent: u32,
    grid: Grid,
    /// The features that have coordinates, each with its mask and, for a polygon, the way
    /// its outline is wound, which a child that it covers whole is wound the same way. One
    /// with no coordinates has nothing to draw.
    features: Vec<(Mask, Option<WindingOrder>, Feature)>,
    /// For each cell, row by row, the features whose mask is not outside it.
    cells: Vec<Vec<u32>>,
}

impl From<Tile> for Ancestor {
    fn from(tile: Tile) -> Self {
        Self {
            layers: tile.layers.into_iter().map(AncestorLayer::from).collect(),
        }
    }
}

impl From<Layer> for AncestorLayer {
    fn from(layer: Layer) -> Self {
        let border = f64::from(BUFFER * layer.extent / EXTENT);
        let grid = Grid::new(-border, f64::from(layer.extent) + border, CELLS);
        let mut cells: Vec<Vec<u32>> = vec![Vec::new(); (CELLS * CELLS) as usize];
        let features: Vec<(Mask, Option<WindingOrder>, Feature)> = layer
            .features
            .into_iter()
            .filter_map(|feature| {
                let mask = grid.mask(&feature.geometry)?;
                let winding = match &feature.geometry {
                    Geometry::Polygon(polygon) => polygon.exterior().winding_order(),
                    Geometry::MultiPolygon(polygons) => polygons
                        .0
                        .first()
                        .and_then(|polygon| polygon.exterior().winding_order()),
                    _ => None,
                };
                Some((mask, winding, feature))
            })
            .collect();
        for (position, (mask, _, _)) in (0u32..).zip(&features) {
            for (x, y) in mask.cells() {
                cells[(y * CELLS + x) as usize].push(position);
            }
        }
        Self {
            name: layer.name,
            extent: layer.extent,
            grid,
            features,
            cells,
        }
    }
}

impl<S: TileSource> Overzoom<S> {
    /// A source answering what `source` answers up to `from`, and stretching its tiles at
    /// `from` over the zooms below it, down to `to`.
    #[must_use]
    pub fn new(source: S, from: u8, to: u8) -> Self {
        Self {
            source,
            from,
            to,
            ancestors: Ancestors::new(),
        }
    }

    /// The decoded tile a coordinate is stretched from, read through the source the first
    /// time.
    fn ancestor(&self, coord: TileCoord) -> Result<Option<Arc<Ancestor>>, TileError> {
        if let Some(tile) = self.ancestors.get(coord) {
            return Ok(Some(tile));
        }
        let Some(bytes) = self.source.tile(coord)? else {
            return Ok(None);
        };
        let tile = Arc::new(Ancestor::decode(&bytes)?);
        self.ancestors.insert(coord, Arc::clone(&tile));
        Ok(Some(tile))
    }
}

impl<S: TileSource> TileSource for Overzoom<S> {
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        if coord.z() <= self.from {
            return self.source.tile(coord);
        }
        if coord.z() > self.to {
            return Ok(None);
        }
        let Some(ancestor) = ancestor_of(coord, self.from) else {
            return Ok(None);
        };
        let Some(tile) = self.ancestor(ancestor)? else {
            return Ok(None);
        };
        Ok(Some(vectortile::encode(&tile.cut(ancestor, coord))))
    }

    fn coverage(&self, zoom: u8, area: arpentry_collection::Rect) -> Coverage {
        if zoom <= self.from {
            self.source.coverage(zoom, area)
        } else if zoom > self.to {
            Coverage::default()
        } else {
            self.source
                .coverage(self.from, area)
                .descendants(zoom - self.from)
        }
    }
}

impl<S> std::fmt::Debug for Overzoom<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Overzoom")
            .field("from", &self.from)
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

/// The part of an ancestor that covers a deeper tile, magnified into it, layer by layer.
fn stretch(tile: &Ancestor, ancestor: TileCoord, coord: TileCoord) -> Tile {
    Tile {
        layers: tile
            .layers
            .iter()
            .map(|layer| stretch_layer(layer, ancestor, coord))
            .collect(),
    }
}

/// Stretches one layer, which keeps its name and extent and loses the features that fall
/// outside the child's window.
///
/// The child keeps the border every tile carries, so a shape leaving it arrives at the same
/// place in the tile beside it, stretched or traced. The cells under that window name the
/// features that reach it, and each one's mask says what the cut would find: a polygon
/// that covers the window gives the window, wound as its outline is, which is what the cut
/// gives for a ring around the window; one that misses it gives nothing; and one with an
/// edge in the window is cut by the tile's own clip, the one the renderer uses, so a
/// stretched tile and a drawn one are cut alike. What is kept is then magnified.
///
/// A layer left with no features is still written: the relief names its layers in every
/// tile it traces, empty ones included, and a stretched tile says the same as its ancestor.
fn stretch_layer(layer: &AncestorLayer, ancestor: TileCoord, coord: TileCoord) -> Layer {
    let levels = coord.z() - ancestor.z();
    let scale = f64::from(1u32 << levels);
    let extent = f64::from(layer.extent);
    let side = extent / scale;
    // Where the child sits inside the ancestor, in the ancestor's coordinates.
    let left = f64::from(coord.x() - (ancestor.x() << levels)) * side;
    let top = f64::from(coord.y() - (ancestor.y() << levels)) * side;
    let border = BUFFER * layer.extent / EXTENT;
    let margin = f64::from(border) / scale;
    let window = Rect::new(
        Coord {
            x: left - margin,
            y: top - margin,
        },
        Coord {
            x: left + side + margin,
            y: top + side + margin,
        },
    );
    let (columns, rows) = layer.grid.cells_of(window);
    let mut candidates: Vec<u32> = Vec::new();
    for y in rows.clone() {
        for x in columns.clone() {
            candidates.extend_from_slice(&layer.cells[(y * CELLS + x) as usize]);
        }
    }
    // In the ancestor's order, each once, so the child says what the ancestor says.
    candidates.sort_unstable();
    candidates.dedup();
    let features = candidates
        .into_iter()
        .filter_map(|position| {
            let (mask, winding, feature) = &layer.features[position as usize];
            let kept = match mask.cover(columns.clone(), rows.clone()) {
                Cover::Missed => return None,
                Cover::Covered => {
                    Geometry::Polygon(Polygon::new(cover::square(window, (*winding)?), Vec::new()))
                }
                Cover::Mixed => vectortile::clip_within(&feature.geometry, window)?,
            };
            let magnified = kept.map_coords(|c| Coord {
                x: (c.x - left) * scale,
                y: (c.y - top) * scale,
            });
            Some(Feature {
                id: feature.id,
                tags: feature.tags.clone(),
                geometry: drawable(magnified)?,
            })
        })
        .collect();
    Layer {
        name: layer.name.clone(),
        extent: layer.extent,
        features,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arpentry_maplibre::vectortile::Value;
    use arpentry_pmtiles::TileId;
    use geo::{BoundingRect, Geometry, line_string, polygon};

    use super::*;

    fn square(min: f64, max: f64) -> Geometry<f64> {
        polygon![(x: min, y: min), (x: max, y: min), (x: max, y: max), (x: min, y: max)].into()
    }

    fn feature(geometry: Geometry<f64>) -> Feature {
        Feature {
            id: Some(7),
            tags: vec![("level".into(), Value::from("1000"))],
            geometry,
        }
    }

    fn layer(features: Vec<Feature>) -> Tile {
        Tile {
            layers: vec![Layer {
                name: "hillshade".into(),
                extent: EXTENT,
                features,
            }],
        }
    }

    fn coord(z: u8, x: u32, y: u32) -> TileCoord {
        TileCoord::new(z, x, y).unwrap()
    }

    fn bounds(tile: &Tile) -> Vec<[f64; 4]> {
        tile.layers[0]
            .features
            .iter()
            .map(|f| {
                let b = f.geometry.bounding_rect().unwrap();
                [b.min().x, b.min().y, b.max().x, b.max().y]
            })
            .collect()
    }

    #[test]
    fn magnifies_the_window_to_fill_the_tile() {
        let ancestor = layer(vec![feature(square(0.0, 2048.0))]);
        let child = stretch(
            &Ancestor::from(ancestor),
            coord(12, 10, 10),
            coord(13, 20, 20),
        );
        assert_eq!(bounds(&child), [[0.0, 0.0, 4096.0, 4096.0]]);
    }

    #[test]
    fn magnifies_across_several_levels() {
        let ancestor = layer(vec![feature(square(1024.0, 2048.0))]);
        let child = stretch(
            &Ancestor::from(ancestor),
            coord(12, 10, 10),
            coord(14, 41, 41),
        );
        assert_eq!(bounds(&child), [[0.0, 0.0, 4096.0, 4096.0]]);
    }

    #[test]
    fn drops_what_falls_outside_and_keeps_the_layer() {
        let ancestor = layer(vec![feature(square(3000.0, 4000.0))]);
        let child = stretch(
            &Ancestor::from(ancestor),
            coord(12, 10, 10),
            coord(13, 20, 20),
        );
        assert_eq!(child.layers.len(), 1, "an empty layer is still written");
        assert!(child.layers[0].features.is_empty());
    }

    #[test]
    fn cuts_a_line_at_the_border_and_keeps_what_the_feature_says() {
        let ancestor = layer(vec![feature(
            line_string![(x: 1000.0, y: 1000.0), (x: 3000.0, y: 1000.0)].into(),
        )]);
        let child = stretch(
            &Ancestor::from(ancestor),
            coord(12, 10, 10),
            coord(13, 20, 20),
        );
        let stretched = &child.layers[0].features[0];
        assert_eq!(
            bounds(&child),
            [[2000.0, 2000.0, f64::from(EXTENT + BUFFER), 2000.0]]
        );
        assert_eq!(stretched.id, Some(7));
        assert_eq!(stretched.tag("level"), Some(&Value::from("1000")));
    }

    #[test]
    fn keeps_the_border_the_neighbouring_tiles_are_drawn_with() {
        // Just past the top left child's right edge, within its border.
        let ancestor = layer(vec![feature(square(2060.0, 2100.0))]);
        let child = stretch(
            &Ancestor::from(ancestor),
            coord(12, 10, 10),
            coord(13, 20, 20),
        );
        assert_eq!(child.layers[0].features.len(), 1);
    }

    /// A source holding one tile at zoom 12, counting how often it is read.
    struct Archive {
        tile: Vec<u8>,
        reads: AtomicUsize,
    }

    impl TileSource for Archive {
        fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            Ok((coord == self::coord(12, 10, 10)).then(|| self.tile.clone()))
        }

        fn coverage(&self, zoom: u8, area: arpentry_collection::Rect) -> Coverage {
            let held = crate::tile::area(coord(12, 10, 10));
            if zoom == 12 && crate::tile::intersection(held, area).is_some() {
                Coverage::from_ids(vec![TileId::from(coord(12, 10, 10)).get()])
            } else {
                Coverage::default()
            }
        }
    }

    fn overzoom() -> Overzoom<Archive> {
        let tile = vectortile::encode(&layer(vec![feature(square(0.0, 4096.0))]));
        Overzoom::new(
            Archive {
                tile,
                reads: AtomicUsize::new(0),
            },
            12,
            16,
        )
    }

    #[test]
    fn reads_the_source_itself_over_the_zooms_it_holds() {
        let overzoom = overzoom();
        assert!(overzoom.tile(coord(12, 10, 10)).unwrap().is_some());
        assert!(overzoom.tile(coord(11, 5, 5)).unwrap().is_none());
    }

    #[test]
    fn stretches_down_to_the_zoom_the_subject_is_drawn_at_and_no_further() {
        let overzoom = overzoom();
        let stretched =
            vectortile::decode(&overzoom.tile(coord(16, 160, 160)).unwrap().unwrap()).unwrap();
        assert_eq!(stretched.layers[0].features.len(), 1);
        assert_eq!(overzoom.tile(coord(17, 320, 320)).unwrap(), None);
        assert_eq!(
            overzoom.tile(coord(13, 0, 0)).unwrap(),
            None,
            "no ancestor there"
        );
        let world = crate::tile::world();
        assert_eq!(overzoom.coverage(14, world).len(), 16);
        assert!(overzoom.coverage(14, world).contains(coord(14, 43, 43)));
        assert!(overzoom.coverage(17, world).is_empty());
        // The area reaches the source, which answers with the ancestors near it.
        let corner = crate::tile::area(coord(14, 43, 43));
        assert_eq!(overzoom.coverage(14, corner).len(), 16);
        let elsewhere = crate::tile::area(coord(14, 0, 0));
        assert!(overzoom.coverage(14, elsewhere).is_empty());
    }

    /// A source holding the same tile everywhere at zoom 12, counting how often it is read.
    struct Everywhere {
        tile: Vec<u8>,
        reads: AtomicUsize,
    }

    impl TileSource for Everywhere {
        fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            Ok((coord.z() == 12).then(|| self.tile.clone()))
        }

        fn coverage(&self, _: u8, _: arpentry_collection::Rect) -> Coverage {
            Coverage::default()
        }
    }

    /// An export: more threads than ancestors are shared, each drawing the tiles under an
    /// ancestor of its own. Sharing alone, each thread would push the others' ancestors out
    /// and read its own again for nearly every tile.
    #[test]
    fn a_thread_reads_its_ancestor_once_however_many_threads_draw_beside_it() {
        let threads = u32::try_from(ANCESTORS * 4).unwrap();
        let tile = vectortile::encode(&layer(vec![feature(square(0.0, 4096.0))]));
        let overzoom = Overzoom::new(
            Everywhere {
                tile,
                reads: AtomicUsize::new(0),
            },
            12,
            14,
        );
        let start = std::sync::Barrier::new(threads as usize);
        std::thread::scope(|scope| {
            for thread in 0..threads {
                let (overzoom, start) = (&overzoom, &start);
                scope.spawn(move || {
                    start.wait();
                    // The sixteen tiles at zoom 14 under this thread's tile at zoom 12, a
                    // few times over.
                    for _ in 0..8 {
                        for (x, y) in (0..4).flat_map(|x| (0..4).map(move |y| (x, y))) {
                            let child = coord(14, thread * 4 + x, 40 + y);
                            assert!(overzoom.tile(child).unwrap().is_some());
                        }
                    }
                });
            }
        });
        assert_eq!(
            overzoom.source.reads.load(Ordering::Relaxed),
            threads as usize
        );
    }

    #[test]
    fn reads_an_ancestor_once_for_all_of_its_children() {
        let overzoom = overzoom();
        for (x, y) in [(20, 20), (21, 20), (20, 21), (21, 21)] {
            overzoom.tile(coord(13, x, y)).unwrap();
        }
        assert_eq!(overzoom.source.reads.load(Ordering::Relaxed), 1);
    }
}
