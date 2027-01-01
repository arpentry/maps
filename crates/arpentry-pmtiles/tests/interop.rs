//! Checks archives written by this crate against the reference command line tool.
//!
//! `pmtiles` from go-pmtiles verifies the structure of an archive and fetches tiles
//! through its own implementation of the specification, so agreeing with it is what
//! makes an archive written here readable everywhere else. The checks are skipped, and
//! say so, on a machine without the tool.

use std::path::Path;
use std::process::Command;

use arpentry_pmtiles::{Compression, TileCoord, TileId, Writer};

fn pmtiles(args: &[&str]) -> Option<std::process::Output> {
    Command::new("pmtiles")
        .args(args)
        .output()
        .inspect_err(|_| eprintln!("skipped: the pmtiles command line tool is not installed"))
        .ok()
}

fn tile(coord: TileCoord) -> Vec<u8> {
    format!("tile-{coord}").into_bytes()
}

/// Every tile of every zoom up to and including `max_zoom`, in tile id order.
fn pyramid(max_zoom: u8) -> impl Iterator<Item = TileCoord> {
    let count: u64 = (0..=max_zoom).map(|z| 1 << (2 * z)).sum();
    (0..count).map(|id| TileCoord::from(TileId::new(id).unwrap()))
}

fn write(path: &Path, max_zoom: u8) {
    let mut writer = Writer::create(path).unwrap();
    writer.set_tile_compression(Compression::None);
    writer.set_metadata(r#"{"name":"interop"}"#);
    for coord in pyramid(max_zoom) {
        // Half the tiles of the last zoom share one blob, so runs and repeats are
        // exercised alongside plain tiles.
        let bytes = if coord.z() == max_zoom && coord.x() % 2 == 0 {
            b"ocean".to_vec()
        } else {
            tile(coord)
        };
        writer.add_tile(coord, &bytes).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn the_reference_tool_verifies_an_archive_with_leaves() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("leaves.pmtiles");
    write(&path, 8);

    let Some(output) = pmtiles(&["verify", path.to_str().unwrap()]) else {
        return;
    };
    assert!(
        output.status.success(),
        "pmtiles verify failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let show = pmtiles(&["show", path.to_str().unwrap()]).unwrap();
    let text = String::from_utf8_lossy(&show.stdout);
    assert!(text.contains("clustered: true"), "{text}");
    assert!(text.contains("max zoom: 8"), "{text}");
    assert!(text.contains("name interop"), "{text}");
}

#[test]
fn the_reference_tool_reads_the_tiles_back() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tiles.pmtiles");
    write(&path, 8);

    for coord in [
        (0, 0, 0),
        (3, 5, 2),
        (8, 255, 0),
        (8, 200, 200),
        (8, 201, 200),
    ] {
        let coord = TileCoord::new(coord.0, coord.1, coord.2).unwrap();
        let args = [
            "tile",
            path.to_str().unwrap(),
            &coord.z().to_string(),
            &coord.x().to_string(),
            &coord.y().to_string(),
        ];
        let Some(output) = pmtiles(&args) else {
            return;
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected = if coord.z() == 8 && coord.x().is_multiple_of(2) {
            b"ocean".to_vec()
        } else {
            tile(coord)
        };
        assert_eq!(output.stdout, expected, "tile {coord}");
    }
}
