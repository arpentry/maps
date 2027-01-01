//! Prints what an archive says about itself, then reads every tile to time the reader.
//!
//! ```sh
//! cargo run --release -p arpentry-pmtiles --example show -- planet.pmtiles
//! ```

use std::time::Instant;

use arpentry_pmtiles::{Reader, TileCoord};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: show <archive.pmtiles>")?;
    let reader = Reader::open(&path)?;
    let header = reader.header();
    println!("tile type: {}", header.tile_type);
    println!("tile compression: {}", header.tile_compression);
    println!("internal compression: {}", header.internal_compression);
    println!("zoom: {} to {}", header.min_zoom, header.max_zoom);
    let b = header.bounds;
    println!(
        "bounds: {} {} {} {}",
        b.min_lon, b.min_lat, b.max_lon, b.max_lat
    );
    let c = header.center;
    println!("center: {} {} at zoom {}", c.lon, c.lat, c.zoom);
    println!("clustered: {}", header.clustered);
    println!("addressed tiles: {}", header.addressed_tiles);
    println!("tile entries: {}", header.tile_entries);
    println!("tile contents: {}", header.tile_contents);
    println!("metadata: {}", reader.metadata()?);

    let start = Instant::now();
    let (mut tiles, mut bytes) = (0u64, 0u64);
    for entry in reader.entries() {
        let entry = entry?;
        let first = TileCoord::from(entry.tile_id());
        let data = reader.tile(first)?.ok_or("an entry addresses no tile")?;
        tiles += entry.run_length();
        bytes += data.len() as u64;
    }
    let elapsed = start.elapsed();
    #[expect(clippy::cast_precision_loss, reason = "a rate, not a count")]
    let rate = tiles as f64 / elapsed.as_secs_f64();
    println!("read {tiles} tiles, {bytes} bytes, in {elapsed:.2?} ({rate:.0} tiles/s)");
    Ok(())
}
