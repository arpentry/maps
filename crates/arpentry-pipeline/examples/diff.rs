//! Compares two archives tile by tile, on what a reader draws: for each tile and layer,
//! the number of features and the multiset of their tags. Vertices are not compared,
//! because two cuts of the same shape along a tile's edge differ in vertices and draw the
//! same thing.
//!
//! ```sh
//! cargo run --release -p arpentry-pipeline --example diff -- before.pmtiles after.pmtiles
//! ```
//!
//! With a tile as a third argument, `z/x/y`, prints that tile's features from both
//! archives instead, each with its tags and its envelope in tile units, to see what a
//! difference is.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use arpentry_maplibre::vectortile::{self, Tile};
use arpentry_pmtiles::{Reader, TileCoord, TileId};
use geo::BoundingRect;

/// What a layer says, without its vertices: how many features, and their tags, counted.
type Layers = BTreeMap<String, (usize, BTreeMap<String, usize>)>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(before), Some(after)) = (args.next(), args.next()) else {
        return Err("usage: diff <before.pmtiles> <after.pmtiles> [z/x/y]".into());
    };
    let before = Reader::open(&before)?;
    let after = Reader::open(&after)?;
    if let Some(tile) = args.next() {
        let parts: Vec<u32> = tile.split('/').filter_map(|p| p.parse().ok()).collect();
        let [z, x, y] = parts[..] else {
            return Err("a tile is z/x/y".into());
        };
        let coord = TileCoord::new(u8::try_from(z)?, x, y).ok_or("not a tile")?;
        for (name, reader) in [("before", &before), ("after", &after)] {
            println!("== {name}");
            print_tile(reader, coord)?;
        }
        return Ok(());
    }
    let start = Instant::now();

    let mut ids: BTreeSet<u64> = BTreeSet::new();
    for reader in [&before, &after] {
        for entry in reader.entries() {
            for id in entry?.tiles() {
                ids.insert(id.get());
            }
        }
    }

    let (mut same, mut differ, mut missing) = (0usize, 0usize, 0usize);
    let mut examples = Vec::new();
    for id in ids {
        let Some(id) = TileId::new(id) else {
            continue;
        };
        let coord = TileCoord::from(id);
        let (one, two) = (layers(&before, coord)?, layers(&after, coord)?);
        match (one, two) {
            (Some(one), Some(two)) if one == two => same += 1,
            (Some(one), Some(two)) => {
                differ += 1;
                if examples.len() < 10 {
                    examples.push(format!("{coord}: {}", describe(&one, &two)));
                }
            }
            _ => {
                missing += 1;
                if examples.len() < 10 {
                    examples.push(format!("{coord}: only in one archive"));
                }
            }
        }
    }
    println!(
        "{same} tiles the same, {differ} differ, {missing} in one archive only, in {:.1} s",
        start.elapsed().as_secs_f64()
    );
    for example in examples {
        println!("  {example}");
    }
    Ok(())
}

fn layers(
    reader: &Reader<std::fs::File>,
    coord: TileCoord,
) -> Result<Option<Layers>, Box<dyn std::error::Error>> {
    let Some(stored) = reader.tile(coord)? else {
        return Ok(None);
    };
    let bytes = reader.header().tile_compression.decompress(&stored)?;
    let tile: Tile = vectortile::decode(&bytes)?;
    let mut layers = Layers::new();
    for layer in tile.layers {
        let mut tags: BTreeMap<String, usize> = BTreeMap::new();
        for feature in &layer.features {
            for (key, value) in &feature.tags {
                *tags.entry(format!("{key}={value:?}")).or_default() += 1;
            }
        }
        layers.insert(layer.name, (layer.features.len(), tags));
    }
    Ok(Some(layers))
}

/// Every feature of a tile, by layer, with its tags and envelope.
fn print_tile(
    reader: &Reader<std::fs::File>,
    coord: TileCoord,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(stored) = reader.tile(coord)? else {
        println!("  no tile");
        return Ok(());
    };
    let bytes = reader.header().tile_compression.decompress(&stored)?;
    let tile: Tile = vectortile::decode(&bytes)?;
    for layer in tile.layers {
        println!("  layer {} ({} features)", layer.name, layer.features.len());
        let mut lines: Vec<String> = layer
            .features
            .iter()
            .map(|feature| {
                let bounds = feature.geometry.bounding_rect().map_or_else(
                    || "empty".to_owned(),
                    |b| {
                        format!(
                            "[{:.0} {:.0} {:.0} {:.0}]",
                            b.min().x,
                            b.min().y,
                            b.max().x,
                            b.max().y
                        )
                    },
                );
                format!("    {bounds} {:?}", feature.tags)
            })
            .collect();
        lines.sort();
        for line in lines {
            println!("{line}");
        }
    }
    Ok(())
}

/// The first layer that differs, and how.
fn describe(one: &Layers, two: &Layers) -> String {
    for name in one.keys().chain(two.keys()).collect::<BTreeSet<_>>() {
        match (one.get(name), two.get(name)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                return format!(
                    "layer {name}: {} features before, {} after{}",
                    a.0,
                    b.0,
                    if a.1 == b.1 { "" } else { ", tags differ" }
                );
            }
            _ => return format!("layer {name} in one archive only"),
        }
    }
    String::from("no difference found")
}
