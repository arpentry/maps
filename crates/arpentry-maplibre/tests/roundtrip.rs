//! Round-trips tiles written by the reference implementation through the decoder and
//! the encoder.
//!
//! The Java encoder and this one write the same fields in the same order and pick the
//! same winding, so a tile decoded and encoded again should come back byte for byte. That
//! makes an archive it wrote a test of both halves at once, against an implementation
//! that was not this one. The archive is not vendored: point `ARPENTRY_VECTOR_PMTILES`
//! at one, and the test says so and passes when it is not.

use std::time::Instant;

use arpentry_maplibre::vectortile::{self, TileRef};
use arpentry_pmtiles::Reader;

#[test]
fn round_trips_an_archive_of_the_reference_implementation() {
    let Some(path) = std::env::var_os("ARPENTRY_VECTOR_PMTILES") else {
        eprintln!("skipped: ARPENTRY_VECTOR_PMTILES names no archive of vector tiles");
        return;
    };
    let reader = Reader::open(path).unwrap();
    let compression = reader.header().tile_compression;
    let mut tiles = Vec::new();
    for entry in reader.entries() {
        let entry = entry.unwrap();
        let stored = reader.tile_data(&entry).unwrap();
        tiles.push((entry.tile_id(), compression.decompress(&stored).unwrap()));
    }

    let start = Instant::now();
    let mut decoded = Vec::with_capacity(tiles.len());
    let mut features = 0;
    for (id, bytes) in &tiles {
        let tile = vectortile::decode(bytes).unwrap_or_else(|e| panic!("tile {id}: {e}"));
        features += tile
            .layers
            .iter()
            .map(|layer| layer.features.len())
            .sum::<usize>();
        decoded.push(tile);
    }
    let decoding = start.elapsed();

    let start = Instant::now();
    let mut encoded = Vec::with_capacity(tiles.len());
    for tile in &decoded {
        encoded.push(vectortile::encode(tile));
    }
    let encoding = start.elapsed();

    let start = Instant::now();
    let mut walked = 0;
    for (_, bytes) in &tiles {
        for layer in TileRef::new(bytes).layers() {
            walked += layer.unwrap().features().count();
        }
    }
    let walking = start.elapsed();

    for ((id, bytes), again) in tiles.iter().zip(&encoded) {
        if bytes != again {
            let offset = bytes.iter().zip(again).position(|(a, b)| a != b);
            panic!(
                "tile {id} differs after a round trip: {} bytes became {}, first at {offset:?}",
                bytes.len(),
                again.len()
            );
        }
    }
    let bytes: usize = tiles.iter().map(|(_, bytes)| bytes.len()).sum();
    assert_eq!(walked, features);
    eprintln!(
        "{} tiles, {features} features, {bytes} bytes: decoded in {decoding:?}, encoded in \
         {encoding:?}, walked without decoding geometries in {walking:?}",
        tiles.len()
    );
}
