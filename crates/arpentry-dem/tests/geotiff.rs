//! Reading the fixtures under `tests/data`, which `generate.py` writes with GDAL. Every one
//! holds a value linear in its pixel position, so a test states what a sample should be
//! from the placement alone: bicubic interpolation and reprojection both carry a plane
//! through unchanged.

#![allow(clippy::cast_precision_loss, clippy::float_cmp, clippy::doc_markdown)]

use std::io::Cursor;
use std::path::PathBuf;

use arpentry_dem::geotiff::{Crs, Error, GeoTiff};
use arpentry_dem::mercator;
use geo::{Coord, Rect};
use tiff::encoder::{TiffEncoder, colortype};
use tiff::tags::Tag;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn rect(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Rect<f64> {
    Rect::new(Coord { x: min_x, y: min_y }, Coord { x: max_x, y: max_y })
}

#[track_caller]
fn assert_close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

/// The value of `linear_4326.tif` at a longitude and latitude.
fn plane_4326(lon: f64, lat: f64) -> f64 {
    1000.0 + 100.0 * lon + 10.0 * lat
}

#[test]
fn opens_a_tiled_geographic_file() {
    let dem = GeoTiff::open(fixture("linear_4326.tif")).unwrap();
    assert_eq!((dem.width(), dem.height()), (40, 30));
    assert_eq!(dem.crs(), Crs::Geographic);
    assert_eq!(dem.bounds(), rect(6.0, 45.0, 8.0, 46.5));
}

#[test]
fn reads_pixels_across_tiles_with_no_data_as_nan() {
    let mut dem = GeoTiff::open(fixture("linear_4326.tif")).unwrap();
    let grid = dem.read(0, 0, 40, 30).unwrap();
    for j in 0..30 {
        for i in 0..40 {
            let value = grid[(i, j)];
            if (2..5).contains(&i) && (2..5).contains(&j) {
                assert!(value.is_nan(), "({i}, {j}) is no data");
            } else {
                let lon = 6.0 + (i as f64 + 0.5) * 0.05;
                let lat = 46.5 - (j as f64 + 0.5) * 0.05;
                assert_close(value, plane_4326(lon, lat), 1e-3);
            }
        }
    }
}

#[test]
fn a_window_may_reach_outside_the_file() {
    let mut dem = GeoTiff::open(fixture("linear_4326.tif")).unwrap();
    let grid = dem.read(-2, 28, 5, 5).unwrap();
    assert!(grid[(0, 0)].is_nan());
    assert!(grid[(1, 0)].is_nan());
    assert!(grid[(2, 0)].is_finite());
    assert!(grid[(2, 1)].is_finite());
    assert!(grid[(2, 2)].is_nan(), "row 30 is past the end");
    assert_close(grid[(2, 1)], plane_4326(6.025, 45.025), 1e-3);
}

#[test]
fn samples_a_geographic_file_over_a_mercator_rectangle() {
    let mut dem = GeoTiff::open(fixture("linear_4326.tif")).unwrap();
    let area = Rect::new(mercator::project(6.6, 45.3), mercator::project(7.6, 46.1));
    let grid = dem.sample(area, 32, 24).unwrap();
    let (cell_width, cell_height) = (area.width() / 32.0, area.height() / 24.0);
    for j in 0..24 {
        for i in 0..32 {
            let centre = Coord {
                x: area.min().x + (i as f64 + 0.5) * cell_width,
                y: area.max().y - (j as f64 + 0.5) * cell_height,
            };
            let (lon, lat) = mercator::unproject(centre);
            assert_close(grid[(i, j)], plane_4326(lon, lat), 2e-3);
        }
    }
}

#[test]
fn samples_a_tile_that_overhangs_the_file() {
    let mut dem = GeoTiff::open(fixture("linear_4326.tif")).unwrap();
    // Zoom 7 tile (66, 45) spans about 5.6..8.4 by 44.6..46.6, past the file on three sides.
    let area = mercator::tile_bounds(7, 66, 45);
    let grid = dem.sample(area, 64, 64).unwrap();
    let bounds = dem.bounds();
    let (mut inside, mut outside) = (0, 0);
    for j in 0..64 {
        for i in 0..64 {
            let centre = Coord {
                x: area.min().x + (i as f64 + 0.5) * area.width() / 64.0,
                y: area.max().y - (j as f64 + 0.5) * area.height() / 64.0,
            };
            let (lon, lat) = mercator::unproject(centre);
            let value = grid[(i, j)];
            if lon < bounds.min().x
                || lon > bounds.max().x
                || lat < bounds.min().y
                || lat > bounds.max().y
            {
                assert!(value.is_nan(), "({lon}, {lat}) is outside the file");
                outside += 1;
            } else if value.is_finite() {
                // Inside, but the edge repeats and the no-data patch spreads, so only a
                // sample well clear of both has to match the plane.
                let clear = lon > 6.4 && lon < 7.9 && lat > 45.1 && lat < 46.2;
                if clear {
                    assert_close(value, plane_4326(lon, lat), 2e-3);
                }
                inside += 1;
            }
        }
    }
    assert!(
        inside > 1000 && outside > 500,
        "{inside} inside, {outside} outside"
    );
}

#[test]
fn reads_a_mercator_bigtiff_placed_at_pixel_centres() {
    let mut dem = GeoTiff::open(fixture("linear_3857.tif")).unwrap();
    assert_eq!((dem.width(), dem.height()), (100, 50));
    assert_eq!(dem.crs(), Crs::WebMercator);
    assert_eq!(
        dem.bounds(),
        rect(700_000.0, 5_800_000.0, 900_000.0, 5_900_000.0)
    );

    let grid = dem.read(0, 0, 100, 50).unwrap();
    for j in 0..50 {
        for i in 0..100 {
            assert_eq!(grid[(i, j)], (100 + 2 * i + 3 * j) as f64);
        }
    }

    let area = rect(720_000.0, 5_820_000.0, 880_000.0, 5_880_000.0);
    let grid = dem.sample(area, 80, 30).unwrap();
    for j in 0..30 {
        for i in 0..80 {
            let x = area.min().x + (i as f64 + 0.5) * area.width() / 80.0;
            let y = area.max().y - (j as f64 + 0.5) * area.height() / 30.0;
            let column = (x - 700_000.0) / 2000.0 - 0.5;
            let row = (5_900_000.0 - y) / 2000.0 - 0.5;
            assert_close(grid[(i, j)], 100.0 + 2.0 * column + 3.0 * row, 1e-6);
        }
    }
}

#[test]
fn reads_a_rotated_placement() {
    let mut dem = GeoTiff::open(fixture("rotated_4326.tif")).unwrap();
    assert_eq!(dem.crs(), Crs::Geographic);
    // Corners at (0,0), (20,0), (0,20), (20,20) of x = 7 + 0.01 i + 0.002 j, y = 46 + 0.003 i - 0.01 j.
    let bounds = dem.bounds();
    assert_close(bounds.min().x, 7.0, 1e-9);
    assert_close(bounds.max().x, 7.24, 1e-9);
    assert_close(bounds.min().y, 45.8, 1e-9);
    assert_close(bounds.max().y, 46.06, 1e-9);

    let grid = dem.read(0, 0, 20, 20).unwrap();
    assert_eq!(grid[(3, 4)], 5.0 * 3.0 + 7.0 * 4.0);

    let area = Rect::new(
        mercator::project(7.08, 45.9),
        mercator::project(7.14, 45.95),
    );
    let grid = dem.sample(area, 10, 10).unwrap();
    for j in 0..10 {
        for i in 0..10 {
            let centre = Coord {
                x: area.min().x + (i as f64 + 0.5) * area.width() / 10.0,
                y: area.max().y - (j as f64 + 0.5) * area.height() / 10.0,
            };
            let (lon, lat) = mercator::unproject(centre);
            // Invert the placement by hand.
            let (dx, dy) = (lon - 7.0, lat - 46.0);
            let det = 0.01 * -0.01 - 0.002 * 0.003;
            let column = (dx * -0.01 - dy * 0.002) / det;
            let row = (dy * 0.01 - dx * 0.003) / det;
            assert_close(grid[(i, j)], 5.0 * (column - 0.5) + 7.0 * (row - 0.5), 1e-6);
        }
    }
}

#[test]
fn refuses_what_it_cannot_place() {
    assert!(matches!(
        GeoTiff::open(fixture("no_crs.tif")),
        Err(Error::UnknownCrs)
    ));
    assert!(matches!(
        GeoTiff::open(fixture("epsg_2056.tif")),
        Err(Error::UnsupportedCrs(2056))
    ));
    assert!(matches!(
        GeoTiff::open(fixture("bands.tif")),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        GeoTiff::open(fixture("missing.tif")),
        Err(Error::Io(_))
    ));
    assert!(matches!(
        GeoTiff::new(Cursor::new(b"not a tiff")),
        Err(Error::Tiff(_))
    ));
}

/// A GeoTIFF written in memory: `rows` strips of one row, so that reading it all cycles
/// the chunk cache several times over.
fn strips(rows: u32) -> Vec<u8> {
    strips_of(rows, 0.01)
}

/// The same file, with pixels of a size in degrees.
fn strips_of(rows: u32, pixel: f64) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut bytes).unwrap();
    let mut image = encoder
        .new_image::<colortype::Gray32Float>(8, rows)
        .unwrap();
    image.rows_per_strip(1).unwrap();
    let tags = image.encoder();
    tags.write_tag(Tag::ModelTiepointTag, &[0.0, 0.0, 0.0, 6.0, 47.0, 0.0][..])
        .unwrap();
    tags.write_tag(Tag::ModelPixelScaleTag, &[pixel, pixel, 0.0][..])
        .unwrap();
    // Version 1.1.0, three keys: geographic model, pixel is area, WGS 84.
    tags.write_tag(
        Tag::GeoKeyDirectoryTag,
        &[
            1u16, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326,
        ][..],
    )
    .unwrap();
    let data: Vec<f32> = (0..rows * 8).map(|i| (i / 8) as f32).collect();
    image.write_data(&data).unwrap();
    bytes.into_inner()
}

