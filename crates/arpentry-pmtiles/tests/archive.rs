//! Round trips through the writer and the reader.

use std::path::Path;

use arpentry_pmtiles::{
    Bounds, Center, Compression, Error, Reader, TileCoord, TileId, TileType, Writer,
};

/// A tile whose bytes say which tile it is.
fn tile(coord: TileCoord) -> Vec<u8> {
    format!("tile-{coord}").into_bytes()
}

fn coord(z: u8, x: u32, y: u32) -> TileCoord {
    TileCoord::new(z, x, y).expect("the tests only name tiles within their zoom")
}

fn coord_of(id: u64) -> TileCoord {
    TileCoord::from(TileId::new(id).unwrap())
}

/// Every tile of every zoom up to and including `max_zoom`, in tile id order.
fn pyramid(max_zoom: u8) -> impl Iterator<Item = TileCoord> {
    let count: u64 = (0..=max_zoom).map(|z| 1 << (2 * z)).sum();
    (0..count).map(coord_of)
}

/// Degrees survive the header's fixed-point encoding to about a centimetre.
#[track_caller]
fn assert_degrees(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{actual} is not {expected}"
    );
}

fn create(path: &Path) -> Writer {
    let mut writer = Writer::create(path).unwrap();
    writer.set_tile_compression(Compression::None);
    writer.set_internal_compression(Compression::None);
    writer
}

#[test]
fn writes_and_reads_tiles() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tiles.pmtiles");

    let mut writer = create(&path);
    writer.set_metadata(r#"{"name":"test"}"#);
    writer.set_bounds(Bounds {
        min_lon: -10.0,
        min_lat: -20.0,
        max_lon: 30.0,
        max_lat: 40.0,
    });
    writer.set_center(Center {
        zoom: 2,
        lon: 1.0,
        lat: 2.0,
    });
    for c in pyramid(2) {
        writer.add_tile(c, &tile(c)).unwrap();
    }
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    let header = reader.header();
    assert_eq!(header.tile_type, TileType::Mvt);
    assert_eq!(header.tile_compression, Compression::None);
    assert_eq!(header.internal_compression, Compression::None);
    assert_eq!((header.min_zoom, header.max_zoom), (0, 2));
    assert_degrees(header.bounds.min_lon, -10.0);
    assert_degrees(header.bounds.max_lat, 40.0);
    assert_eq!(header.center.zoom, 2);
    assert_degrees(header.center.lon, 1.0);
    assert!(header.clustered);
    assert_eq!(header.addressed_tiles, 21);
    assert_eq!(header.tile_entries, 21);
    assert_eq!(header.tile_contents, 21);
    assert_eq!(reader.metadata().unwrap(), r#"{"name":"test"}"#);

    for z in 0..=2 {
        for x in 0..1 << z {
            for y in 0..1 << z {
                let c = coord(z, x, y);
                assert_eq!(reader.tile(c).unwrap(), Some(tile(c)), "tile {c}");
            }
        }
    }
    assert_eq!(reader.tile(coord(3, 0, 0)).unwrap(), None);

    let ids: Vec<u64> = reader
        .entries()
        .map(|entry| entry.unwrap().tile_id().get())
        .collect();
    assert_eq!(ids, (0..21).collect::<Vec<_>>());
}

/// The writer sizes its root to arrive with the header, so an archive with more entries
/// than that spills into leaves, and every tile must still resolve through them.
#[test]
fn writes_and_reads_through_leaf_directories() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("leaves.pmtiles");

    let mut writer = create(&path);
    // A raster scan is not tile id order, so this also exercises the sort at the end.
    for z in 0..=7 {
        for x in 0..1 << z {
            for y in 0..1 << z {
                writer
                    .add_tile(coord(z, x, y), &tile(coord(z, x, y)))
                    .unwrap();
            }
        }
    }
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    assert!(!reader.header().clustered);
    assert_eq!(reader.header().tile_entries, 21845);
    for c in [
        coord(0, 0, 0),
        coord(5, 17, 3),
        coord(7, 127, 127),
        coord(7, 0, 127),
    ] {
        assert_eq!(reader.tile(c).unwrap(), Some(tile(c)), "tile {c}");
    }
    assert_eq!(reader.tile(coord(8, 0, 0)).unwrap(), None);

    // The entries come back in id order however the leaves split them.
    let mut expected = 0;
    for entry in reader.entries() {
        let entry = entry.unwrap();
        assert_eq!(entry.tile_id().get(), expected);
        assert_eq!(reader.tile_data(&entry).unwrap(), tile(coord_of(expected)));
        expected += 1;
    }
    assert_eq!(expected, 21845);
}

