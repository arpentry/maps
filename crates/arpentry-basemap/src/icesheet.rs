//! The ice of Antarctica as the small scales draw it: a level per zoom below
//! [`AS_IT_IS_FROM`], each the site's pieces united and simplified to a pixel at that zoom.
//!
//! The ice sheet polygons are the ice cut into a grid, at the detail of the coastline the
//! water polygons are cut from: 14,798 pieces and 4.2 million vertices, which tiles from
//! [`AS_IT_IS_FROM`] up draw as they are, as they draw the water polygons. Drawn so at zoom 6,
//! one tile of the Antarctic Peninsula weighed 1.7 MB.
//!
//! A level is a partition of the tiles two zooms up, each covering four by four tiles of the
//! level: the pieces a partition tile gathers are united, which takes the grid's cuts away;
//! the specks of ice and the holes in it smaller than [`SMALLEST`] are dropped, the holes
//! being rock that the map draws only once it is larger than that; and the union is
//! simplified by a pixel at the level's zoom, keeping its rings from crossing. The engine then cuts what comes out to the partition tile, without its buffer.
//! So neighbouring tiles meet on a straight edge through the ice, each having simplified a
//! shape that ran on past it, and differ at most where a coast crosses the edge, by less than
//! the pixel the simplification moved it.
//!
//! Two other ways were measured on the peninsula and set aside. Simplifying the pieces as they
//! are drawn, with a query's `simplify`, simplifies each one apart, and where a coast crosses a
//! cut one side drops the crossing and the other keeps it: lines of bare land up to seventy
//! pixels long along the cuts. A `generalize` chain merges the ice into one sheet the size of
//! the continent, which every tile of Antarctica, a hundred thousand of them at zoom 9, would
//! clip in full.

use std::ops::RangeInclusive;

use arpentry_collection::{Feature, Value, snap};
use arpentry_generalize::{merge_areas, repair, simplify_preserving};
use arpentry_pipeline::{Partition, Recipes, tile};
use geo::{Area, Geometry, LineString, MultiPolygon, Polygon};

/// The version of the levels, changed whenever what one computes changes. Apart from the
/// basemap's other recipes, so that a change here rebuilds the levels and nothing else.
const VERSION: &str = "icesheet/1";

/// The zoom from which the ice is drawn as the site cuts it, as the ocean is drawn from the
/// water polygons: at a pixel of 150 metres the coastline's own detail is worth its bytes.
const AS_IT_IS_FROM: u8 = 10;

/// The zooms with a level of their own; the document reads the ones it draws.
const LEVELS: RangeInclusive<u8> = 0..=AS_IT_IS_FROM - 1;

/// The smallest speck of ice, and the smallest hole in it, a level keeps, in square pixels at
/// its zoom.
const SMALLEST: f64 = 2.0;

/// How far past its tile a partition gathers, in pixels at the partition's zoom: past the
/// quarter pixel the simplification moves an edge at that zoom, so that what it moves near the
/// edge of what was gathered is cut away.
const BUFFER: f64 = 2.0;

/// The collection a level is written to.
fn level(zoom: u8) -> String {
    format!("icesheet.z{zoom}")
}

/// Adds a recipe per level, each reading the ice sheet polygons from `input`.
pub(crate) fn add(recipes: &mut Recipes, input: &str) {
    for zoom in LEVELS {
        let gathered = input.to_owned();
        recipes.partition(
            &level(zoom),
            &[input],
            Partition {
                zoom: zoom.saturating_sub(2),
                buffer: BUFFER,
            },
            VERSION,
            move |mut batch| simplified(batch.take(&gathered), zoom),
        );
    }
}

/// The pieces united and simplified by a pixel at `zoom`, as glacier, which is what
/// OpenStreetMap takes the ice of Antarctica to be.
fn simplified(pieces: Vec<Feature>, zoom: u8) -> Vec<Feature> {
    let pieces: Vec<Polygon<f64>> = pieces
        .into_iter()
        .flat_map(|piece| polygons(piece.geometry))
        .collect();
    if pieces.is_empty() {
        return Vec::new();
    }
    let pixel = tile::pixel(zoom);
    let smallest = SMALLEST * pixel * pixel;
    let large =
        |ring: &LineString<f64>| Polygon::new(ring.clone(), Vec::new()).unsigned_area() >= smallest;
    let kept: Vec<Polygon<f64>> = merge_areas(pieces, 0.0, 0.0)
        .0
        .into_iter()
        .filter(|polygon| large(polygon.exterior()))
        .map(|polygon| {
            let (exterior, holes) = polygon.into_inner();
            Polygon::new(
                exterior,
                holes.into_iter().filter(|hole| large(hole)).collect(),
            )
        })
        .collect();
    let united = Geometry::MultiPolygon(MultiPolygon::new(kept));
    let simplified = simplify_preserving(&united, pixel);
    // Storing the shape moves it onto the grid, which can bring rings the simplification left
    // a hair apart into contact, so it is made valid on the coordinates that will be stored.
    let settled = repair(&snap(&MultiPolygon::new(polygons(simplified))));
    if settled.0.is_empty() {
        return Vec::new();
    }
    vec![Feature::new(Geometry::MultiPolygon(settled)).with("natural", Value::from("glacier"))]
}

fn polygons(geometry: Geometry<f64>) -> Vec<Polygon<f64>> {
    match geometry {
        Geometry::Polygon(polygon) => vec![polygon],
        Geometry::MultiPolygon(polygons) => polygons.0,
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use geo::polygon;

    use super::*;

    /// Four pieces of a grid, cut through a sheet of ice, come back as the one sheet: no cut
    /// is left for a tile to draw.
    #[test]
    fn a_level_unites_the_pieces_of_the_grid() {
        let side = 100.0 * tile::pixel(6);
        let piece = |x: f64, y: f64| {
            let square = polygon![
                (x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)
            ];
            Feature::new(square.into())
        };
        let pieces = vec![
            piece(0.0, 0.0),
            piece(side, 0.0),
            piece(0.0, side),
            piece(side, side),
        ];
        let drawn = simplified(pieces, 6);
        assert_eq!(drawn.len(), 1);
        let Geometry::MultiPolygon(sheet) = &drawn[0].geometry else {
            panic!("not a multipolygon");
        };
        assert_eq!(sheet.0.len(), 1, "one sheet");
        assert_eq!(sheet.0[0].exterior().0.len(), 5, "four corners, no cut");
        let expected = 4.0 * side * side;
        assert!((sheet.unsigned_area() - expected).abs() < 1e-6 * expected);
    }

    #[test]
    fn every_zoom_below_the_pieces_has_a_level() {
        let mut recipes = Recipes::new();
        add(&mut recipes, "icesheet_polygons");
        let names: Vec<&str> = recipes.names().collect();
        assert_eq!(names.len(), usize::from(AS_IT_IS_FROM));
        assert_eq!(names.first(), Some(&"icesheet.z0"));
        assert_eq!(names.last(), Some(&"icesheet.z9"));
    }
}
