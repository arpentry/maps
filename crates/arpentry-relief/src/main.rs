//! Traces the relief of an archive of terrain tiles into an archive of vector tiles.
//!
//! ```sh
//! arpentry-relief mapterhorn.pmtiles terrain.pmtiles
//! arpentry-relief --relief bathymetry gebco.pmtiles bathymetry.pmtiles
//! ```
//!
//! Reads Terrarium tiles -- Mapterhorn's, GEBCO's, or any archive of them -- over a
//! bounding box, traces every map tile in it, and writes them as one archive of vector
//! tiles. Each tile carries the two layers of one relief in the shape the basemap styles:
//! `hillshade` and `contour` for the land, `bathymetry` and `isobath` for the sea floor.
//! Progress goes to stderr; nothing goes to stdout.
//!
//! What a relief looks like is the tracer's decision and is not repeated as options, so
//! that an archive cannot be written to a different design from the map that reads it.
//! What is decided here is only which relief, which elevation, what ground, how deep, and
//! how finely: `--simplify` is how far a traced line may be moved to drop the vertices a
//! reader could not see, half a pixel by default.

// Tile columns and rows are `f64` on the way from degrees and are clamped into the zoom
// before they are integers again.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

mod elevation;
#[cfg(test)]
mod fixture;
mod relief;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

use anyhow::{Context, Result, ensure};
use arpentry_maplibre::map::Relief;
use arpentry_maplibre::vectortile::{self, Tile};
use arpentry_pmtiles::{Bounds, Compression, MAX_ZOOM, TileCoord, TileId, Writer};
use clap::Parser;
use rayon::prelude::*;

use elevation::Elevation;

#[derive(Debug, Parser)]
#[command(name = "arpentry-relief", version, about)]
struct Cli {
    /// The archive of Terrarium tiles to trace, such as Mapterhorn's or one built from
    /// GEBCO.
    input: PathBuf,

    /// The archive of vector tiles to write.
    output: PathBuf,

    /// The relief to trace the elevation as: terrain, the shaded and contoured land, or
    /// bathymetry, the sea floor banded by depth and contoured.
    #[arg(long, value_parser = parse_relief, default_value = Relief::Terrain.block())]
    relief: Relief,

    /// The ground to trace, as west,south,east,north in degrees. Defaults to the ground
    /// the input covers, which its own header states.
    #[arg(long, value_parser = parse_bounds)]
    bbox: Option<Bounds>,

    /// The first zoom level to trace.
    #[arg(long, default_value_t = 0)]
    min_zoom: u8,

    /// The last zoom level to trace. Defaults to the deepest level of the input.
    #[arg(long)]
    max_zoom: Option<u8>,

    /// The attribution recorded in the output. Defaults to the input's.
    #[arg(long)]
    attribution: Option<String>,

    /// How far simplification may move a traced line or boundary, in pixels of a tile 512
    /// pixels across. Tracing leaves a vertex at every cell a boundary crosses, and half a
    /// pixel removes most of them without moving anything a screen can show; 0 writes the
    /// geometry as it comes off the grid.
    #[arg(long, default_value_t = 0.5)]
    simplify: f64,
}

/// The pixels across a tile, which is what the tolerance is given in.
const TILE_PIXELS: f64 = 512.0;

/// How many map tiles a core takes at a time.
///
/// Neighbouring map tiles read the same tiles of the archive, and the tiles are traced in
/// an order that keeps neighbours together, so a core that takes a run of them decodes a
/// tile of the archive once for the whole run rather than waiting for the core beside it
/// to. Sixteen is a block of four by four map tiles at the resolution of the archive,
/// which reads a block of two by two of its tiles and their edges.
const RUN: usize = 16;

fn main() -> Result<()> {
    run(&Cli::parse())
}

