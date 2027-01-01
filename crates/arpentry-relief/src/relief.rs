//! Tracing the relief of one map tile: the shading of the land and its contours, or the
//! depth of the sea and its isobaths.
//!
//! Both halves are one procedure: read a grid of elevation over the tile and a border
//! around it, so that a shape leaving the tile arrives at the same place in the tile
//! beside it, then trace the grid into two layers. Only the tracing differs. The land is
//! shaded and contoured. The sea is banded by depth and contoured, and not shaded, because
//! a hillshade needs a slope to catch the light and the sea floor has almost none at the
//! scales it is looked at: a continental slope falls four kilometres over fifty, an
//! abyssal plain is flatter than any land surface, and the rest is interpolated between
//! soundings kilometres apart. Depth is what a bathymetric grid measures rather than
//! something derived from how fast it changes, so depth is what is drawn.
//!
//! The regions are nested rather than pixels, so that a style can colour them to suit a
//! dark map or a colour-vision theme; the contours are lines rather than the boundary of
//! the ground above them, so that a style can label them with the height they stand for.
//! The layer names, the tags and the levels are what the basemap styles, and are the
//! contract with it.

// Levels are whole metres and the bounds of a grid are within the elevations of the earth.
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]

use anyhow::Result;
use arpentry_dem::{Grid, Light, contour_lines, contour_polygons, hillshade, mercator};
use arpentry_generalize::simplify;
use arpentry_maplibre::map::Relief;
use arpentry_maplibre::vectortile::{self, EXTENT, Feature, Layer, Value};
use arpentry_pmtiles::TileCoord;
use geo::{Area, Coord, Geometry, MapCoords, Polygon};

use crate::elevation::Elevation;

/// The side of a traced tile, in samples.
const TILE_SIZE: usize = 256;

/// The border traced around a tile on every side, in samples of a full-size tile: 256
/// units of the tile's extent, which is the border a vector tile carries, and what the
/// widest shading step needs.
const BORDER: usize = 16;

/// The coarsest grid a tile is traced from, below which a tile is a handful of samples.
const MIN_TRACE_SIZE: usize = 16;

/// How many samples a tile is traced with per pixel the archive actually holds.
///
/// Past the depth of the archive a finer grid is interpolation, and tracing it shows: a
/// shade follows the gradient, and the gradient of an interpolated surface breaks at the
/// edge of every real pixel, drawing the pixels onto the hill. Two rather than one, because
/// a grid on the pixels themselves resolves nothing that falls between them.
const OVERSAMPLING: usize = 2;

/// The elevations the ground is shaded within, in metres. What an elevation model carries
/// below sea level is artefact more often than sea floor, and flattening it keeps the coast
/// from being shaded as a cliff.
const SHADED_RANGE: (f64, f64) = (0.0, 10_000.0);

/// The levels of the lit side, faintest first, each with the category a style colours it
/// by.
const LIT_LEVELS: [(f64, u8); 2] = [(255.0 - 16.0, 1), (255.0 - 32.0, 2)];

/// The levels of the shaded side, traced on the inverted shade, faintest first.
const SHADED_LEVELS: [(f64, u8); 4] = [
    (255.0 - 32.0, 6),
    (255.0 - 64.0, 5),
    (255.0 - 98.0, 4),
    (255.0 - 128.0, 3),
];

/// The area under which a region of shade is not drawn, in square units of the tile's
/// extent: two pixels by two of a tile 512 pixels across.
///
/// A region is a few hundredths of the light over the ground, and one that small cannot be
/// seen; it is what a ripple of the grid leaves, and there are many. Traced from
/// Mapterhorn's elevation at zooms 4 and 6, a third of the regions were smaller, holding a
/// sixth of the vertices of the layer. A region that is dropped takes the regions nested
/// inside it with it, since they are smaller still.
const SPECK: f64 = 4.0 * (EXTENT as f64 / 512.0) * (EXTENT as f64 / 512.0);

/// How many intervals apart the contours a map draws more heavily are.
///
/// Which contour is drawn heavily and labelled is decided here rather than in the style,
/// because the interval changes with the zoom and a style filter would have to change with
/// it.
const INDEX_EVERY: i32 = 5;

/// The tag a contour carries its elevation in, and a shading region its category. A
/// contour's level is what it was traced at, so an isobath's is negative: the tile says
/// what was measured, and writing a depth without its sign is the style's decision.
const LEVEL: &str = "level";