#[test]
fn reads_through_a_cache_smaller_than_the_file() {
    let mut dem = GeoTiff::new(Cursor::new(strips(100))).unwrap();
    assert_eq!((dem.width(), dem.height()), (8, 100));
    assert_eq!(dem.bounds(), rect(6.0, 46.0, 6.08, 47.0));
    for pass in 0..2 {
        let grid = dem.read(0, 0, 8, 100).unwrap();
        for j in 0..100 {
            assert_eq!(grid[(3, j)], j as f64, "pass {pass}");
        }
    }
    let grid = dem.read(0, 95, 8, 10).unwrap();
    assert_eq!(grid[(0, 4)], 99.0);
    assert!(grid[(0, 5)].is_nan());
}

/// Overwrites the value of a tag that holds a single number, as a corrupt file would.
fn claim(bytes: &mut [u8], tag: Tag, value: u32) {
    let field = |bytes: &[u8], at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let directory = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entry = (0..usize::from(field(bytes, directory)))
        .map(|i| directory + 2 + 12 * i)
        .find(|&entry| field(bytes, entry) == tag.to_u16())
        .expect("the tag is in the file");
    bytes[entry + 8..entry + 12].copy_from_slice(&value.to_le_bytes());
}

/// Pixels so small that the tile lies further off, in pixels, than an `i64` counts.
#[test]
fn a_tile_beyond_any_pixel_reads_as_no_data() {
    let mut dem = GeoTiff::new(Cursor::new(strips_of(4, 1e-30))).unwrap();
    let grid = dem.sample(mercator::tile_bounds(7, 66, 45), 4, 4).unwrap();
    assert!(grid.values().iter().all(|value| value.is_nan()));
}

