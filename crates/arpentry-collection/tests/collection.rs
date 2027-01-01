//! A collection as its readers and writers see it: what goes in comes out, a query finds
//! what a scan finds, and a collection is replaced whole.

use std::path::Path;

use arpentry_collection::{
    Collection, CollectionError, CollectionWriter, Feature, GRID, Rect, Value, Zooms, text,
};
use geo::{Coord, Geometry, LineString, MultiPolygon, Point, Polygon};

/// A pseudo-random sequence, the same on every run.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `[low, high)`.
    #[expect(clippy::cast_precision_loss, reason = "a draw of 53 bits")]
    fn uniform(&mut self, low: f64, high: f64) -> f64 {
        low + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (high - low)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// A feature somewhere over Switzerland, of any kind, with tags of every type.
#[expect(clippy::cast_possible_truncation, reason = "draws below 20")]
fn feature(draw: &mut Draw, index: u64) -> Feature {
    let (x, y) = (
        draw.uniform(660_000.0, 1_160_000.0),
        draw.uniform(5_750_000.0, 6_080_000.0),
    );
    let size = draw.uniform(1.0, 5_000.0);
    let coord = |dx: f64, dy: f64| Coord {
        x: x + dx * size,
        y: y + dy * size,
    };
    let ring = |shrink: f64| {
        LineString::new(vec![
            coord(shrink, shrink),
            coord(1.0 - shrink, shrink),
            coord(1.0 - shrink, 1.0 - shrink),
            coord(shrink, 1.0 - shrink),
            coord(shrink, shrink),
        ])
    };
    let geometry: Geometry<f64> = match draw.below(4) {
        0 => Point::from(coord(0.0, 0.0)).into(),
        1 => LineString::new(vec![coord(0.0, 0.0), coord(1.0, 0.3), coord(0.2, 1.0)]).into(),
        2 => Polygon::new(ring(0.0), vec![ring(0.3)]).into(),
        _ => MultiPolygon::new(vec![
            Polygon::new(ring(0.0), vec![]),
            Polygon::new(ring(0.4), vec![]),
        ])
        .into(),
    };
    let min = draw.below(18) as u8;
    let zooms = if draw.below(3) == 0 {
        Zooms::ALL
    } else {
        Zooms::new(min, min + 1 + draw.below(3) as u8).unwrap()
    };
    Feature::new(geometry)
        .with_zooms(zooms)
        .with("name", Value::from(format!("feature {index}")))
        .with("rank", Value::Integer(i64::try_from(index).unwrap() - 50))
        .with("area", Value::Float(size))
        .with(
            if index.is_multiple_of(2) {
                "even"
            } else {
                "odd"
            },
            Value::Bool(true),
        )
}

fn features(count: u64) -> Vec<(u64, Feature)> {
    let mut draw = Draw(0x2545_f491_4f6c_dd1d);
    (0..count)
        .map(|index| (index * 7 + 3, feature(&mut draw, index)))
        .collect()
}

fn write(path: &Path, features: &[(u64, Feature)]) -> Collection {
    let mut writer = CollectionWriter::create(path).unwrap();
    for (id, feature) in features {
        writer.add(*id, feature).unwrap();
    }
    writer.finish(None).unwrap()
}

/// Every coordinate of the two geometries, in order, within half a cell of each other.
fn same_on_the_grid(stored: &Geometry<f64>, original: &Geometry<f64>) -> bool {
    use geo::CoordsIter;
    stored.coords_count() == original.coords_count()
        && stored
            .coords_iter()
            .zip(original.coords_iter())
            .all(|(a, b)| (a.x - b.x).abs() <= GRID && (a.y - b.y).abs() <= GRID)
}

#[test]
fn what_goes_in_comes_out() {
    let data = tempfile::tempdir().unwrap();
    let written = features(500);
    let collection = write(&data.path().join("things"), &written);
    assert_eq!(collection.len(), 500);
    assert_eq!(collection.header().name, "things");
    assert_eq!(
        collection.header().keys,
        ["area", "even", "name", "odd", "rank"]
    );
    assert_eq!(
        collection.header().geometry,
        ["LineString", "MultiPolygon", "Point", "Polygon"]
    );

    for (id, original) in &written {
        let stored = collection.get(*id).unwrap();
        assert_eq!(stored.id(), *id);
        let owned = stored.to_owned();
        assert_eq!(owned.zooms, original.zooms);
        assert_eq!(owned.tags, original.tags);
        assert!(
            same_on_the_grid(&owned.geometry, &original.geometry),
            "{id}"
        );
        assert_eq!(stored.get("name"), original.get("name").map(Value::as_ref));
        assert!(!stored.has("missing"));

        // A key found once reads what its name reads, and the tags by key are the tags.
        for (name, value) in stored.tags() {
            let key = collection.key(name).unwrap();
            assert_eq!(stored.value(key), Some(value));
            assert_eq!(stored.value(key), stored.get(name));
        }
        let by_key: Vec<_> = stored.keyed().map(|(_, value)| value).collect();
        let by_name: Vec<_> = stored.tags().map(|(_, value)| value).collect();
        assert_eq!(by_key, by_name);
    }
    assert!(collection.key("missing").is_none());
    assert!(collection.get(4).is_none());
    assert!(collection.get(u64::MAX).is_none());
}

#[test]
fn a_query_finds_exactly_what_a_scan_over_envelopes_finds() {
    let data = tempfile::tempdir().unwrap();
    let collection = write(&data.path().join("things"), &features(3000));
    let mut draw = Draw(0x9e37_79b9_7f4a_7c15);
    for _ in 0..200 {
        let (x, y) = (
            draw.uniform(600_000.0, 1_200_000.0),
            draw.uniform(5_700_000.0, 6_100_000.0),
        );
        let side = draw.uniform(10.0, 80_000.0);
        let area = Rect::new([x, y], [x + side, y + side]);
        let zooms = if draw.below(4) == 0 {
            Zooms::ALL
        } else {
            #[expect(clippy::cast_possible_truncation, reason = "a draw below 20")]
            Zooms::at(draw.below(20) as u8)
        };
        let found: Vec<u64> = collection.query(area, zooms).map(|f| f.id()).collect();
        let scanned: Vec<u64> = collection
            .iter()
            .filter(|f| f.envelope().intersects(area) && f.zooms().meets(zooms))
            .map(|f| f.id())
            .collect();
        assert_eq!(found, scanned);
    }
}

#[test]
fn storage_order_does_not_depend_on_the_order_features_were_added() {
    let data = tempfile::tempdir().unwrap();
    let forward = features(400);
    let mut backward = forward.clone();
    backward.reverse();
    let a = write(&data.path().join("a"), &forward);
    let b = write(&data.path().join("b"), &backward);
    let ids = |c: &Collection| c.iter().map(|f| f.id()).collect::<Vec<_>>();
    assert_eq!(ids(&a), ids(&b));
    let bytes = |name: &str| std::fs::read(data.path().join(name).join("features")).unwrap();
    assert_eq!(bytes("a"), bytes("b"), "the same features, the same bytes");
    assert_ne!(a.header().generation, b.header().generation);
}

#[test]
fn refuses_an_identifier_given_twice_and_publishes_nothing() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("twice");
    let mut writer = CollectionWriter::create(&path).unwrap();
    let point = Feature::new(Point::new(0.0, 0.0).into());
    writer.add(1, &point).unwrap();
    writer.add(2, &point).unwrap();
    writer.add(1, &point).unwrap();
    assert!(matches!(
        writer.finish(None),
        Err(CollectionError::DuplicateId(1))
    ));
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_dir(data.path()).unwrap().count(),
        0,
        "nothing left behind"
    );
}