/// The tag a contour drawn more heavily carries, holding `yes`.
const INDEX: &str = "index";

/// The tag a band of the sea carries its depth in: positive, and read as a number by the
/// style to sort the bands and colour each by its own depth.
const DEPTH: &str = "depth";

/// The layers a relief is traced into, each with the tags its features carry, which is
/// what the archive states about itself.
pub(crate) fn schema(relief: Relief) -> [(&'static str, &'static [&'static str]); 2] {
    let regions: &[&str] = match relief {
        Relief::Terrain => &[LEVEL],
        Relief::Bathymetry => &[DEPTH],
    };
    [
        (relief.regions(), regions),
        (relief.contours(), &[LEVEL, INDEX]),
    ]
}

/// Traces a map tile into the two layers of a relief: its regions, then its contours.
///
/// The tile is traced at the resolution the archive has for it, down to a floor, so that
/// a deep tile gets the relief a shallow one is traced with rather than the shape of the
/// pixels beneath it.
///
/// What comes off the grid has a vertex wherever a boundary crosses a cell, most of them
/// within a fraction of a pixel of the line through their neighbours. Every geometry is
/// then simplified by `tolerance`, in units of the tile's extent; nothing is, at zero.
pub(crate) fn trace(
    elevation: &Elevation,
    relief: Relief,
    coord: TileCoord,
    tolerance: f64,
) -> Result<Vec<Layer>> {
    let layers = trace_grid(elevation, relief, coord)?;
    Ok(layers
        .into_iter()
        .map(|layer| simplified(layer, tolerance))
        .collect())
}

/// The layer with every feature simplified by `tolerance`, and the ones that collapse
/// dropped.
///
/// The regions of a shade are nested, and each is simplified on its own: where one's
/// boundary and the next's ran along the same cells, they may now part by a hair. A style
/// paints the regions opaque, faintest first, so the hair is covered; drawn translucent, it
/// would show as a thread of the wrong tone, which is why the tolerance is a fraction of a
/// pixel and not more.
///
/// A sliver of shade can come out thinner than the tile's grid and round to nothing when
/// it is written, which a decoder reads as a polygon without an outline; as traced, every
/// vertex was on the grid and no ring could. So what would round to nothing is dropped.
fn simplified(layer: Layer, tolerance: f64) -> Layer {
    if tolerance <= 0.0 {
        return layer;
    }
    Layer {
        features: layer
            .features
            .into_iter()
            .filter_map(|mut feature| {
                feature.geometry = match simplify(&feature.geometry, tolerance)? {
                    Geometry::Polygon(polygon) => {
                        vectortile::drawable(&polygon).then_some(Geometry::Polygon(polygon))?
                    }
                    Geometry::MultiPolygon(polygons) => {
                        let drawable: Vec<Polygon<f64>> =
                            polygons.into_iter().filter(vectortile::drawable).collect();
                        (!drawable.is_empty()).then(|| Geometry::MultiPolygon(drawable.into()))?
                    }
                    other => other,
                };
                Some(feature)
            })
            .collect(),
        ..layer
    }
}

fn trace_grid(elevation: &Elevation, relief: Relief, coord: TileCoord) -> Result<Vec<Layer>> {
    let available = elevation.resolution(coord.z()) * OVERSAMPLING;
    let size = floor_power_of_two(available.min(TILE_SIZE)).max(MIN_TRACE_SIZE);
    // The border covers the same ground whatever the grid, so it scales with it.
    let border = (BORDER * size / TILE_SIZE).max(1);
    let grid = elevation.grid(coord, size, border)?;

    // Moves the border out of the way and scales the grid to the extent of the tile.
    let scale = f64::from(EXTENT) / size as f64;
    let to_tile = |c: Coord<f64>| Coord {
        x: (c.x - border as f64) * scale,
        y: (c.y - border as f64) * scale,
    };

    let layers = match relief {
        Relief::Terrain => {
            // The ground between two samples, row by row: the projection's metres between
            // them shortened to the ground's at the latitude of the row. Measured in the
            // projection's metres, the same slope would be drawn flatter the nearer it is to
            // a pole, and at sixty degrees half as steep as on the equator. Then divided by
            // how much the relief is exaggerated over that much ground.
            let bounds = mercator::tile_bounds(coord.z(), coord.x(), coord.y());
            let step = bounds.width() / size as f64;
            // The northing of the first row of samples, half a sample in from the corner
            // of the border.
            let north = bounds.max().y + (border as f64 - 0.5) * step;
            let spacing = |row: usize| {
                let ground = step * mercator::ground_scale(north - row as f64 * step);
                ground / exaggeration(ground)
            };
            vec![
                shading(&grid, spacing, &to_tile),
                contours(
                    &grid,
                    relief.contours(),
                    interval(coord.z()),
                    i32::MAX,
                    &to_tile,
                ),
            ]
        }
        Relief::Bathymetry => {
            let interval = isobath_interval(coord.z());
            // Nothing at or above sea level, which on this grid is the coastline. The map
            // already draws the coastline, from data that knows where it runs to the metre;
            // tracing it again from a grid interpolated over hundreds of them would lay a
            // second, coarser shore over the first, and the two would not meet.
            vec![
                depth(&grid, interval, &to_tile),
                contours(&grid, relief.contours(), interval, -interval, &to_tile),
            ]
        }
    };
    Ok(within_reach(layers, coord))
}

/// The latitude the relief is drawn up to, north and south, in degrees.
///
/// A globe shows the caps past the edge of the Web Mercator world, at 85 degrees, and
/// `MapLibre` fills them by stretching the last row of each tile to the pole. A band, a line
/// or a shade that meets that row is stretched into a ray, one for every crossing: the
/// Arctic Ocean is crossed by dozens of bands and isobaths, and Mapterhorn's elevation
/// falls from three kilometres to nothing in its last rows under the Antarctic ice, a
/// cliff the shading draws along the whole southern edge. So the relief ends along this
/// parallel, and the caps beyond it are the plain water and the plain land: a disc around
/// each pole on a globe, and a strip along the edges of a flat map that nobody pans to.
const REACH: f64 = 84.0;

/// The layers cut to the part of the tile within [`REACH`] of the equator: as they are for
/// nearly every tile, empty for one wholly past it.
fn within_reach(layers: Vec<Layer>, coord: TileCoord) -> Vec<Layer> {
    let bounds = mercator::tile_bounds(coord.z(), coord.x(), coord.y());
    let reach = mercator::project(0.0, REACH).y;
    let extent = f64::from(EXTENT);
    // Rows of the tile grow southwards from its northern edge.
    let row = |northing: f64| (bounds.max().y - northing) / bounds.height() * extent;
    let (north, south) = (row(reach), row(-reach));
    let border = f64::from(vectortile::BUFFER);
    if north <= -border && south >= extent + border {
        return layers;
    }
    // As wide as anything traced over the tile and its border, and no taller than the
    // reach.
    let window = geo::Rect::new(
        Coord {
            x: -extent,
            y: north.max(-extent),
        },
        Coord {
            x: 2.0 * extent,
            y: south.min(2.0 * extent),
        },
    );
    layers
        .into_iter()
        .map(|layer| Layer {
            features: layer
                .features
                .into_iter()
                .filter_map(|mut feature| {
                    feature.geometry = vectortile::clip_within(&feature.geometry, window)?;
                    Some(feature)
                })
                .collect(),
            ..layer
        })
        .collect()
}

/// The shade of the ground as nested regions, from the faintest to the strongest on
/// either side of the light.
fn shading(
    grid: &Grid,
    spacing: impl Fn(usize) -> f64,
    to_tile: &impl Fn(Coord<f64>) -> Coord<f64>,
) -> Layer {
    let shade = hillshade(
        &grid.map(|v| v.clamp(SHADED_RANGE.0, SHADED_RANGE.1)),
        spacing,
        Light::default(),
    );
    let mut features = Vec::new();
    regions(&shade, &LIT_LEVELS, to_tile, &mut features);
    regions(
        &shade.map(|s| 255.0 - s),
        &SHADED_LEVELS,
        to_tile,
        &mut features,
    );
    Layer {
        name: Relief::Terrain.regions().to_owned(),
        extent: EXTENT,
        features,
    }
}

fn regions(
    shade: &Grid,
    levels: &[(f64, u8)],
    to_tile: &impl Fn(Coord<f64>) -> Coord<f64>,
    features: &mut Vec<Feature>,
) {
    let thresholds: Vec<f64> = levels.iter().map(|&(level, _)| level).collect();
    for (polygons, &(_, category)) in contour_polygons(shade, &thresholds).into_iter().zip(levels) {
        for polygon in polygons {
            let Some(polygon) = onto_tile(&polygon, to_tile) else {
                continue;
            };
            if polygon.unsigned_area() < SPECK {
                continue;
            }
            features.push(Feature {
                id: None,
                tags: vec![(LEVEL.to_owned(), Value::from(category.to_string()))],
                geometry: Geometry::Polygon(polygon),
            });
        }
    }
}

/// The sea as nested bands, each the region lying below one whole interval of depth and
/// tagged with that depth. A client draws them deepest last, so that only the deepest band
/// covering a point is seen, and the colour of a piece of sea is a function of its depth
/// and nothing else.
///
/// The bands step where the isobaths are drawn, so that a line and the tonal step it
/// bounds are one statement rather than two systems laid over one another.
fn depth(grid: &Grid, interval: i32, to_tile: &impl Fn(Coord<f64>) -> Coord<f64>) -> Layer {
    // The tracer walks upwards, and the sea goes down. Reading the grid as depth rather
    // than as elevation puts the deep water above the level instead of below it, so that
    // the band traced for a depth is the region that reaches it.
    let depth = grid.map(|v| -v);
    let mut features = Vec::new();
    if let Some((shallowest, deepest)) = depth.range() {
        // The first band is the deepest one that still covers the whole tile. Everything
        // above it is covered by it and could never be seen, and a tile of abyssal plain
        // would otherwise carry sixty identical rectangles, one per band between the
        // surface and the sea floor.
        let lowest = ((shallowest / f64::from(interval)).floor() as i32).max(1);
        let highest = (deepest / f64::from(interval)).floor() as i32;
        let steps: Vec<i32> = (lowest..=highest).collect();
        let levels: Vec<f64> = steps.iter().map(|&k| f64::from(k * interval)).collect();
        for (polygons, &k) in contour_polygons(&depth, &levels).into_iter().zip(&steps) {
            for polygon in polygons {
                if let Some(polygon) = onto_tile(&polygon, to_tile) {
                    features.push(Feature {
                        id: None,
                        tags: vec![(DEPTH.to_owned(), Value::from((k * interval).to_string()))],
                        geometry: Geometry::Polygon(polygon),
                    });
                }
            }
        }
    }
    Layer {
        name: Relief::Bathymetry.regions().to_owned(),
        extent: EXTENT,
        features,
    }
}

/// A region moved onto the tile, or nothing where it would draw nothing there: a ring
/// that rounds flat onto the tile grid encloses nothing and, worse, is read back as a
/// polygon with holes and no outline.
fn onto_tile(
    polygon: &Polygon<f64>,
    to_tile: &impl Fn(Coord<f64>) -> Coord<f64>,
) -> Option<Polygon<f64>> {
    let polygon = polygon.map_coords(to_tile);
    vectortile::drawable(&polygon).then_some(polygon)
}

/// The contours of the ground at every multiple of the interval the grid crosses, up to
/// `ceiling`, each tagged with its level and, every fifth, as an index contour.
fn contours(
    grid: &Grid,
    name: &str,
    interval: i32,
    ceiling: i32,
    to_tile: &impl Fn(Coord<f64>) -> Coord<f64>,
) -> Layer {
    let mut features = Vec::new();
    if let Some((min, max)) = grid.range() {
        let lowest = (min / f64::from(interval)).ceil() as i32;
        let highest =
            ((max / f64::from(interval)).floor() as i32).min(ceiling.div_euclid(interval));
        let steps: Vec<i32> = (lowest..=highest).collect();
        let levels: Vec<f64> = steps.iter().map(|&k| f64::from(k * interval)).collect();
        for (lines, &k) in contour_lines(grid, &levels).into_iter().zip(&steps) {
            let mut tags = vec![(LEVEL.to_owned(), Value::from((k * interval).to_string()))];
            if k.rem_euclid(INDEX_EVERY) == 0 {
                tags.push((INDEX.to_owned(), Value::from("yes")));
            }
            for line in lines {
                features.push(Feature {
                    id: None,
                    tags: tags.clone(),
                    geometry: Geometry::LineString(line.map_coords(to_tile)),
                });
            }
        }
    }
    Layer {
        name: name.to_owned(),
        extent: EXTENT,
        features,
    }
}

/// How many times steeper than the ground the relief is drawn, for samples `spacing`
/// metres apart on the ground.
///
/// A region of shade is a fixed fraction of the light, so a slope is drawn only once it is
/// steep enough to reach the faintest of them, and the ground's own slopes are too gentle
/// to reach it at the scale of a map. How much they must be exaggerated depends on how far
/// apart the samples are, because a slope between two points kilometres apart averages
/// away the ridges and the valleys between them. On Mapterhorn's elevation, the steepest
/// tenth of the ground in Vaud has a gradient of 0.48 between samples a hundred metres
/// apart and 0.16 between samples 1.7 kilometres apart: it flattens by a quarter with
/// every doubling. Past two kilometres the ranges themselves are averaged into swells and
/// it flattens faster, by a third to a half with every doubling, in the Alps, the
/// Himalaya, the Andes, the Rockies and the Scandes alike: from 0.10 to 0.19 at one to two
/// kilometres to under 0.02 at fifty. Exaggerated alike at every scale, the shading
/// covered 18% of Vaud at zoom 10, 6% at zoom 7 and none at zoom 5, and the planet's tiles
/// carried next to none below zoom 6.
///
/// So the exaggeration grows with the ground between the samples, as its power
/// [`FINE`] from [`FROM`] to [`KNEE`] and as its power [`COARSE`] past it, which is about
/// as fast as the slopes flatten: the share of Vaud the shading covers stays at 21 to 25%
/// from zoom 12 to zoom 5, and the steepest tenth of the Himalaya or the Andes is as steep
/// at zoom 2 as the Alps' at zoom 10. It follows the ground and not the zoom because the
/// samples of one tile are closer on the ground the nearer they are to a pole, where the
/// same zoom shows the land larger: keyed to the zoom, Greenland at zoom 2 was shaded like
/// a mountain range and the Himalaya was hardly shaded at all.
fn exaggeration(spacing: f64) -> f64 {
    let fine = (spacing / FROM).clamp(1.0, KNEE / FROM).powf(FINE);
    let coarse = (spacing / KNEE).max(1.0).powf(COARSE);
    DEEP * fine * coarse
}

/// The exaggeration of samples no more than [`FROM`] apart. It is what the map drew at the
/// latitude of the Alps when it measured the slope in the projection's metres rather than
/// on the ground, twice the slope there and 1.38 times the ground's, so that the deep zooms
/// it was drawn for are drawn as they were.
const DEEP: f64 = 1.4;

/// The ground between two samples, in metres, from which the exaggeration grows: that of
/// zoom 10 at the latitude of the Alps, below which the gradient a grid measures barely
/// depends on how far apart its samples are.
const FROM: f64 = 100.0;

/// The ground between two samples, in metres, past which the ranges are averaged away and
/// the exaggeration grows faster.
const KNEE: f64 = 2000.0;

/// How fast the exaggeration grows with the ground between samples, as a power of it, up
/// to [`KNEE`] and past it: a doubling of the ground multiplies it by 2^0.4, 1.32, then by
/// 2^0.7, 1.62.
const FINE: f64 = 0.4;
const COARSE: f64 = 0.7;

/// The elevation between two contours at a zoom level, in metres.
///
/// What sets it is not the zoom on its own but how far apart the contours land on the
/// screen, which depends on the slope: the steeper the ground, the closer the same interval
/// draws them. From zoom 10 the interval is six to seven times the ground a pixel covers at
/// 45 degrees of latitude, rounded to a number a map prints, so the same ground is drawn
/// with the same spacing at every zoom. Measured on Mapterhorn's elevation of Vaud on
/// 2026-11-20, that is some 8 pixels between contours on average over the Diablerets, a
/// massif of rock faces, where the steepest tile averages 3, and some 43 over the plateau
/// north of Lausanne. A finer interval fills a cliff with solid ink, and a coarser one
/// leaves rolling country blank: at twice to five times these, which they were, a tile
/// of the plateau held a contour or two.
///
/// It stops at ten metres. Below that, the elevation most of the world is known by, a
/// sample every thirty metres, has nothing to say, and a contour would trace its noise.
fn interval(zoom: u8) -> i32 {
    match zoom {
        0..=9 => 1000,
        10 => 500,
        11 => 200,
        12 => 100,
        13 => 50,
        14 => 20,
        _ => 10,
    }
}

/// The depth between two isobaths at a zoom level, in metres: the decision [`interval`]
/// makes about a different surface, written beside it so that the two can be compared.
///
/// It starts finer than the land's and stays coarser for longer, because the sea floor is
/// both flatter and less well known. Most of it is abyssal plain, where a thousand-metre
/// interval draws a handful of lines across an ocean, so there is room for those lines
/// from zoom zero; and none of it is surveyed anywhere near the fifty metres the land is
/// contoured at, so an interval that fine would be drawing the interpolation rather than
/// the ground. The values also put every fifth line, the one drawn heavily and labelled,
/// on a depth a chart names: five thousand, two thousand, one thousand, five hundred.
fn isobath_interval(zoom: u8) -> i32 {
    match zoom {
        0..=5 => 1000,
        6..=9 => 400,
        10..=12 => 200,
        _ => 100,
    }
}

/// The largest power of two at most `n`, for `n` of one or more.
fn floor_power_of_two(n: usize) -> usize {
    1 << (usize::BITS - 1 - n.leading_zeros())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(coords: &[(f64, f64)]) -> Feature {
        Feature {
            id: None,
            tags: vec![(LEVEL.to_owned(), Value::from("1"))],
            geometry: Geometry::Polygon(Polygon::new(
                coords.iter().map(|&(x, y)| Coord { x, y }).collect(),
                vec![],
            )),
        }
    }

    /// Simplifying drops the vertices within the tolerance, and with them any region that
    /// would round to nothing on the tile's grid, which as traced none could.
    #[test]
    fn simplifying_drops_what_would_round_to_nothing() {
        let layer = Layer {
            name: "hillshade".to_owned(),
            extent: EXTENT,
            features: vec![
                // A square with a bump on one side that the tolerance flattens.
                region(&[
                    (0.0, 0.0),
                    (100.0, 0.0),
                    (100.0, 50.0),
                    (101.0, 60.0),
                    (100.0, 70.0),
                    (100.0, 100.0),
                    (0.0, 100.0),
                    (0.0, 0.0),
                ]),
                // A sliver a fifth of a unit wide, which rounds onto one row.
                region(&[
                    (0.0, 200.0),
                    (100.0, 200.0),
                    (100.0, 200.2),
                    (0.0, 200.2),
                    (0.0, 200.0),
                ]),
            ],
        };
        let traced = simplified(layer.clone(), 0.0);
        assert_eq!(traced.features.len(), 2, "nothing is touched at zero");
        let simplified = simplified(layer, 4.0);
        assert_eq!(simplified.features.len(), 1, "the sliver is gone");
        let Geometry::Polygon(square) = &simplified.features[0].geometry else {
            panic!("a polygon");
        };
        assert_eq!(square.exterior().0.len(), 5, "and the bump with it");
    }

    /// The value of a feature's first tag.
    fn first_tag(feature: &Feature) -> &str {
        match &feature.tags[0].1 {
            Value::String(value) => value,
            other => panic!("a level is a string, not {other:?}"),
        }
    }

    /// The first tag of every feature, sorted, with whether the feature is an index.
    fn tagged(layer: &Layer) -> Vec<(String, bool)> {
        let mut tags: Vec<(String, bool)> = layer
            .features
            .iter()
            .map(|f| (first_tag(f).to_owned(), f.tag(INDEX).is_some()))
            .collect();
        tags.sort();
        tags
    }

    #[test]
    fn intervals_get_finer_with_the_zoom() {
        assert_eq!(interval(0), 1000);
        assert_eq!(interval(10), 500);
        assert_eq!(interval(11), 200);
        assert_eq!(interval(12), 100);
        assert_eq!(interval(13), 50);
        assert_eq!(interval(14), 20);
        assert_eq!(interval(15), 10);
        assert_eq!(interval(18), 10);
    }

    #[test]
    fn isobath_intervals_start_finer_and_stay_coarser() {
        assert_eq!(isobath_interval(0), 1000);
        assert_eq!(isobath_interval(5), 1000);
        assert_eq!(isobath_interval(6), 400);
        assert_eq!(isobath_interval(9), 400);
        assert_eq!(isobath_interval(12), 200);
        assert_eq!(isobath_interval(13), 100);
    }

    #[test]
    fn the_relief_stops_short_of_the_poles() {
        let everywhere = || {
            let square = |name: &str, kind| Layer {
                name: name.to_owned(),
                extent: EXTENT,
                features: vec![Feature {
                    id: None,
                    tags: vec![],
                    geometry: match kind {
                        0 => Geometry::Polygon(Polygon::new(
                            vec![
                                (-256.0, -256.0),
                                (4352.0, -256.0),
                                (4352.0, 4352.0),
                                (-256.0, 4352.0),
                                (-256.0, -256.0),
                            ]
                            .into(),
                            vec![],
                        )),
                        _ => Geometry::LineString(vec![(2048.0, -256.0), (2048.0, 4352.0)].into()),
                    },
                }],
            };
            vec![square("bathymetry", 0), square("isobath", 1)]
        };
        // Far from the poles, as traced.
        let tile = TileCoord::new(4, 8, 6).unwrap();
        assert_eq!(within_reach(everywhere(), tile), everywhere());
        // Wholly past the reach: the top row of zoom 6 starts at 84.5 degrees.
        let polar = within_reach(everywhere(), TileCoord::new(6, 10, 0).unwrap());
        assert!(polar.iter().all(|layer| layer.features.is_empty()));
        // Across it: nothing is left north of 84 degrees, within the tile or its border.
        let edge = TileCoord::new(3, 2, 0).unwrap();
        let bounds = mercator::tile_bounds(3, 2, 0);
        let cut = (bounds.max().y - mercator::project(0.0, REACH).y) / bounds.height()
            * f64::from(EXTENT);
        assert!(cut > 0.0 && cut < f64::from(EXTENT));
        for layer in within_reach(everywhere(), edge) {
            let geometry = &layer.features[0].geometry;
            let top = geo::BoundingRect::bounding_rect(geometry).unwrap().min().y;
            assert!(
                (top - cut).abs() < 1e-6,
                "{} starts at {top}, not {cut}",
                layer.name
            );
        }
        // And the same in the south, where the bottom of the tile is cut.
        let (south, bounds) = (
            TileCoord::new(3, 5, 7).unwrap(),
            mercator::tile_bounds(3, 5, 7),
        );
        let cut = (bounds.max().y + mercator::project(0.0, REACH).y) / bounds.height()
            * f64::from(EXTENT);
        for layer in within_reach(everywhere(), south) {
            let geometry = &layer.features[0].geometry;
            let bottom = geo::BoundingRect::bounding_rect(geometry).unwrap().max().y;
            assert!(
                (bottom - cut).abs() < 1e-6,
                "{} ends at {bottom}",
                layer.name
            );
        }
    }

    #[test]
    fn a_speck_of_shade_is_not_drawn() {
        // A cone in shadow on every side but one, traced at one tile unit a sample: the
        // ring a low cone casts is a speck, a high one is a region.
        let cone = |height: f64| {
            Grid::from_fn(41, 41, |x, y| {
                let r = (x as f64 - 20.0).hypot(y as f64 - 20.0);
                (height - r * height / 3.0).max(0.0)
            })
        };
        let traced = |height: f64, scale: f64| {
            shading(&cone(height), |_| 1.0, &|c: Coord<f64>| Coord {
                x: c.x * scale,
                y: c.y * scale,
            })
        };
        assert!(traced(3.0, 1.0).features.is_empty(), "a speck");
        assert!(
            !traced(3.0, 8.0).features.is_empty(),
            "the same, eight times larger"
        );
    }

    #[test]
    fn the_exaggeration_grows_with_the_ground_between_samples() {
        assert!((exaggeration(30.0) - DEEP).abs() < 1e-12);
        assert!((exaggeration(FROM) - DEEP).abs() < 1e-12);
        let ratio = |a: f64, b: f64| exaggeration(b) / exaggeration(a);
        assert!((ratio(500.0, 1000.0) - 2f64.powf(FINE)).abs() < 1e-12);
        assert!((ratio(4000.0, 8000.0) - 2f64.powf(COARSE)).abs() < 1e-12);
        // Continuous at the knee.
        assert!((exaggeration(KNEE * 0.999_999) - exaggeration(KNEE)).abs() < 1e-4);
    }

    #[test]
    fn a_gentle_slope_is_shaded_only_far_apart() {
        // Ground rising to the east and to the south, so facing the light, at a gradient
        // of 0.11: a hillside measured between samples far apart, or a gentle one measured
        // between samples close together.
        let ramp = |spacing: f64| Grid::from_fn(41, 41, |x, y| (x + y) as f64 * 0.08 * spacing);
        let at =
            |spacing: f64| shading(&ramp(spacing), |_| spacing / exaggeration(spacing), &|c| c);
        assert!(at(50.0).features.is_empty(), "flat at a large scale");
        assert!(!at(5000.0).features.is_empty(), "shaded at a small one");
    }

    #[test]
    fn floors_to_a_power_of_two() {
        assert_eq!(floor_power_of_two(1), 1);
        assert_eq!(floor_power_of_two(255), 128);
        assert_eq!(floor_power_of_two(256), 256);
        assert_eq!(floor_power_of_two(1000), 512);
    }

    #[test]
    fn schema_states_the_layers_and_their_tags() {
        assert_eq!(
            schema(Relief::Terrain),
            [
                ("hillshade", &["level"][..]),
                ("contour", &["level", "index"][..])
            ]
        );
        assert_eq!(
            schema(Relief::Bathymetry),
            [
                ("bathymetry", &["depth"][..]),
                ("isobath", &["level", "index"][..])
            ]
        );
    }

    #[test]
    fn contours_are_tagged_by_level_and_index() {
        // A ramp from 0 to 6000 metres across 61 samples, so that six levels are crossed
        // at an interval of 1000 and the index contours fall on 0 and 5000.
        let grid = Grid::from_fn(61, 3, |x, _| x as f64 * 100.0);
        let layer = contours(&grid, "contour", 1000, i32::MAX, &|c| c);
        assert_eq!(layer.name, "contour");
        assert_eq!(
            tagged(&layer),
            [
                ("1000".into(), false),
                ("2000".into(), false),
                ("3000".into(), false),
                ("4000".into(), false),
                ("5000".into(), true),
                ("6000".into(), false),
            ]
        );
    }

    #[test]
    fn isobaths_stop_below_the_shore() {
        // A ramp from 3050 metres below sea level to 2950 above: the shore and the land
        // are left to the map, and the index isobath is the one at -5 intervals.
        let grid = Grid::from_fn(61, 3, |x, _| x as f64 * 100.0 - 3050.0);
        let layer = contours(&grid, "isobath", 1000, -1000, &|c| c);
        assert_eq!(layer.name, "isobath");
        assert_eq!(
            tagged(&layer),
            [
                ("-1000".into(), false),
                ("-2000".into(), false),
                ("-3000".into(), false),
            ]
        );
        let grid = Grid::from_fn(61, 3, |x, _| x as f64 * -100.0);
        assert!(
            tagged(&contours(&grid, "isobath", 1000, -1000, &|c| c))
                .contains(&("-5000".into(), true))
        );
    }

    #[test]
    fn bands_nest_from_the_first_interval_of_depth() {
        // The sea floor falling from the shore to 6200 metres: one band per whole
        // thousand, none at the surface.
        let grid = Grid::from_fn(63, 3, |x, _| x as f64 * -100.0);
        let layer = depth(&grid, 1000, &|c| c);
        assert_eq!(layer.name, "bathymetry");
        assert_eq!(layer.features[0].tags[0].0, "depth");
        assert_eq!(
            tagged(&layer),
            [
                ("1000".into(), false),
                ("2000".into(), false),
                ("3000".into(), false),
                ("4000".into(), false),
                ("5000".into(), false),
                ("6000".into(), false),
            ]
        );
    }

    #[test]
    fn the_first_band_is_the_deepest_that_covers_the_tile() {
        // Abyssal plain between 3500 and 3900 metres down: the bands at 1000 and 2000
        // would be the tile's own rectangle, so only the one at 3000 is traced.
        let grid = Grid::from_fn(9, 9, |x, y| -3500.0 - (x + y) as f64 * 25.0);
        let layer = depth(&grid, 1000, &|c| c);
        assert_eq!(tagged(&layer), [("3000".into(), false)]);
    }

    #[test]
    fn dry_ground_is_banded_and_contoured_to_nothing() {
        let grid = Grid::from_fn(9, 9, |x, y| 100.0 + (x + y) as f64 * 25.0);
        assert!(depth(&grid, 1000, &|c| c).features.is_empty());
        assert!(
            contours(&grid, "isobath", 1000, -1000, &|c| c)
                .features
                .is_empty()
        );
    }

    #[test]
    fn shading_categorises_both_sides_of_a_ridge() {
        // A ridge running from the south-west to the north-east, sloping at about
        // forty-five degrees: its north-west face faces the light squarely, its south-east
        // face is in shadow.
        let grid = Grid::from_fn(41, 41, |x, y| 1000.0 - ((x + y) as f64 - 40.0).abs() * 7.0);
        let layer = shading(&grid, |_| 10.0, &|c| c);
        assert_eq!(layer.name, "hillshade");
        let mut categories: Vec<&str> = layer.features.iter().map(first_tag).collect();
        categories.sort_unstable();
        categories.dedup();
        assert!(categories.contains(&"1"), "{categories:?}");
        assert!(categories.contains(&"3"), "{categories:?}");
    }
}