fn run(cli: &Cli) -> Result<()> {
    let elevation = Elevation::open(&cli.input)?;
    let max_zoom = cli.max_zoom.unwrap_or(elevation.max_zoom());
    ensure!(
        cli.min_zoom <= max_zoom && max_zoom <= MAX_ZOOM,
        "zoom levels run from {} to {max_zoom}, and an archive addresses 0 to {MAX_ZOOM}",
        cli.min_zoom
    );
    ensure!(
        cli.simplify.is_finite() && cli.simplify >= 0.0,
        "--simplify is a distance in pixels, so a number no less than zero, not {}",
        cli.simplify
    );
    let tolerance = cli.simplify * f64::from(vectortile::EXTENT) / TILE_PIXELS;
    let bounds = cli.bbox.unwrap_or_else(|| within_world(elevation.bounds()));
    let coords = tiles(bounds, cli.min_zoom, max_zoom);

    let mut writer = Writer::create(&cli.output)
        .with_context(|| format!("cannot create {}", cli.output.display()))?;
    writer.set_metadata(metadata(
        cli.relief,
        cli.attribution.as_deref().or(elevation.attribution()),
    ));
    writer.set_bounds(bounds);

    // Tracing a tile is arithmetic over a grid, so the tiles are traced on every core,
    // each core taking the next run of them as it frees up, and handed to this thread to
    // be written. A few tiles take seconds where most take milliseconds, so the tracers
    // do not wait for one another at any point: the writer puts the tiles back in order
    // instead.
    let (sender, receiver) = mpsc::sync_channel(rayon::current_num_threads() * 4);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            coords
                .chunks(RUN)
                .enumerate()
                .par_bridge()
                .for_each(|(run, chunk)| {
                    for (offset, &coord) in chunk.iter().enumerate() {
                        if failed.load(Ordering::Relaxed) {
                            return;
                        }
                        let tile = trace(&elevation, cli.relief, coord, tolerance);
                        // The writer only hangs up once it has failed, and the error is
                        // its.
                        if sender.send((run * RUN + offset, tile)).is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                    }
                });
            // Hanging up is what ends the writer's loop, so the sender is owned here.
            drop(sender);
        });
        write(&mut writer, &coords, &receiver).inspect_err(|_| {
            failed.store(true, Ordering::Relaxed);
            drop(receiver);
        })
    })?;
    eprintln!();
    writer.finish()?;
    eprintln!(
        "wrote {} tiles of {}, zoom {} to {max_zoom}, to {}",
        coords.len(),
        cli.relief.block(),
        cli.min_zoom,
        cli.output.display()
    );
    Ok(())
}

/// A tile as the archive stores it: its two layers, encoded and gzipped.
fn trace(
    elevation: &Elevation,
    relief: Relief,
    coord: TileCoord,
    tolerance: f64,
) -> Result<Vec<u8>> {
    let layers = relief::trace(elevation, relief, coord, tolerance)
        .with_context(|| format!("cannot trace tile {coord}"))?;
    Ok(Compression::Gzip.compress(&vectortile::encode(&Tile { layers }))?)
}

/// Writes the tiles in the order of `coords` as they arrive in any other, holding on to
/// the ones that arrive early. Stops at the first tile that failed to trace.
fn write(
    writer: &mut Writer,
    coords: &[TileCoord],
    receiver: &Receiver<(usize, Result<Vec<u8>>)>,
) -> Result<()> {
    let mut early = BTreeMap::new();
    let mut next = 0;
    for (index, tile) in receiver {
        early.insert(index, tile?);
        while let Some(tile) = early.remove(&next) {
            writer.add_tile(coords[next], &tile)?;
            next += 1;
        }
        eprint!("\rtraced {next} of {} tiles", coords.len());
    }
    Ok(())
}

