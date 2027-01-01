//! The ocean as the small scales draw it: one level per zoom, each simplified to a pixel at
//! that zoom and cut into pieces a few tiles across.
//!
//! The simplified water polygons are the sea split into cells, the tiles of zoom 7, three
//! hundred kilometres across, holding every vertex the coastline has at that scale: 14,365
//! cells and 1.8 million vertices. Drawn as they are, every cell is a feature of every tile
//! it meets, and every vertex is kept, so the one tile of zoom 0 held all of them, 3.8 MB
//! of the 3.8 MB the tile weighed.
//!
//! So the cells are made into levels, from [`DEEPEST`] up to zoom 0, and the tiles of a zoom
//! read the level named for it. Level `z` is the ocean cut into pieces on the tiles of
//! [`grid`]`(z)`, two zooms up: a piece covers four by four tiles of zoom `z`, and a tile of
//! that zoom reads two or so pieces, its own and those whose edge its buffer reaches. A
//! piece is made in three steps:
//!
//! 1. **Unite.** A piece of the deepest level is the cells that meet it, cut to it and
//!    united, the overlap between cells and the edges between them gone. A piece of any
//!    other level is the pieces of the level above that it holds, united. Each level reads
//!    the one above, already simplified, so the work stays about the same at every level,
//!    and the displacement accumulated down to level `z` stays under twice its tolerance, as
//!    it does in a chain (`docs/pipeline.md` §9).
//! 2. **Drop** the islands and the stretches of water that lie within the piece and are
//!    smaller than [`SMALLEST`].
//! 3. **Simplify** by [`TOLERANCE`], the lines of the piece as one drawing, so that none
//!    crosses another: a coast never runs over an island, an island never over another, and
//!    the seas either side of a neck of land too narrow to see stay apart. Every vertex on
//!    the edge of the piece stays where it is.
//!
//! The last clause is what lets the pieces meet. Two neighbouring pieces are simplified
//! apart, and share nothing but an edge; the vertices on it -- the corners, and where the
//! coast crosses -- are vertices of both, cut from the same coast, and kept by both. So the
//! coast crosses an edge at the same point on both sides, and the water on either side runs
//! along the edge to it. Between those points a piece is simplified within its own square,
//! which is convex, so it never reaches into the next one. Where a coast wavers across an
//! edge by less than a pixel, one side may straighten it onto the edge and the other away
//! from it: the coast is then drawn along the edge for that stretch, within the pixel it
//! was, and the two sides still neither part nor overlap. Within a piece there is nothing to
//! meet: the tiles it covers each clip the same shape.
//!
//! That is the design, against two others measured on the same cells. A `generalize` block on
//! the layer, the chain land cover is made by, would keep the ocean whole: one shape spanning
//! the world at every level, which every tile of the level then decodes in full, and which a
//! simplifier that preserves topology walks with every one of its islands in view. Its merge,
//! which dilates and erodes by a pixel, also cuts every neck of land narrower than two pixels,
//! and turns the peninsula beyond it into an island. A `simplify` on the query instead
//! simplifies each cell on its own as it is drawn: cheap, but the cells stay features, eleven
//! thousand of them at zoom 0, and a cell simplified alone moves its corners off the edge it
//! shares with the next one.

use std::collections::BTreeMap;

use arpentry_collection::mercator::WORLD;
use arpentry_collection::{Feature, Rect, Value, Zooms, snap};
use arpentry_generalize::{repair, simplify_preserving};
use arpentry_maplibre::vectortile::clip_within;
use arpentry_pipeline::tile;
use geo::algorithm::bool_ops::FillRule;
use geo::orient::{Direction, Orient};
use geo::{
    BooleanOps, BoundingRect, Coord, Geometry, GeometryCollection, LineString, MapCoords,
    MultiLineString, MultiPolygon, OpType, Polygon,
};
use rayon::prelude::*;