/// Samples narrower than a byte come back packed, and are refused even where a row is so
/// short that it holds a byte for each of them. Those between two widths never come back.
#[test]
fn refuses_samples_packed_within_a_byte() {
    let read = |bits: u32, width: u32| {
        let mut bytes = strips(4);
        claim(&mut bytes, Tag::ImageWidth, width);
        claim(&mut bytes, Tag::BitsPerSample, bits);
        claim(&mut bytes, Tag::SampleFormat, 1);
        GeoTiff::new(Cursor::new(bytes))
            .and_then(|mut dem| dem.read(0, 0, width as usize, 4))
            .map(|_| ())
    };
    for width in [1, 2, 8] {
        for bits in [1, 4, 7] {
            let result = read(bits, width);
            assert!(
                matches!(
                    result,
                    Err(Error::Unsupported("samples narrower than a byte"))
                ),
                "{bits} bits, {width} across: {result:?}"
            );
        }
        for bits in [9, 12, 15] {
            let result = read(bits, width);
            assert!(
                matches!(result, Err(Error::Tiff(_))),
                "{bits} bits, {width} across: {result:?}"
            );
        }
    }
}

/// Eighteen quintillion pixels are refused, not counted into an `i64` or allocated.
#[test]
fn refuses_a_window_larger_than_memory() {
    let mut bytes = strips_of(1, 1e-9);
    for tag in [Tag::ImageWidth, Tag::ImageLength, Tag::RowsPerStrip] {
        claim(&mut bytes, tag, u32::MAX);
    }
    let mut dem = GeoTiff::new(Cursor::new(bytes)).unwrap();
    let area = Rect::new(mercator::project(5.0, 42.0), mercator::project(11.0, 48.0));
    let error = dem.sample(area, 4, 4).unwrap_err();
    assert!(matches!(error, Error::Unsupported(_)), "{error}");
}
