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
    /// The collection of landmarks `arpentry landmarks` writes. Each is found among the
    /// places, and then by its name from anywhere.
    #[arg(long)]
    landmarks: Option<PathBuf>,
}

impl Index {
    pub(crate) fn run(self) -> Result<()> {
        let open = |path: &PathBuf| {
            Collection::open(path).with_context(|| format!("cannot open {}", path.display()))
        };
        let collections = self
            .collections
            .iter()
            .map(open)
            .collect::<Result<Vec<_>>>()?;
        let landmarks = match &self.landmarks {
            Some(path) => {
                let all = open(path)?;
                let known = arpentry_gazetteer::known(&all, &collections);
                eprintln!("{} of {} landmarks are on the map", known.len(), all.len());
                known
            }
            None => Vec::new(),
        };
        let entries = collections.iter().flat_map(arpentry_gazetteer::entries);
        let summary = arpentry_search::build(entries, landmarks, &self.archive)
            .with_context(|| format!("cannot write {}", self.archive.display()))?;
        eprintln!("wrote {}: {summary}", self.archive.display());
        Ok(())
    }
}