/// The version of the recipe that makes the levels, apart from the basemap's other recipes:
/// what the levels are is decided here, and a change to it rebuilds the ocean alone.
pub(crate) const VERSION: &str = "levels/1";

/// The deepest level: the last zoom the document draws the simplified water polygons at,
/// before the full ones take over. It is also drawn at every zoom past it, so that a
/// document reading the collection deeper still finds the ocean there.
pub(crate) const DEEPEST: u8 = 9;

/// How far simplifying may move the coast, in pixels at the level's zoom: a pixel, as a chain
/// moves an area's edge.
const TOLERANCE: f64 = 1.0;

/// The smallest island, or stretch of water, a level keeps, in square pixels at its zoom.
///
/// An island is a hole in the water, and one smaller than this is a speck the size of a
/// pixel or less, which a fill without antialiasing draws as a pixel or as nothing, from one
/// zoom to the next. One that reaches the edge of its piece is kept whatever its size, since
/// what the piece holds of it is only a part; the level that holds it whole decides.
const SMALLEST: f64 = 2.0;

/// How many zooms up from a level the tiles it is cut on are.
///
/// A tile reads every piece its buffer reaches and decodes each whole. Pieces the size of
/// the tile would be nine to a tile, its own and a strip of each neighbour's, and the open
/// sea would cost nine squares a tile, which at zoom 9 weighed more than the coast: 46 MB
/// against the cells' 20 MB. Pieces four tiles across are two or so to a tile, as the cells
/// were at zoom 9, at the cost of decoding a few tiles' worth of coast for each.
const SPAN: u8 = 2;

/// The zoom whose tiles the pieces of a level are cut on.
fn grid(zoom: u8) -> u8 {
    zoom.saturating_sub(SPAN)
}

/// The ocean at the small scales: the cells of the simplified water polygons made into a
/// level per zoom from [`DEEPEST`] up to zoom 0, each feature a piece of the ocean drawn at
/// its level's zoom alone.
pub(crate) fn levels(cells: Vec<Feature>) -> Vec<Feature> {
    let mut features = Vec::new();
    let mut level = deepest(cells);
    for zoom in (0..=DEEPEST).rev() {
        if zoom < DEEPEST {
            level = below(level, grid(zoom + 1) - grid(zoom));
        }
        level = level
            .into_par_iter()
            .map(|(tile, ocean)| (tile, settle(&ocean, zoom, tile)))
            .filter(|(_, ocean)| !ocean.0.is_empty())
            .collect();
        let zooms = if zoom == DEEPEST {
            Zooms::new(zoom, Zooms::ALL.end())
        } else {
            Zooms::new(zoom, zoom + 1)
        }
        .unwrap_or(Zooms::ALL);
        features.extend(level.iter().map(|(_, ocean)| {
            let geometry = match ocean.0.as_slice() {
                [polygon] => Geometry::Polygon(polygon.clone()),
                _ => Geometry::MultiPolygon(ocean.clone()),
            };
            Feature::new(geometry)
                .with("ocean", Value::from("water"))
                .with_zooms(zooms)
        }));
    }
    features
}

/// A tile of the grid a level is cut on, by column and row, rows counting down from the
/// north.
type Tile = (u32, u32);

/// A level: the piece of the ocean of every tile of its grid that has one, in tile order.
type Level = Vec<(Tile, MultiPolygon<f64>)>;