#[test]
fn a_replaced_collection_stays_readable_by_whoever_opened_it() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("roads");
    let old = write(&path, &features(10));
    let new = write(&path, &features(20));
    assert_eq!(old.len(), 10);
    assert_eq!(old.iter().count(), 10, "the old files are still mapped");
    assert_eq!(new.len(), 20);
    assert_eq!(Collection::open(&path).unwrap().len(), 20);
    let entries = std::fs::read_dir(data.path()).unwrap().count();
    assert_eq!(entries, 2, "the name and the one generation it points at");
}

#[test]
fn the_text_form_reads_back_as_the_same_features() {
    let data = tempfile::tempdir().unwrap();
    let collection = write(&data.path().join("things"), &features(300));
    let mut lines = Vec::new();
    for feature in collection.iter() {
        text::write(&feature, &mut lines).unwrap();
    }
    let lines = String::from_utf8(lines).unwrap();

    let mut writer = CollectionWriter::create(&data.path().join("again")).unwrap();
    for line in lines.lines() {
        let parsed = text::parse(line).unwrap();
        assert_eq!(parsed.dropped, 0);
        writer.add(parsed.id.unwrap(), &parsed.feature).unwrap();
    }
    let again = writer.finish(None).unwrap();
    let everything = |c: &Collection| c.iter().map(|f| (f.id(), f.to_owned())).collect::<Vec<_>>();
    assert_eq!(everything(&again), everything(&collection));
}

