//! Traces the contours and the hillshade of one map tile from a GeoTIFF, and says how long
//! each step took.
//!
//! ```sh
//! cargo run --release -p arpentry-dem --example relief -- dem.tif 12 2138 1447
//! ```

#![allow(clippy::cast_precision_loss, clippy::doc_markdown)]

use std::time::Instant;

use arpentry_dem::geotiff::GeoTiff;
use arpentry_dem::{Light, contour_lines, hillshade, mercator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path, z, x, y] = args.as_slice() else {
        eprintln!("usage: relief <dem.tif> <z> <x> <y>");
        std::process::exit(2);
    };
    let (z, x, y) = (z.parse()?, x.parse()?, y.parse()?);

    let start = Instant::now();
    let mut dem = GeoTiff::open(path)?;
    println!("opened {dem:?} in {:?}", start.elapsed());

    // A tile of 256 samples with a border of 16, so that the contours meet their neighbours.
    let (size, border): (usize, usize) = (256, 16);
    let area = mercator::tile_bounds(z, x, y);
    let cell = area.width() / size as f64;
    let padded = mercator::expand(area, border as f64 / size as f64);
    let width = size + 2 * border;

    let start = Instant::now();
    let grid = dem.sample(padded, width, width)?;
    let range = grid.range();
    println!(
        "sampled {width}x{width} in {:?}, range {range:?}",
        start.elapsed()
    );
    let Some((min, max)) = range else {
        println!("nothing but no data here");
        return Ok(());
    };

    let start = Instant::now();
    let interval = 100.0;
    let mut levels = Vec::new();
    let mut level = (min / interval).ceil() * interval;
    while level <= max {
        levels.push(level);
        level += interval;
    }
    let lines: usize = contour_lines(&grid, &levels).iter().map(Vec::len).sum();
    println!(
        "traced {lines} contour lines at {} levels {interval} m apart in {:?}",
        levels.len(),
        start.elapsed()
    );

    let start = Instant::now();
    let shade = hillshade(&grid, |_| cell / 2.0, Light::default());
    let lit = shade.values().iter().filter(|&&s| s > 128.0).count();
    println!(
        "shaded in {:?}, {lit} of {} samples lit",
        start.elapsed(),
        shade.values().len()
    );
    Ok(())
}