/// The deepest level, before it is settled: for each tile of its grid that a cell meets, the
/// cells cut to it and united.
fn deepest(cells: Vec<Feature>) -> Level {
    let zoom = grid(DEEPEST);
    // Wound before they are cut, which keeps the winding: a part the cut leaves running down
    // the edge and back has none that can be read, and could not be wound after.
    let polygons: Vec<Polygon<f64>> = cells
        .into_iter()
        .flat_map(|cell| match cell.geometry {
            Geometry::Polygon(polygon) => vec![polygon],
            Geometry::MultiPolygon(polygons) => polygons.0,
            _ => Vec::new(),
        })
        .map(|polygon| polygon.orient(Direction::Default))
        .collect();
    let parts: Vec<(Tile, Polygon<f64>)> = polygons
        .par_iter()
        .flat_map_iter(|polygon| {
            meeting(polygon, zoom).into_iter().filter_map(move |tile| {
                cut(polygon, window(zoom, tile)).map(move |part| (tile, part))
            })
        })
        .collect();
    let mut tiles: BTreeMap<Tile, Vec<Polygon<f64>>> = BTreeMap::new();
    for (tile, part) in parts {
        tiles.entry(tile).or_default().push(part);
    }
    tiles
        .into_par_iter()
        .map(|(tile, parts)| (tile, unite(parts)))
        .collect()
}

/// The level below the one given, before it is settled: for each tile of its grid, the
/// pieces of the level above that the tile holds, united. The grid of the level below is
/// `up` zooms above the one given: one, or none where both are the one tile of zoom 0.
fn below(above: Level, up: u8) -> Level {
    let mut tiles: BTreeMap<Tile, Vec<Polygon<f64>>> = BTreeMap::new();
    for ((x, y), ocean) in above {
        tiles.entry((x >> up, y >> up)).or_default().extend(ocean.0);
    }
    tiles
        .into_par_iter()
        .map(|(tile, parts)| (tile, unite(parts)))
        .collect()
}

/// The water the parts cover between them, counted once where they overlap.
///
/// Every part is wound the same way, outlines one way and islands the other, and what is
/// inside is decided by the non-zero rule: where two cells overlap, the water is covered
/// twice and stays water, and an island is wound against the water around it and stays an
/// island. The rule is named rather than guessed from the first ring, as `geo::unary_union`
/// guesses it: a part cut on an edge can start with a ring that runs down the edge and back,
/// whose winding cannot be read, and a guess from it reads the whole piece as dry.
fn unite(parts: Vec<Polygon<f64>>) -> MultiPolygon<f64> {
    let parts: Vec<Polygon<f64>> = parts
        .into_iter()
        .map(|part| part.orient(Direction::Default))
        .collect();
    MultiPolygon::new(parts).boolean_op_with_fill_rule(
        &MultiPolygon::new(Vec::new()),
        OpType::Union,
        FillRule::NonZero,
    )
}

/// A piece of a level as it is stored: pinned to its edge, its specks dropped, simplified,
/// and made valid on the coordinates that will be stored.
fn settle(ocean: &MultiPolygon<f64>, zoom: u8, tile: Tile) -> MultiPolygon<f64> {
    let window = window(grid(zoom), tile);
    let pixel = tile::pixel(zoom);
    let ocean = without_specks(pin(ocean, window), window, SMALLEST * pixel * pixel);
    let simplified = simplify_within(&ocean, window, TOLERANCE * pixel);
    // Storing moves every vertex onto the grid, which can bring two the simplifier left a
    // hair apart into contact; and making that valid again unites the rings, which moves
    // the vertices on the edge by as much as the union rounds. Pinning puts them back.
    pin(&repair(&snap(&simplified)), window)
}

/// The tiles of a zoom whose area a polygon's envelope meets.
fn meeting(polygon: &Polygon<f64>, zoom: u8) -> Vec<Tile> {
    let Some(bounds) = polygon.bounding_rect() else {
        return Vec::new();
    };
    let envelope = Rect::new(
        [bounds.min().x, bounds.min().y],
        [bounds.max().x, bounds.max().y],
    );
    let Some((columns, rows)) = tile::span(envelope, zoom, 0.0) else {
        return Vec::new();
    };
    columns
        .flat_map(|x| rows.clone().map(move |y| (x, y)))
        .collect()
}