/// The tileset description a viewer reads: the layers and the fields a style can use.
fn metadata(relief: Relief, attribution: Option<&str>) -> String {
    let vector_layers: Vec<serde_json::Value> = relief::schema(relief)
        .iter()
        .map(|(id, fields)| {
            let fields: serde_json::Map<String, serde_json::Value> = fields
                .iter()
                .map(|field| ((*field).to_owned(), "String".into()))
                .collect();
            serde_json::json!({ "id": id, "fields": fields })
        })
        .collect();
    let mut metadata = serde_json::json!({
        "name": relief.block(),
        "vector_layers": vector_layers,
    });
    if let Some(attribution) = attribution {
        metadata["attribution"] = attribution.into();
    }
    metadata.to_string()
}

/// Every tile from `min_zoom` to `max_zoom` that touches the bounds, in tile id order,
/// which is the order that makes an archive clustered.
fn tiles(bounds: Bounds, min_zoom: u8, max_zoom: u8) -> Vec<TileCoord> {
    let mut coords = Vec::new();
    for z in min_zoom..=max_zoom {
        let (west, north) = tile_of(bounds.min_lon, bounds.max_lat, z);
        let (east, south) = tile_of(bounds.max_lon, bounds.min_lat, z);
        for x in west..=east {
            for y in north..=south {
                coords.push(TileCoord::new(z, x, y).expect("clamped into the zoom"));
            }
        }
    }
    coords.sort_by_key(|&coord| TileId::from(coord));
    coords
}

