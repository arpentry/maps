//! The async reader answers what the blocking one does.

use std::path::PathBuf;

use arpentry_io::Blocking;
use arpentry_pmtiles::{AsyncReader, Compression, Error, Reader, TileCoord, TileId, Writer};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn tile(coord: TileCoord) -> Vec<u8> {
    format!("tile-{coord}").into_bytes()
}

fn coord_of(id: u64) -> TileCoord {
    TileCoord::from(TileId::new(id).unwrap())
}

#[tokio::test]
async fn reads_an_archive_this_crate_did_not_write() {
    let bytes = std::fs::read(fixture("tiles.pmtiles")).unwrap();
    let reader = AsyncReader::new(bytes).await.unwrap();
    assert_eq!(reader.header().addressed_tiles, 4);
    let tile = reader
        .tile(TileCoord::new(0, 0, 0).unwrap())
        .await
        .unwrap()
        .expect("the archive holds zoom 0");
    assert_eq!(
        reader.tile(TileCoord::new(1, 1, 0).unwrap()).await.unwrap(),
        Some(tile)
    );
    assert_eq!(
        reader.tile(TileCoord::new(1, 1, 1).unwrap()).await.unwrap(),
        None
    );
    assert!(reader.metadata().await.unwrap().contains("generate.py"));
}

#[tokio::test]
async fn refuses_what_is_not_an_archive() {
    let error = AsyncReader::new(b"not an archive".to_vec())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotPmtiles), "{error}");
}

/// An archive too large for its root to fit the first read makes the async reader
/// fetch the root, then a leaf per region, then the tile: the walk the blocking reader
/// makes, driven by awaits.
#[tokio::test]
async fn reads_a_file_through_leaves_on_the_blocking_pool() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("leaves.pmtiles");
    let mut writer = Writer::create(&path).unwrap();
    writer.set_tile_compression(Compression::None);
    let count: u64 = (0..=7).map(|z| 1 << (2 * z)).sum();
    for id in 0..count {
        writer.add_tile(coord_of(id), &tile(coord_of(id))).unwrap();
    }
    writer.finish().unwrap();

    let blocking = Reader::open(&path).unwrap();
    let file = Blocking::new(std::fs::File::open(&path).unwrap());
    let reader = AsyncReader::new(file).await.unwrap();
    assert_eq!(reader.header(), blocking.header());
    for id in [0, 1, 5, 4000, 12345, count - 1] {
        let coord = coord_of(id);
        assert_eq!(
            reader.tile(coord).await.unwrap(),
            Some(tile(coord)),
            "tile {coord}"
        );
        assert_eq!(
            reader.tile(coord).await.unwrap(),
            blocking.tile(coord).unwrap()
        );
    }
    assert_eq!(
        reader.tile(TileCoord::new(8, 0, 0).unwrap()).await.unwrap(),
        None
    );
    assert_eq!(
        reader.metadata().await.unwrap(),
        blocking.metadata().unwrap()
    );
}

/// One reader answers many tasks at once.
#[tokio::test(flavor = "multi_thread")]
async fn serves_tiles_to_several_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("shared.pmtiles");
    let mut writer = Writer::create(&path).unwrap();
    writer.set_tile_compression(Compression::None);
    for id in 0..341 {
        writer.add_tile(coord_of(id), &tile(coord_of(id))).unwrap();
    }
    writer.finish().unwrap();

    let reader = std::sync::Arc::new(
        AsyncReader::new(std::fs::read(&path).unwrap())
            .await
            .unwrap(),
    );
    let tasks: Vec<_> = (0..4)
        .map(|start| {
            let reader = std::sync::Arc::clone(&reader);
            tokio::spawn(async move {
                for id in (start..341).step_by(4) {
                    let coord = coord_of(id);
                    assert_eq!(reader.tile(coord).await.unwrap(), Some(tile(coord)));
                }
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
}