/// The square a tile covers, in metres.
///
/// Each edge is computed from its own index alone, so that the two tiles either side of it
/// agree on where it is to the last bit: the coast is cut on it, and pinned to it, by both.
fn window(zoom: u8, (x, y): Tile) -> geo::Rect<f64> {
    let width = tile::width(zoom);
    let column = |i: u32| -WORLD / 2.0 + f64::from(i) * width;
    let row = |j: u32| WORLD / 2.0 - f64::from(j) * width;
    geo::Rect::new(
        Coord {
            x: column(x),
            y: row(y + 1),
        },
        Coord {
            x: column(x + 1),
            y: row(y),
        },
    )
}

/// What of a polygon lies within a tile, cut on the tile's edges: the coast crosses each one
/// at a point computed from the coast alone, the same for the tiles either side of it.
fn cut(polygon: &Polygon<f64>, window: geo::Rect<f64>) -> Option<Polygon<f64>> {
    match clip_within(&Geometry::Polygon(polygon.clone()), window)? {
        Geometry::Polygon(part) => Some(part),
        _ => None,
    }
}

/// The piece with every vertex within a hair of its tile's edge moved onto it, which is
/// where cutting put it before a union rounded it away: a hundred-millionth of the tile's
/// width, ten times the step a union rounds to.
fn pin(ocean: &MultiPolygon<f64>, window: geo::Rect<f64>) -> MultiPolygon<f64> {
    let hair = window.width() * 1e-8;
    let onto = |value: f64, low: f64, high: f64| {
        if (value - low).abs() <= hair {
            low
        } else if (value - high).abs() <= hair {
            high
        } else {
            value
        }
    };
    ocean.map_coords(|c| Coord {
        x: onto(c.x, window.min().x, window.max().x),
        y: onto(c.y, window.min().y, window.max().y),
    })
}

/// Whether a position lies on the edge of a tile.
#[expect(
    clippy::float_cmp,
    reason = "a vertex is on the edge when pinning put it there, to the bit"
)]
fn on_edge(c: Coord<f64>, window: geo::Rect<f64>) -> bool {
    c.x == window.min().x || c.x == window.max().x || c.y == window.min().y || c.y == window.max().y
}

/// The piece without the islands and the stretches of water that lie within its tile and
/// cover less than `smallest`, in square metres. A stretch of water goes with the islands in
/// it, which are smaller still.
fn without_specks(
    ocean: MultiPolygon<f64>,
    window: geo::Rect<f64>,
    smallest: f64,
) -> MultiPolygon<f64> {
    let speck = |ring: &LineString<f64>| {
        !ring.0.iter().any(|c| on_edge(*c, window)) && enclosed(ring) < smallest
    };
    ocean
        .0
        .into_iter()
        .filter(|polygon| !speck(polygon.exterior()))
        .map(|polygon| {
            let (exterior, interiors) = polygon.into_inner();
            let interiors = interiors.into_iter().filter(|hole| !speck(hole)).collect();
            Polygon::new(exterior, interiors)
        })
        .collect()
}

/// The area a closed ring encloses, never negative.
fn enclosed(ring: &LineString<f64>) -> f64 {
    let doubled: f64 = ring
        .0
        .windows(2)
        .map(|pair| pair[0].x * pair[1].y - pair[1].x * pair[0].y)
        .sum();
    doubled.abs() / 2.0
}

