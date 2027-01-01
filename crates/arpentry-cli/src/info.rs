//! `arpentry info`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use arpentry_collection::Collection;
use clap::Args;

#[derive(Debug, Args)]
pub(crate) struct Info {
    /// The collection, as a path in a data directory.
    collection: PathBuf,
}

impl Info {
    pub(crate) fn run(self) -> Result<()> {
        let collection = Collection::open(&self.collection)
            .with_context(|| format!("cannot open {}", self.collection.display()))?;
        println!("{}", serde_json::to_string_pretty(collection.header())?);
        eprintln!("{} holds {} features", collection.name(), collection.len());
        Ok(())
    }
}
