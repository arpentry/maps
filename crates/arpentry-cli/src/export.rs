//! `arpentry export`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use arpentry_collection::{Rect, mercator};
use arpentry_pmtiles::{Bounds, Writer};
use clap::{Args, ValueEnum};

use crate::degrees::parse_bbox;
use crate::document::Document;

/// Whether the deepest written tile stands on its own, or carries more than its own zoom
/// for a worker to cut from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    /// Tiles at every zoom through `--maxzoom`, each compiled for that same ceiling: an
    /// archive that answers on its own, at whatever depth `--maxzoom` names.
    Regular,
    /// Tiles only through `--maxzoom`, with the deepest one compiled through the
    /// document's own maxzoom instead and written at a finer grid (`docs/serving.md` §3):
    /// an archive meant to sit behind a worker that cuts the zooms above `--maxzoom` out
    /// of it, and still find what a deeper style layer needs.
    Custom,
}

#[derive(Debug, Args)]
pub(crate) struct Export {
    /// The map document.
    map: PathBuf,
    /// The data directory the collections are read from.
    data: PathBuf,
    /// The archive to write.
    archive: PathBuf,
    /// The first zoom to export; the map's by default.
    #[arg(long)]
    minzoom: Option<u8>,
    /// The last zoom to export; the map's by default.
    #[arg(long)]
    maxzoom: Option<u8>,
    /// The extent to export, as west,south,east,north in degrees; the map's by default.
    #[arg(long, value_parser = parse_bbox)]
    bbox: Option<Rect>,
    /// Whether the archive holds exactly the zooms it writes, or carries more at the
    /// deepest one for a worker to cut from; regular by default.
    #[arg(long, value_enum, default_value = "regular")]
    mode: Mode,
}

impl Export {
    pub(crate) fn run(self) -> Result<()> {
        let document = Document::read(&self.map)?;
        tiles(
            document,
            &self.data,
            &self.archive,
            Zooms {
                min: self.minzoom,
                max: self.maxzoom,
            },
            self.bbox,
            self.mode,
        )
    }
}

/// Exports the map document at `map`, over the collections in `data`, into the PMTiles archive
/// at `archive`, as `arpentry export` does given nothing else: for a program that packs a map
/// with more beside it.
///
/// # Errors
///
/// When the document cannot be read, or its tiles rendered or written.
pub fn export(map: &Path, data: &Path, archive: &Path) -> Result<()> {
    tiles(
        Document::read(map)?,
        data,
        archive,
        Zooms::default(),
        None,
        Mode::Regular,
    )
}

/// The zooms an export is asked for; the document's where they are not given.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Zooms {
    pub(crate) min: Option<u8>,
    pub(crate) max: Option<u8>,
}

/// Renders every tile of `document` that holds data, over the collections in `data`, into
/// the PMTiles archive at `archive`, and says how it went on standard error.
pub(crate) fn tiles(
    mut document: Document,
    data: &Path,
    archive: &Path,
    zooms: Zooms,
    bbox: Option<Rect>,
    mode: Mode,
) -> Result<()> {
    let ceiling = document.spec.source.maxzoom;
    let (first, last) = (
        zooms.min.unwrap_or(document.spec.source.minzoom),
        zooms.max.unwrap_or(ceiling),
    );
    ensure!(
        first <= last,
        "the zooms run from --minzoom up to --maxzoom"
    );

    let compiled = match mode {
        Mode::Regular => {
            // The deepest zoom of an archive is the one a worker cuts every deeper
            // zoom out of, and a cut magnifies without adding, so that zoom is
            // written on a finer grid than the zooms that are only ever read. Which
            // zoom that is belongs to the export and not to the document --
            // `--maxzoom` stops an archive short of what the document draws -- so
            // the document is told what is being written before the renderer reads
            // it. Left at the document's own deepest, an archive exported shallower
            // would be written coarse throughout and the zooms cut from it would
            // arrive in steps.
            document.spec.source.maxzoom = last;
            last
        }
        Mode::Custom => {
            ensure!(
                last <= ceiling,
                "--maxzoom ({last}) cannot be past the document's own maxzoom \
                 ({ceiling}) in --mode custom; use --mode regular to write past it"
            );
            // The document's own ceiling is left alone: the tileset, and so the
            // deepest written zoom's queries, stay compiled through it, which is
            // what lets that zoom carry what a style layer past `--maxzoom` needs.
            ceiling
        }
    };
    let map = document.open(data, Some(last))?;

    // What is exported and what the archive says it holds are the same rectangle.
    let area = bbox.or_else(|| map.bounds());

    let mut writer =
        Writer::create(archive).with_context(|| format!("cannot create {}", archive.display()))?;
    let mut tilejson = map.tilejson();
    tilejson.minzoom = Some(first);
    tilejson.maxzoom = Some(last);
    let mut metadata = serde_json::to_value(&tilejson)?;
    // Namespaced so it can never collide with a TileJSON member, present or future,
    // and written for both modes so its absence never has to be read as "regular".
    // Descriptive only: `Overzoom`/`AsyncArchive` cut and magnify a stored tile's
    // bytes without caring what zoom they were compiled for, so nothing here reads
    // it back -- it is for a person or a tool looking at the archive from outside.
    metadata["arpentry"] = serde_json::json!({
        "mode": mode,
        "write_maxzoom": last,
        "compiled_maxzoom": compiled,
    });
    writer.set_metadata(metadata.to_string());
    if let Some(area) = area {
        let [min_lon, min_lat] = mercator::to_degrees(area.min[0], area.min[1]);
        let [max_lon, max_lat] = mercator::to_degrees(area.max[0], area.max[1]);
        writer.set_bounds(Bounds {
            min_lon,
            min_lat,
            max_lon,
            max_lat,
        });
    }
    let summary = arpentry_pipeline::export(map.tiles(), first..=last, area, &mut writer)?;
    writer.finish()?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a size in megabytes, for people"
    )]
    let megabytes = summary.bytes as f64 / 1e6;
    eprintln!(
        "exported {} tiles of {} rendered, zooms {first} to {last}, {megabytes:.1} MB in {:.1} s, to {}",
        summary.tiles,
        summary.rendered,
        summary.elapsed.as_secs_f64(),
        archive.display()
    );
    Ok(())
}