/// A piece simplified by `tolerance`, in metres, its rings simplified as one drawing and
/// every vertex on its tile's edge kept.
///
/// [`simplify_preserving`] never drops the ends of a line. So a ring that reaches the edge is
/// cut at every vertex on it into lines, which are simplified with the rest and joined again
/// in order; a ring that keeps clear of the edge goes in whole, and may lose any vertex.
fn simplify_within(
    ocean: &MultiPolygon<f64>,
    window: geo::Rect<f64>,
    tolerance: f64,
) -> MultiPolygon<f64> {
    let rings = |polygon: &Polygon<f64>| {
        std::iter::once(polygon.exterior())
            .chain(polygon.interiors())
            .map(|ring| drawn(ring, window))
            .collect::<Vec<_>>()
    };
    let drawing: Vec<Geometry<f64>> = ocean.0.iter().flat_map(rings).collect();
    let Geometry::GeometryCollection(GeometryCollection(simplified)) = simplify_preserving(
        &Geometry::GeometryCollection(GeometryCollection(drawing)),
        tolerance,
    ) else {
        return ocean.clone();
    };
    let mut simplified = simplified.iter().map(joined);
    ocean
        .0
        .iter()
        .map(|polygon| {
            let exterior = simplified
                .next()
                .unwrap_or_else(|| LineString::new(Vec::new()));
            let interiors = polygon
                .interiors()
                .iter()
                .map(|_| {
                    simplified
                        .next()
                        .unwrap_or_else(|| LineString::new(Vec::new()))
                })
                .collect();
            Polygon::new(exterior, interiors)
        })
        .collect()
}

/// A ring as it is simplified: whole when none of its vertices is on the tile's edge, and
/// otherwise cut at each one that is, from the first round to it again.
fn drawn(ring: &LineString<f64>, window: geo::Rect<f64>) -> Geometry<f64> {
    let open = match ring.0.split_last() {
        Some((last, rest)) if rest.first() == Some(last) => rest,
        _ => ring.0.as_slice(),
    };
    let Some(start) = open.iter().position(|c| on_edge(*c, window)) else {
        return Geometry::Polygon(Polygon::new(ring.clone(), Vec::new()));
    };
    let mut sections = Vec::new();
    let mut section = vec![open[start]];
    for &c in open[start + 1..].iter().chain(&open[..=start]) {
        section.push(c);
        if on_edge(c, window) {
            sections.push(LineString::new(std::mem::replace(&mut section, vec![c])));
        }
    }
    Geometry::MultiLineString(MultiLineString::new(sections))
}

