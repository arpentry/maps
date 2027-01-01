//! `arpentry index`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use arpentry_collection::Collection;
use clap::Args;

#[derive(Debug, Args)]
pub(crate) struct Index {
    /// The collections of places, each as a path in a data directory: `places`, and
    /// `places.address` beside it where the addresses are entries.
    #[arg(required = true)]
    collections: Vec<PathBuf>,
    /// The gazetteer archive to write.
    archive: PathBuf,
}

impl Index {
    pub(crate) fn run(self) -> Result<()> {
        let collections = self
            .collections
            .iter()
            .map(|path| {
                Collection::open(path).with_context(|| format!("cannot open {}", path.display()))
            })
            .collect::<Result<Vec<_>>>()?;
        let entries = collections.iter().flat_map(arpentry_gazetteer::entries);
        let summary = arpentry_search::build(entries, &self.archive)
            .with_context(|| format!("cannot write {}", self.archive.display()))?;
        eprintln!("wrote {}: {summary}", self.archive.display());
        Ok(())
    }
}
