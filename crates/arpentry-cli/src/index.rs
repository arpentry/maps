//! `arpentry index`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use arpentry_collection::Collection;
use arpentry_search::Entry;
use clap::Args;

#[derive(Debug, Args)]
pub(crate) struct Index {
    /// The collections of places, each as a path in a data directory: `places`, and
    /// `places.address` beside it where the addresses are entries. Or a gazetteer archive
    /// alone, to write it again with other landmarks.
    #[arg(required = true)]
    places: Vec<PathBuf>,
    /// The gazetteer archive to write.
    archive: PathBuf,
    /// The collection of landmarks `arpentry landmarks` writes. Each is found among the
    /// places, and then by its name from anywhere.
    #[arg(long)]
    landmarks: Option<PathBuf>,
}

impl Index {
    pub(crate) fn run(self) -> Result<()> {
        // A collection is a directory and an archive a file.
        let summary = match &*self.places {
            [archive] if archive.is_file() => self.rebuild(archive),
            _ => self.build(),
        }?;
        eprintln!("wrote {}: {summary}", self.archive.display());
        Ok(())
    }

    fn build(&self) -> Result<arpentry_search::Summary> {
        let collections = self
            .places
            .iter()
            .map(|path| open(path))
            .collect::<Result<Vec<_>>>()?;
        let entries = || collections.iter().flat_map(arpentry_gazetteer::entries);
        let landmarks = self.known(entries())?;
        arpentry_search::build(entries(), landmarks, &self.archive).with_context(|| self.writing())
    }

    fn rebuild(&self, archive: &Path) -> Result<arpentry_search::Summary> {
        let reading = || format!("cannot read {}", archive.display());
        // The first part that cannot be read, which ends the entries.
        let mut read = Ok(());
        let entries = arpentry_search::entries(archive)
            .with_context(reading)?
            .map_while(|entry| entry.map_err(|error| read = Err(error)).ok());
        let landmarks = self.known(entries)?;
        read.with_context(reading)?;
        arpentry_search::rebuild(archive, landmarks, &self.archive).with_context(|| self.writing())
    }

    /// The landmarks among the entries, where there are landmarks to look for.
    fn known(&self, entries: impl Iterator<Item = Entry>) -> Result<Vec<Entry>> {
        let Some(path) = &self.landmarks else {
            return Ok(Vec::new());
        };
        let all = open(path)?;
        let known = arpentry_gazetteer::known(&all, entries);
        eprintln!("{} of {} landmarks are on the map", known.len(), all.len());
        Ok(known)
    }

    fn writing(&self) -> String {
        format!("cannot write {}", self.archive.display())
    }
}

fn open(path: &Path) -> Result<Collection> {
    Collection::open(path).with_context(|| format!("cannot open {}", path.display()))
}