/// The column and row of the tile a position falls in at a zoom level, clamped into the
/// zoom for a position on the edge of the world.
fn tile_of(lon: f64, lat: f64, zoom: u8) -> (u32, u32) {
    let n = f64::from(1u32 << zoom);
    let edge = (1u32 << zoom) - 1;
    let x = (lon + 180.0) / 360.0 * n;
    let y = (1.0 - lat.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0 * n;
    ((x.floor() as u32).min(edge), (y.floor() as u32).min(edge))
}

/// Parses a relief by the name of the block a map declares it under.
fn parse_relief(text: &str) -> Result<Relief, String> {
    Relief::ALL
        .into_iter()
        .find(|relief| relief.block() == text)
        .ok_or_else(|| {
            let names: Vec<&str> = Relief::ALL.iter().map(|relief| relief.block()).collect();
            format!("a relief is one of {}", names.join(", "))
        })
}

/// Parses west,south,east,north in degrees, refusing a box that is reordered rather than
/// silently swapping it, and trimming one that reaches past the Web Mercator world.
fn parse_bounds(text: &str) -> Result<Bounds, String> {
    let values: Vec<f64> = text
        .split(',')
        .map(|value| {
            value
                .trim()
                .parse()
                .map_err(|e| format!("{value:?} is not a number: {e}"))
        })
        .collect::<Result<_, _>>()?;
    let [min_lon, min_lat, max_lon, max_lat] = values[..] else {
        return Err("a bounding box is four numbers: west,south,east,north".to_owned());
    };
    // `nan` parses, and compares as neither.
    if !values.iter().all(|value| value.is_finite()) {
        return Err("a bounding box is in degrees, and finite".to_owned());
    }
    if min_lon >= max_lon || min_lat >= max_lat {
        return Err("a bounding box runs west to east and south to north".to_owned());
    }
    Ok(within_world(Bounds {
        min_lon,
        min_lat,
        max_lon,
        max_lat,
    }))
}

/// The bounds trimmed to the Web Mercator world, which stops short of the poles: an
/// archive built from a global grid states the whole globe, and there is no tile past 85
/// degrees for the last rows under the ice to fall in.
fn within_world(bounds: Bounds) -> Bounds {
    let world = Bounds::WORLD;
    Bounds {
        min_lon: bounds.min_lon.max(world.min_lon),
        min_lat: bounds.min_lat.max(world.min_lat),
        max_lon: bounds.max_lon.min(world.max_lon),
        max_lat: bounds.max_lat.min(world.max_lat),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use arpentry_pmtiles::{Reader, TileType};

    use super::*;

    #[test]
    fn tiles_of_positions() {
        assert_eq!(tile_of(0.0, 0.0, 1), (1, 1));
        assert_eq!(tile_of(-180.0, 85.0511, 5), (0, 0));
        assert_eq!(tile_of(180.0, -85.0511, 5), (31, 31));
        assert_eq!(tile_of(8.54, 47.37, 12), (2145, 1434));
    }

    #[test]
    fn tiles_of_a_box_are_in_id_order() {
        let switzerland = parse_bounds("5.9559,45.8180,10.4921,47.8084").unwrap();
        let coords = tiles(switzerland, 0, 6);
        assert_eq!(coords[0], TileCoord::new(0, 0, 0).unwrap());
        assert!(
            coords
                .windows(2)
                .all(|w| TileId::from(w[0]) < TileId::from(w[1]))
        );
        assert_eq!(coords.iter().filter(|c| c.z() == 6).count(), 1);
        assert!(coords.contains(&TileCoord::new(6, 33, 22).unwrap()));
    }

    /// Trimmed to the world like any other box, one of `nan` would be the whole of it.
    #[test]
    fn a_box_that_is_not_of_numbers_is_refused() {
        assert!(parse_bounds("nan,nan,nan,nan").is_err());
        assert!(parse_bounds("5.9,45.8,inf,47.8").is_err());
    }

    #[test]
    fn bounds_are_checked_and_trimmed() {
        assert!(parse_bounds("1,2,3").is_err());
        assert!(parse_bounds("1,2,x,4").is_err());
        assert!(parse_bounds("3,2,1,4").is_err());
        let bounds = parse_bounds("-200, -90, 200, 90").unwrap();
        assert_eq!(bounds, Bounds::WORLD);
    }

    #[test]
    fn reliefs_are_named_as_the_map_declares_them() {
        assert_eq!(parse_relief("terrain").unwrap(), Relief::Terrain);
        assert_eq!(parse_relief("bathymetry").unwrap(), Relief::Bathymetry);
        assert!(parse_relief("sea").is_err());
    }

    #[test]
    fn metadata_names_the_layers_and_the_attribution() {
        let terrain: serde_json::Value =
            serde_json::from_str(&metadata(Relief::Terrain, Some("© Someone"))).unwrap();
        assert_eq!(terrain["attribution"], "© Someone");
        assert_eq!(terrain["name"], "terrain");
        assert_eq!(terrain["vector_layers"][0]["id"], "hillshade");
        assert_eq!(terrain["vector_layers"][0]["fields"]["level"], "String");
        assert_eq!(terrain["vector_layers"][1]["id"], "contour");
        assert_eq!(terrain["vector_layers"][1]["fields"]["index"], "String");
        let bathymetry: serde_json::Value =
            serde_json::from_str(&metadata(Relief::Bathymetry, None)).unwrap();
        assert!(bathymetry.get("attribution").is_none());
        assert_eq!(bathymetry["name"], "bathymetry");
        assert_eq!(bathymetry["vector_layers"][0]["id"], "bathymetry");
        assert_eq!(bathymetry["vector_layers"][0]["fields"]["depth"], "String");
        assert_eq!(bathymetry["vector_layers"][1]["id"], "isobath");
    }

    /// Runs the tracer over the whole of a fixture archive, and reads the result back.
    fn traced(
        directory: &Path,
        tile_type: TileType,
        surface: fixture::Surface,
        relief: Relief,
    ) -> Reader {
        let input = directory.join("surface.pmtiles");
        fixture::write(&input, tile_type, surface);
        let output = directory.join(format!("{}.pmtiles", relief.block()));
        run(&Cli {
            input,
            output: output.clone(),
            relief,
            bbox: None,
            min_zoom: 0,
            max_zoom: None,
            attribution: None,
            // As traced: what these tests read back is compared with the grid.
            simplify: 0.0,
        })
        .unwrap();

        if let Ok(verify) = Command::new("pmtiles").arg("verify").arg(&output).output() {
            assert!(
                verify.status.success(),
                "pmtiles verify failed:\n{}{}",
                String::from_utf8_lossy(&verify.stdout),
                String::from_utf8_lossy(&verify.stderr)
            );
        }
        Reader::open(&output).unwrap()
    }

    /// A tile of a traced archive, decoded.
    fn decoded(reader: &Reader, coord: TileCoord) -> Tile {
        let bytes = Compression::Gzip
            .decompress(&reader.tile(coord).unwrap().unwrap())
            .unwrap();
        vectortile::decode(&bytes).unwrap()
    }

    fn names(tile: &Tile) -> Vec<&str> {
        tile.layers.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn traces_the_terrain_of_an_archive() {
        for tile_type in [TileType::Png, TileType::Webp] {
            let directory = tempfile::tempdir().unwrap();
            let reader = traced(
                directory.path(),
                tile_type,
                fixture::elevation,
                Relief::Terrain,
            );
            let header = reader.header();
            assert_eq!(header.tile_type, TileType::Mvt);
            assert_eq!(header.tile_compression, Compression::Gzip);
            assert_eq!((header.min_zoom, header.max_zoom), (0, fixture::MAX_ZOOM));
            // The ground is the archive's, which the fixture writes as the whole world.
            assert_eq!(header.addressed_tiles, 85);
            assert!(header.clustered);
            let metadata: serde_json::Value =
                serde_json::from_str(&reader.metadata().unwrap()).unwrap();
            assert_eq!(metadata["attribution"], "a surface");

            // The tile spans 750 to 1500 metres of the plane, so it crosses the 1000 metre
            // contour, which is the only level at an interval of 1000.
            let tile = decoded(&reader, TileCoord::new(2, 1, 1).unwrap());
            assert_eq!(names(&tile), ["hillshade", "contour"]);
            let contour = &tile.layers[1];
            assert_eq!(contour.features.len(), 1);
            assert_eq!(
                contour.features[0].tag("level"),
                Some(&vectortile::Value::from("1000"))
            );
        }
    }

    #[test]
    fn traces_the_bathymetry_of_an_archive() {
        let directory = tempfile::tempdir().unwrap();
        let reader = traced(
            directory.path(),
            TileType::Png,
            fixture::basin,
            Relief::Bathymetry,
        );
        assert_eq!(reader.header().addressed_tiles, 85);
        let metadata: serde_json::Value =
            serde_json::from_str(&reader.metadata().unwrap()).unwrap();
        assert_eq!(metadata["name"], "bathymetry");

        // The tile reaches the centre of the basin at its south-east corner, so it holds
        // every whole thousand metres of depth down to the bottom.
        let tile = decoded(&reader, TileCoord::new(2, 1, 1).unwrap());
        assert_eq!(names(&tile), ["bathymetry", "isobath"]);
        let depths: Vec<&vectortile::Value> = tile.layers[0]
            .features
            .iter()
            .map(|f| f.tag("depth").unwrap())
            .collect();
        for depth in ["1000", "2000", "3000"] {
            assert!(
                depths.contains(&&vectortile::Value::from(depth)),
                "{depths:?}"
            );
        }
        let levels: Vec<&vectortile::Value> = tile.layers[1]
            .features
            .iter()
            .map(|f| f.tag("level").unwrap())
            .collect();
        assert!(
            levels.contains(&&vectortile::Value::from("-3000")),
            "{levels:?}"
        );
        assert!(
            !levels.contains(&&vectortile::Value::from("0")),
            "{levels:?}"
        );

        // A tile of dry ground carries both layers, empty: the sea floor was looked for
        // and found empty, rather than left to be read as a missing tile.
        let dry = decoded(&reader, TileCoord::new(3, 0, 0).unwrap());
        assert_eq!(names(&dry), ["bathymetry", "isobath"]);
        assert!(dry.layers.iter().all(|l| l.features.is_empty()));
    }
}