/// A ring put back together from what [`drawn`] made of it, once simplified.
fn joined(simplified: &Geometry<f64>) -> LineString<f64> {
    match simplified {
        Geometry::Polygon(polygon) => polygon.exterior().clone(),
        Geometry::MultiLineString(sections) => {
            let mut points: Vec<Coord<f64>> = Vec::new();
            for section in &sections.0 {
                // Each section starts where the one before it ended.
                let skip = usize::from(!points.is_empty());
                points.extend(section.0.iter().skip(skip));
            }
            LineString::new(points)
        }
        _ => LineString::new(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use geo::{Area, Validation, polygon};

    use super::*;

    /// The width of a tile of zoom 7, the cells' grid and the one the deepest level is cut
    /// on: the tile (64, 63) spans 0 to this east and north of the origin.
    fn cell_width() -> f64 {
        tile::width(7)
    }

    fn water(polygon: Polygon<f64>) -> Feature {
        Feature::new(polygon.into())
    }

    fn square(x: f64, y: f64, side: f64) -> LineString<f64> {
        LineString::from(vec![
            (x, y),
            (x + side, y),
            (x + side, y + side),
            (x, y + side),
            (x, y),
        ])
    }

    /// The pieces drawn at a zoom.
    fn at(features: &[Feature], zoom: u8) -> Vec<&Feature> {
        features
            .iter()
            .filter(|feature| feature.zooms.contains(zoom))
            .collect()
    }

    fn polygons_of(feature: &Feature) -> Vec<Polygon<f64>> {
        match &feature.geometry {
            Geometry::Polygon(polygon) => vec![polygon.clone()],
            Geometry::MultiPolygon(polygons) => polygons.0.clone(),
            _ => Vec::new(),
        }
    }

    /// Where along the vertical line `x` a piece's outline runs, as the intervals of `y` it
    /// covers there, merged where they touch.
    #[expect(
        clippy::float_cmp,
        reason = "a vertex is on the edge to the bit or not at all"
    )]
    fn along(ocean: &Feature, x: f64) -> Vec<(f64, f64)> {
        let mut spans: Vec<(f64, f64)> = polygons_of(ocean)
            .iter()
            .flat_map(|polygon| {
                std::iter::once(polygon.exterior())
                    .chain(polygon.interiors())
                    .flat_map(|ring| {
                        ring.0
                            .windows(2)
                            .filter(|pair| pair[0].x == x && pair[1].x == x)
                            .map(|pair| (pair[0].y.min(pair[1].y), pair[0].y.max(pair[1].y)))
                            .collect::<Vec<_>>()
                    })
            })
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (low, high) in spans {
            match merged.last_mut() {
                Some(last) if low <= last.1 => last.1 = last.1.max(high),
                _ => merged.push((low, high)),
            }
        }
        merged
    }

    /// Open water is one square a piece, whatever the cells it came from: the overlap between
    /// two cells is counted once, and the edge between them is gone below the deepest level.
    #[test]
    fn the_cells_become_one_piece_per_square_of_each_level() {
        let width = cell_width();
        let overlap = 1000.0;
        let rectangle = |west: f64, east: f64| {
            Polygon::new(
                LineString::from(vec![
                    (west, 0.0),
                    (east, 0.0),
                    (east, width),
                    (west, width),
                    (west, 0.0),
                ]),
                Vec::new(),
            )
        };
        let cells = vec![
            water(rectangle(0.0, width + overlap)),
            water(rectangle(width - overlap, 2.0 * width)),
        ];
        let features = levels(cells);
        // The deepest level is cut on the cells' own grid; every level above on a grid twice
        // as coarse, until the one tile of zoom 0.
        let pieces: Vec<usize> = (0..=DEEPEST)
            .map(|zoom| at(&features, zoom).len())
            .collect();
        assert_eq!(pieces, [1, 1, 1, 1, 1, 1, 1, 1, 1, 2]);
        let expected = 2.0 * width * width;
        for zoom in 0..=DEEPEST {
            let drawn: f64 = at(&features, zoom)
                .iter()
                .map(|feature| feature.geometry.unsigned_area())
                .sum();
            assert!(
                (drawn - expected).abs() < 1e-6 * expected,
                "zoom {zoom}: {drawn} m² of water, not {expected}"
            );
        }
        for feature in &features {
            assert_eq!(feature.get("ocean"), Some(&Value::from("water")));
        }
    }

    /// Each feature is drawn at its level's zoom alone, but for the deepest, which is drawn at
    /// every zoom past it too.
    #[test]
    fn a_level_is_drawn_at_its_zoom() {
        let cells = vec![water(Polygon::new(
            square(0.0, 0.0, cell_width()),
            Vec::new(),
        ))];
        let features = levels(cells);
        assert_eq!(features.len(), usize::from(DEEPEST) + 1);
        for feature in &features {
            let zoom = feature.zooms.min();
            let end = if zoom == DEEPEST {
                Zooms::ALL.end()
            } else {
                zoom + 1
            };
            assert_eq!(feature.zooms, Zooms::new(zoom, end).unwrap());
        }
    }

    /// A sea west of a coast that runs north across the edge between two pieces, leaning
    /// east by `lean` metres in two hundred kilometres, in teeth `tooth` metres deep.
    fn leaning(lean: f64, tooth: f64) -> (f64, Feature) {
        let edge = window(grid(DEEPEST), (65, 63)).min().x;
        let (west, south, north) = (100_000.0, 100_000.0, 300_000.0);
        let coast = (0..=400).map(|i| {
            let along = f64::from(i) / 400.0;
            let tooth = if i % 2 == 1 { tooth } else { 0.0 };
            // A third of a metre east, so that no vertex lands on the edge itself.
            (
                edge + lean * (along - 0.5) + 0.3 + tooth,
                south + along * (north - south),
            )
        });
        let mut ring = vec![(west, south)];
        ring.extend(coast);
        ring.extend([(west, north), (west, south)]);
        (
            edge,
            water(Polygon::new(LineString::from(ring), Vec::new())),
        )
    }

    /// A coast simplified on either side of the edge between two pieces still crosses it at
    /// one point, and the sea runs along the edge the same way on both sides: the pieces
    /// meet where the coast was cut, the edge itself to the bit, and the point on it to within
    /// what uniting rounds to, a ten-thousandth of a metre here.
    ///
    /// The coast leans east by half a kilometre in two hundred, so that it meets the edge at a
    /// grazing angle: simplified whole, the point where it crosses would be within a pixel of
    /// a straight line and go, and the sea west of the edge would leave the edge short of
    /// where the sea east of it starts.
    #[test]
    fn neighbouring_pieces_meet_where_the_coast_crosses() {
        let (edge, sea) = leaning(500.0, 0.0);
        let features = levels(vec![sea]);
        let deepest = at(&features, DEEPEST);
        assert_eq!(
            deepest.len(),
            2,
            "the sea crosses the edge between two pieces"
        );
        // The same span on both sides, to within what uniting rounds to.
        let spans = along(deepest[0], edge);
        let other = along(deepest[1], edge);
        assert_eq!(spans.len(), other.len());
        for (a, b) in spans.iter().zip(&other) {
            assert!(
                (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3,
                "{spans:?} {other:?}"
            );
        }
        // From where the coast crosses, a little short of half way up, to the north of the sea.
        assert_eq!(spans.len(), 1);
        assert!((spans[0].0 - 199_880.0).abs() < 1.0 && (spans[0].1 - 300_000.0).abs() < 0.01);
        // Four hundred vertices in a line, which simplifying drops.
        let kept: usize = deepest
            .iter()
            .flat_map(|feature| polygons_of(feature))
            .map(|polygon| polygon.exterior().0.len())
            .sum();
        assert!(kept < 20, "{kept} vertices kept");
    }

    /// A coast that wavers across an edge by less than a pixel may be straightened onto the
    /// edge on one side and away from it on the other: the coast is then drawn along the edge
    /// for that stretch, within the pixel it was. The two pieces still neither part nor
    /// overlap: united, they are one sea, with no slit along the edge.
    #[test]
    fn a_coast_wavering_across_an_edge_leaves_no_slit() {
        let (_, sea) = leaning(500.0, 30.0);
        let expected = sea.geometry.unsigned_area();
        let features = levels(vec![sea]);
        let deepest: Vec<Polygon<f64>> = at(&features, DEEPEST)
            .iter()
            .flat_map(|feature| polygons_of(feature))
            .collect();
        let united = unite(deepest);
        assert_eq!(united.0.len(), 1);
        assert!(united.0[0].interiors().is_empty());
        // Two hundred kilometres of coast, moved by less than a pixel at zoom 9.
        let moved = 200_000.0 * tile::pixel(DEEPEST);
        assert!((united.unsigned_area() - expected).abs() < moved);
    }

    /// An island in a bay shallower than a pixel stays in the bay. Straightening the shore
    /// across the mouth of the bay is within the tolerance, but would leave the island on the
    /// land side of it, so the shore keeps the bay.
    #[test]
    fn an_island_in_a_shallow_bay_stays_in_the_sea() {
        // A bay a kilometre deep and a hundred wide, with an island forty-eight kilometres long
        // and six hundred metres wide in it: two square pixels or more at zoom 5, where the
        // bay is under half a pixel deep, even once simplifying has made it a triangle.
        let shore = vec![
            (10_000.0, 10_000.0),
            (300_000.0, 10_000.0),
            (300_000.0, 200_000.0),
            (200_000.0, 200_000.0),
            (170_000.0, 201_000.0),
            (130_000.0, 201_000.0),
            (100_000.0, 200_000.0),
            (10_000.0, 200_000.0),
            (10_000.0, 10_000.0),
        ];
        let island = LineString::from(vec![
            (126_000.0, 200_200.0),
            (126_000.0, 200_800.0),
            (174_000.0, 200_800.0),
            (174_000.0, 200_200.0),
            (126_000.0, 200_200.0),
        ]);
        let sea = Polygon::new(LineString::from(shore), vec![island]);
        let features = levels(vec![water(sea)]);
        for zoom in 5..=DEEPEST {
            let seas: Vec<Polygon<f64>> = at(&features, zoom)
                .iter()
                .flat_map(|feature| polygons_of(feature))
                .collect();
            assert_eq!(
                seas.len(),
                1,
                "zoom {zoom}: the island is not water of its own"
            );
            assert_eq!(seas[0].interiors().len(), 1, "zoom {zoom}");
            assert!(seas[0].is_valid(), "zoom {zoom}");
        }
    }

    /// An island is a hole in the water: one too small to see at a level goes, and one large
    /// enough stays, inside its sea and valid, until a level at which it too is a speck.
    #[test]
    fn small_islands_go_and_large_ones_stay_inside_the_sea() {
        let width = cell_width();
        let large = square(140_000.0, 140_000.0, 20_000.0);
        let small = square(50_000.0, 50_000.0, 100.0);
        let sea = Polygon::new(square(0.0, 0.0, width), vec![large, small]);
        let features = levels(vec![water(sea)]);
        let islands = |zoom: u8| -> usize {
            at(&features, zoom)
                .iter()
                .flat_map(|feature| polygons_of(feature))
                .map(|polygon| polygon.interiors().len())
                .sum()
        };
        // Twenty kilometres square is two square pixels at zoom 2.6: drawn from zoom 3. The
        // speck, a hundred metres square, is under a square pixel at zoom 9 already.
        assert_eq!(islands(DEEPEST), 1);
        assert_eq!(islands(3), 1);
        assert_eq!(islands(2), 0);
        for feature in &features {
            assert!(feature.geometry.is_valid(), "zoom {}", feature.zooms.min());
        }
    }

    /// Two seas parted by a neck of land a hundred metres wide stay two seas at every level,
    /// however far the neck is under a pixel: neither shore is moved through the other. A
    /// merge that dilates and erodes, as a chain's does, would join them.
    #[test]
    fn a_neck_too_narrow_to_see_still_parts_the_seas() {
        let (west, east, neck) = (10_000.0, 110_000.0, 100.0);
        let shore = [(west, 50_000.0), (60_000.0, 48_000.0), (east, 50_000.0)];
        let mut south = vec![(west, 10_000.0), (east, 10_000.0)];
        south.extend(shore.iter().rev());
        let mut north: Vec<(f64, f64)> = shore.iter().map(|&(x, y)| (x, y + neck)).collect();
        north.extend([(east, 90_000.0), (west, 90_000.0)]);
        let seas = vec![
            water(Polygon::new(LineString::from(south), Vec::new())),
            water(Polygon::new(LineString::from(north), Vec::new())),
        ];
        let features = levels(seas);
        // Four thousand square kilometres each: two square pixels from zoom 1.
        for zoom in 1..=DEEPEST {
            let seas: Vec<Polygon<f64>> = at(&features, zoom)
                .iter()
                .flat_map(|feature| polygons_of(feature))
                .collect();
            assert_eq!(seas.len(), 2, "zoom {zoom}");
            let overlap = seas[0].intersection(&seas[1]).unsigned_area();
            assert!(
                overlap < 1.0,
                "zoom {zoom}: the seas overlap by {overlap} m²"
            );
        }
    }

    #[test]
    fn the_same_cells_make_the_same_levels() {
        let width = cell_width();
        let cells = vec![
            water(Polygon::new(
                square(0.0, 0.0, width),
                vec![square(1000.0, 1000.0, 9000.0)],
            )),
            water(Polygon::new(square(width, 0.0, width), Vec::new())),
            water(polygon![(x: 0.0, y: width), (x: width, y: width), (x: 0.0, y: 2.0 * width)]),
        ];
        assert_eq!(levels(cells.clone()), levels(cells));
    }
}