#[test]
fn an_empty_collection_is_a_collection() {
    let data = tempfile::tempdir().unwrap();
    let collection = write(&data.path().join("empty"), &[]);
    assert!(collection.is_empty());
    assert_eq!(
        collection
            .query(Rect::new([-1e9, -1e9], [1e9, 1e9]), Zooms::ALL)
            .count(),
        0
    );
    assert!(collection.get(0).is_none());
    assert_eq!(collection.header().bounds, None);
}

#[test]
fn refuses_what_is_not_a_collection() {
    let data = tempfile::tempdir().unwrap();
    assert!(matches!(
        Collection::open(&data.path().join("missing")),
        Err(CollectionError::NotFound(_))
    ));
    assert!(matches!(
        CollectionWriter::create(&data.path().join("Bad Name")),
        Err(CollectionError::InvalidName(_))
    ));

    let path = data.path().join("damaged");
    write(&path, &features(50));
    let file = path.join("features");
    let bytes = std::fs::read(&file).unwrap();
    // A replacement is written beside and renamed over, as a collection's own files are.
    let replacement = path.join("features.tmp");
    std::fs::write(&replacement, &bytes[..bytes.len() - 3]).unwrap();
    std::fs::rename(&replacement, &file).unwrap();
    assert!(matches!(
        Collection::open(&path),
        Err(CollectionError::Corrupt { .. })
    ));
}

/// Batches encoded on other threads, out of order and under identifiers relative to a base,
/// are the collection the same features added one by one are, to the byte.
#[test]
fn batches_encoded_apart_write_the_collection_adding_writes() {
    let data = tempfile::tempdir().unwrap();
    let features: Vec<(u64, Feature)> = (0..500)
        .zip(features(500).into_iter().map(|f| f.1))
        .collect();
    write(&data.path().join("added"), &features);

    let mut writer = CollectionWriter::create(&data.path().join("appended")).unwrap();
    let encoder = writer.encoder();
    let batches: Vec<(u64, arpentry_collection::Batch)> = std::thread::scope(|scope| {
        let threads: Vec<_> = features
            .chunks(120)
            .map(|chunk| {
                let mut encoder = encoder.clone();
                scope.spawn(move || {
                    let mut batch = encoder.batch();
                    // Each under its position in the chunk: the base is the chunk's first.
                    for (position, (_, feature)) in (0..).zip(chunk) {
                        encoder.encode(position, feature, &mut batch).unwrap();
                    }
                    (chunk[0].0, batch)
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    for (base, batch) in batches.iter().rev() {
        writer.append(batch, *base).unwrap();
    }
    writer.finish(None).unwrap();

    for file in ["features", "ids", "index"] {
        let read = |name: &str| std::fs::read(data.path().join(name).join(file)).unwrap();
        assert_eq!(read("appended"), read("added"), "{file}");
    }
}

#[test]
fn a_batch_is_appended_to_the_writer_it_was_encoded_for() {
    let data = tempfile::tempdir().unwrap();
    let one = CollectionWriter::create(&data.path().join("one")).unwrap();
    let mut other = CollectionWriter::create(&data.path().join("other")).unwrap();
    let mut encoder = one.encoder();
    let mut batch = encoder.batch();
    encoder.encode(1, &features(1)[0].1, &mut batch).unwrap();
    assert_eq!(batch.len(), 1);
    let refused = other.append(&batch, 0).unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
}