/// Repeated tiles collapse into a run, but only while the run stays contiguous: a gap in
/// the tile ids must not silently claim the tiles it skips.
#[test]
fn collapses_repeated_tiles_into_runs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("runs.pmtiles");
    let content = b"repeated";

    let mut writer = create(&path);
    for id in 5..8 {
        writer.add_tile(coord_of(id), content).unwrap();
    }
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    let header = reader.header();
    assert_eq!(header.addressed_tiles, 3);
    assert_eq!(header.tile_entries, 1);
    assert_eq!(header.tile_contents, 1);
    for id in 5..8 {
        assert_eq!(
            reader.tile(coord_of(id)).unwrap().as_deref(),
            Some(&content[..])
        );
    }
    let entries: Vec<_> = reader.entries().map(Result::unwrap).collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].run_length(), 3);
    let tiles: Vec<u64> = entries[0].tiles().map(TileId::get).collect();
    assert_eq!(tiles, [5, 6, 7]);
}

#[test]
fn does_not_extend_runs_across_skipped_tiles() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gaps.pmtiles");
    let content = b"repeated";

    let mut writer = create(&path);
    writer.add_tile(coord_of(5), content).unwrap();
    writer.add_tile(coord_of(7), content).unwrap();
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    let header = reader.header();
    assert_eq!(header.addressed_tiles, 2);
    assert_eq!(header.tile_entries, 2);
    // The repeated content is stored once and pointed at twice.
    assert_eq!(header.tile_contents, 1);
    assert_eq!(
        reader.tile(coord_of(5)).unwrap().as_deref(),
        Some(&content[..])
    );
    assert_eq!(reader.tile(coord_of(6)).unwrap(), None);
    assert_eq!(
        reader.tile(coord_of(7)).unwrap().as_deref(),
        Some(&content[..])
    );
}

/// Tiles may arrive in any order, but the archive is only clustered when they arrived
/// sorted, and a reader must not be told otherwise. Runs are still found once sorted.
#[test]
fn sorts_tiles_that_arrive_out_of_order() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unclustered.pmtiles");

    let mut writer = create(&path);
    writer.add_tile(coord_of(7), b"same").unwrap();
    writer.add_tile(coord_of(1), b"one").unwrap();
    writer.add_tile(coord_of(6), b"same").unwrap();
    writer.add_tile(coord_of(5), b"same").unwrap();
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    assert!(!reader.header().clustered);
    assert_eq!(reader.header().addressed_tiles, 4);
    assert_eq!(reader.header().tile_entries, 2);
    assert_eq!(reader.header().tile_contents, 2);
    assert_eq!(
        reader.tile(coord_of(1)).unwrap().as_deref(),
        Some(&b"one"[..])
    );
    for id in 5..8 {
        assert_eq!(
            reader.tile(coord_of(id)).unwrap().as_deref(),
            Some(&b"same"[..])
        );
    }
}

