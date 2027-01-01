//! Reading an archive written from the specification by a script that shares nothing with
//! this crate, which is the only check that the layout read here is the one the
//! specification describes rather than merely the one the crate writes.

use std::path::PathBuf;

use arpentry_pmtiles::{Compression, Error, MAX_ZOOM, Reader, TileCoord, TileType};

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// Degrees survive the header's fixed-point encoding to about a centimetre.
#[track_caller]
fn assert_degrees(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{actual} is not {expected}"
    );
}

#[test]
fn reads_an_archive_this_crate_did_not_write() {
    let reader = Reader::open(path("tiles.pmtiles")).unwrap();
    let header = reader.header();
    assert_eq!(header.tile_type, TileType::Mvt);
    assert_eq!(header.internal_compression, Compression::Gzip);
    assert_eq!(header.tile_compression, Compression::Gzip);
    assert_eq!((header.min_zoom, header.max_zoom), (0, 1));
    assert_degrees(header.bounds.min_lon, -180.0);
    assert_degrees(header.bounds.min_lat, -85.0);
    assert_degrees(header.bounds.max_lon, 180.0);
    assert_degrees(header.bounds.max_lat, 85.0);
    assert_eq!(header.center.zoom, 1);
    assert_degrees(header.center.lon, 7.5);
    assert_degrees(header.center.lat, 46.25);
    assert!(header.clustered);
    assert_eq!(header.addressed_tiles, 4);
    assert_eq!(header.tile_entries, 3);
    assert_eq!(header.tile_contents, 2);

    let tile = |z, x, y| reader.tile(TileCoord::new(z, x, y).unwrap()).unwrap();
    // A tile comes back as stored: gzipped, as the header declares.
    let world = tile(0, 0, 0).expect("the archive holds zoom 0");
    assert_eq!(&world[..2], &[0x1f, 0x8b]);
    let raw = Compression::Gzip.decompress(&world).unwrap();
    assert!(raw.windows(6).any(|name| name == b"square"));
    // One entry stands for the two western tiles, and another points back at the first's
    // content.
    let west = tile(1, 0, 0).expect("the archive holds the north-west");
    assert_ne!(west, world);
    assert_eq!(tile(1, 0, 1), Some(west));
    assert_eq!(tile(1, 1, 0), Some(world.clone()));
    assert_eq!(tile(1, 1, 1), None);
    assert_eq!(tile(2, 0, 0), None);

    let metadata = reader.metadata().unwrap();
    assert!(metadata.starts_with('{'));
    assert!(metadata.contains(r#""generator": "generate.py""#));

    let entries: Vec<_> = reader.entries().map(Result::unwrap).collect();
    let runs: Vec<_> = entries
        .iter()
        .map(|entry| (entry.tile_id().get(), entry.run_length()))
        .collect();
    assert_eq!(runs, [(0, 1), (1, 2), (4, 1)]);
    assert_eq!(reader.tile_data(&entries[2]).unwrap(), world);
}

#[test]
fn refuses_what_is_not_an_archive() {
    for bytes in [b"".as_slice(), b"not an archive", &[0; 200]] {
        let error = Reader::new(bytes).unwrap_err();
        assert!(matches!(error, Error::NotPmtiles), "{error}");
    }
}

#[test]
fn refuses_other_versions() {
    let error = Reader::new(with_header(7, &[4])).unwrap_err();
    assert!(matches!(error, Error::UnsupportedVersion(4)), "{error}");
}

#[test]
fn refuses_a_truncated_archive() {
    let mut bytes = std::fs::read(path("tiles.pmtiles")).unwrap();
    bytes.truncate(100);
    let error = Reader::new(bytes).unwrap_err();
    assert!(matches!(error, Error::Malformed { .. }), "{error}");
}

/// The fixture with one field of its header overwritten: 7 is the offset of the version, 8
/// of the root directory's offset, 16 of its length, and 100 of the zoom levels.
fn with_header(offset: usize, field: &[u8]) -> Vec<u8> {
    let mut bytes = std::fs::read(path("tiles.pmtiles")).unwrap();
    bytes[offset..offset + field.len()].copy_from_slice(field);
    bytes
}

/// What a header claims is not trusted: a section past the end of any file is refused, not
/// wrapped around to its start.
#[test]
fn refuses_a_root_directory_past_the_end_of_any_file() {
    let error = Reader::new(with_header(8, &u64::MAX.to_le_bytes())).unwrap_err();
    assert!(matches!(error, Error::Malformed { .. }), "{error}");
}

/// Nor is a length allocated because a header claims it: the source runs out first.
#[test]
fn a_section_longer_than_the_source_is_not_allocated() {
    for length in [1 << 62, 1 << 40] {
        let error = Reader::new(with_header(16, &u64::to_le_bytes(length))).unwrap_err();
        assert!(matches!(error, Error::Io(_)), "{error}");
    }
}

/// A header may name zoom levels deeper than any tile has an id at. The tiles it does hold
/// are read all the same, and a coordinate can be built at the zoom levels it gives.
#[test]
fn reads_the_tiles_under_a_zoom_level_no_tile_has() {
    let reader = Reader::new(with_header(100, &[MAX_ZOOM + 1, u8::MAX])).unwrap();
    let header = reader.header();
    assert_eq!((header.min_zoom, header.max_zoom), (MAX_ZOOM, MAX_ZOOM));
    let tile = reader.tile(TileCoord::new(0, 0, 0).unwrap()).unwrap();
    assert!(tile.is_some());
}

/// The reader is stated over a capability rather than a file, so an archive already in
/// memory reads the same way.
#[test]
fn reads_a_source_held_in_memory() {
    let bytes = std::fs::read(path("tiles.pmtiles")).unwrap();
    let reader = Reader::new(bytes.as_slice()).unwrap();
    assert_eq!(reader.header().addressed_tiles, 4);
    assert!(
        reader
            .tile(TileCoord::new(0, 0, 0).unwrap())
            .unwrap()
            .is_some()
    );
}
