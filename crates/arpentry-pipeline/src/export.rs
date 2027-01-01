//! Rendering every tile that holds data into an archive.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use arpentry_collection::Rect;
use arpentry_pmtiles::{TileCoord, Writer};
use rayon::prelude::*;

use crate::source::{TileError, TileSource, gzip};
use crate::tile;

/// How many tiles a core takes at a time, at most: neighbours in tile id order read the
/// same records, so a core that takes a run of them finds them in the page cache.
const RUN: usize = 64;

/// How many runs each core should get at a zoom, at least, so that the cores finish
/// together: a low zoom has few tiles and each is large, and a run of the full length would
/// leave most cores idle behind the one that took the last run.
const RUNS_PER_CORE: usize = 8;

/// The run length for a zoom of this many tiles.
fn run_length(tiles: usize) -> usize {
    (tiles / (rayon::current_num_threads() * RUNS_PER_CORE)).clamp(1, RUN)
}

/// What an export wrote.
#[derive(Clone, Debug, Default)]
pub struct ExportSummary {
    /// The tiles written: those that held something.
    pub tiles: u64,
    /// The tiles rendered, empty ones included.
    pub rendered: u64,
    /// Their gzipped size, in bytes.
    pub bytes: u64,
    pub elapsed: Duration,
}

/// Why an export stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExportError {
    #[error("cannot render tile {coord}: {error}")]
    Tile {
        coord: TileCoord,
        #[source]
        error: TileError,
    },
    #[error(transparent)]
    Archive(#[from] arpentry_pmtiles::Error),
}

/// Renders the tiles of `source` at `zooms`, and over `area` where one is given, into
/// `writer`.
///
/// For each zoom, takes the source's coverage in tile id order, renders the tiles on every
/// core, and writes the ones that hold something, gzipped, still in tile id order.
/// Rendering is deterministic and the order is fixed, so the same data gives the same
/// archive. The caller sets the archive's metadata and finishes it.
///
/// An `area` in metres keeps the tiles it meets and no others, and the source is told of
/// it so that it looks only near it: an export of a corner of the world costs the corner.
/// A source knows where it holds something and needs no help, but relief stretched past
/// the zoom it was traced at covers four times the tiles per level, so a corner is worth
/// asking for.
///
/// # Errors
///
/// The first tile that cannot be rendered, or the archive, if it cannot be written.
pub fn export(
    source: &dyn TileSource,
    zooms: RangeInclusive<u8>,
    area: Option<Rect>,
    writer: &mut Writer,
) -> Result<ExportSummary, ExportError> {
    let start = Instant::now();
    let mut summary = ExportSummary::default();
    let area = area.unwrap_or_else(tile::world);
    for zoom in zooms {
        let coords: Vec<TileCoord> = source
            .coverage(zoom, area)
            .meeting(zoom, area)
            .iter()
            .collect();
        summary.rendered += coords.len() as u64;
        write(source, &coords, writer, &mut summary)?;
    }
    summary.elapsed = start.elapsed();
    Ok(summary)
}

/// Renders tiles on every core and writes them in the order of `coords` as they arrive in
/// any other, holding on to the ones that arrive early.
fn write(
    source: &dyn TileSource,
    coords: &[TileCoord],
    writer: &mut Writer,
    summary: &mut ExportSummary,
) -> Result<(), ExportError> {
    type Rendered = Result<Option<Vec<u8>>, ExportError>;
    let run = run_length(coords.len());
    let (sender, receiver) =
        mpsc::sync_channel::<(usize, Rendered)>(rayon::current_num_threads() * RUN);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let failed = &failed;
        scope.spawn(move || {
            coords
                .chunks(run)
                .enumerate()
                .par_bridge()
                .for_each(|(index, chunk)| {
                    for (offset, &coord) in chunk.iter().enumerate() {
                        if failed.load(Ordering::Relaxed) {
                            return;
                        }
                        let rendered = render(source, coord);
                        if sender.send((index * run + offset, rendered)).is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                    }
                });
        });

        let mut early = BTreeMap::new();
        let mut next = 0;
        let mut outcome = Ok(());
        'receive: for (index, rendered) in &receiver {
            early.insert(index, rendered);
            while let Some(rendered) = early.remove(&next) {
                let written = rendered.and_then(|tile| {
                    if let Some(tile) = tile {
                        summary.tiles += 1;
                        summary.bytes += tile.len() as u64;
                        writer.add_tile(coords[next], &tile)?;
                    }
                    Ok(())
                });
                next += 1;
                if written.is_err() {
                    outcome = written;
                    failed.store(true, Ordering::Relaxed);
                    break 'receive;
                }
            }
        }
        drop(receiver);
        outcome
    })
}

fn render(source: &dyn TileSource, coord: TileCoord) -> Result<Option<Vec<u8>>, ExportError> {
    let failed = |error| ExportError::Tile { coord, error };
    match source.tile(coord).map_err(failed)? {
        Some(tile) => Ok(Some(compressed(&tile).map_err(failed)?)),
        None => Ok(None),
    }
}

thread_local! {
    /// The last tile this core compressed, and what it compressed to.
    static LAST: RefCell<Option<(Vec<u8>, Vec<u8>)>> = const { RefCell::new(None) };
}

/// The tile gzipped, or the last one's bytes again when it is the same tile: a core walks
/// tiles in tile id order, and the tiles of open water, stretched from one floor, are the
/// same bytes one after another, so most of them are compressed by comparing them.
fn compressed(tile: &[u8]) -> Result<Vec<u8>, TileError> {
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some((seen, bytes)) = last.as_ref()
            && seen == tile
        {
            return Ok(bytes.clone());
        }
        let bytes = gzip(tile)?;
        *last = Some((tile.to_vec(), bytes.clone()));
        Ok(bytes)
    })
}