#[test]
fn refuses_a_tile_added_twice() {
    let directory = tempfile::tempdir().unwrap();

    // In order, the repeat is caught as it arrives.
    let mut writer = create(&directory.path().join("in-order.pmtiles"));
    writer.add_tile(coord(1, 0, 0), b"a").unwrap();
    let error = writer.add_tile(coord(1, 0, 0), b"b").unwrap_err();
    assert!(
        matches!(error, Error::DuplicateTile(c) if c == coord(1, 0, 0)),
        "{error}"
    );

    // Out of order, it is caught when the entries are sorted.
    let mut writer = create(&directory.path().join("out-of-order.pmtiles"));
    writer.add_tile(coord(2, 0, 0), b"a").unwrap();
    writer.add_tile(coord(1, 0, 0), b"b").unwrap();
    writer.add_tile(coord(2, 0, 0), b"c").unwrap();
    let error = writer.finish().unwrap_err();
    assert!(
        matches!(error, Error::DuplicateTile(c) if c == coord(2, 0, 0)),
        "{error}"
    );
}

#[test]
fn derives_the_header_from_the_tiles() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("derived.pmtiles");

    let mut writer = create(&path);
    writer.set_tile_type(TileType::Png);
    // The north-west quarter of the world at zoom 1, and a tile inside it at zoom 3.
    writer.add_tile(coord(1, 0, 0), b"a").unwrap();
    writer.add_tile(coord(3, 1, 1), b"b").unwrap();
    writer.finish().unwrap();

    let header = Reader::open(&path).unwrap().header().clone();
    assert_eq!(header.tile_type, TileType::Png);
    assert_eq!((header.min_zoom, header.max_zoom), (1, 3));
    assert_degrees(header.bounds.min_lon, -180.0);
    assert_degrees(header.bounds.max_lon, 0.0);
    assert_degrees(header.bounds.min_lat, 0.0);
    assert_degrees(header.bounds.max_lat, 85.051_129);
    assert_eq!(header.center.zoom, 1);
    assert_degrees(header.center.lon, -90.0);
    assert_degrees(header.center.lat, 42.525_564);
}

#[test]
fn writes_gzipped_archives_by_default() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("gzipped.pmtiles");

    let mut writer = Writer::create(&path).unwrap();
    writer.set_metadata(r#"{"name":"gzipped"}"#);
    let packed = Compression::Gzip.compress(&tile(coord(0, 0, 0))).unwrap();
    writer.add_tile(coord(0, 0, 0), &packed).unwrap();
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    assert_eq!(reader.header().internal_compression, Compression::Gzip);
    assert_eq!(reader.header().tile_compression, Compression::Gzip);
    assert_eq!(reader.metadata().unwrap(), r#"{"name":"gzipped"}"#);
    let stored = reader.tile(coord(0, 0, 0)).unwrap().unwrap();
    assert_eq!(stored, packed);
    assert_eq!(
        Compression::Gzip.decompress(&stored).unwrap(),
        tile(coord(0, 0, 0))
    );
}

#[test]
fn writes_an_empty_archive() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("empty.pmtiles");
    create(&path).finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    assert_eq!(reader.header().addressed_tiles, 0);
    assert_eq!(reader.tile(coord(0, 0, 0)).unwrap(), None);
    assert_eq!(reader.entries().count(), 0);
}

#[test]
fn a_dropped_writer_leaves_nothing_behind() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("abandoned.pmtiles");
    {
        let mut writer = create(&path);
        writer.add_tile(coord(0, 0, 0), b"a").unwrap();
    }
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn a_finished_writer_leaves_only_the_archive() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("finished.pmtiles");
    let mut writer = create(&path);
    writer.add_tile(coord(0, 0, 0), b"a").unwrap();
    writer.finish().unwrap();

    let names: Vec<_> = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["finished.pmtiles"]);
}

/// A reader is shared, not divided: threads answer tiles from one reader at once.
#[test]
fn serves_tiles_from_several_threads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shared.pmtiles");
    let mut writer = create(&path);
    for c in pyramid(6) {
        writer.add_tile(c, &tile(c)).unwrap();
    }
    writer.finish().unwrap();

    let reader = Reader::open(&path).unwrap();
    std::thread::scope(|scope| {
        for start in 0..4 {
            let reader = &reader;
            scope.spawn(move || {
                for c in pyramid(6).skip(start).step_by(4) {
                    assert_eq!(reader.tile(c).unwrap(), Some(tile(c)));
                }
            });
        }
    });
}
