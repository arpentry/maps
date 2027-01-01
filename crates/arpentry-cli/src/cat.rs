//! `arpentry cat`.

use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use arpentry_collection::{Collection, Rect, Zooms, text};
use clap::Args;

use crate::degrees::parse_bbox;

#[derive(Debug, Args)]
pub(crate) struct Cat {
    /// The collection, as a path in a data directory.
    collection: PathBuf,
    /// Only the features whose envelope meets this box, as west,south,east,north in
    /// degrees.
    #[arg(long, value_parser = parse_bbox)]
    bbox: Option<Rect>,
    /// Only the features drawn at this zoom.
    #[arg(long)]
    zoom: Option<u8>,
}

impl Cat {
    pub(crate) fn run(self) -> Result<()> {
        let collection = Collection::open(&self.collection)
            .with_context(|| format!("cannot open {}", self.collection.display()))?;
        let area = self
            .bbox
            .unwrap_or_else(|| Rect::new([f64::MIN, f64::MIN], [f64::MAX, f64::MAX]));
        let zooms = self.zoom.map_or(Zooms::ALL, Zooms::at);

        let mut out = BufWriter::with_capacity(1 << 16, io::stdout().lock());
        let mut written = 0u64;
        let outcome = collection.query(area, zooms).try_for_each(|feature| {
            written += 1;
            text::write(&feature, &mut out)
        });
        match outcome.and_then(|()| out.flush()) {
            // A reader that stops early -- `head`, say -- is not a failure of this one.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            result => result?,
        }
        eprintln!("wrote {written} features of {}", collection.name());
        Ok(())
    }
}
