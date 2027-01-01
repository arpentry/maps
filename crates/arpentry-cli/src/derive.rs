//! `arpentry derive`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use arpentry_maplibre::map::MapSpec;
use arpentry_pipeline::{DeriveOptions, DeriveSummary, Recipes, chains};
use clap::Args;

use crate::document::Document;

#[derive(Debug, Args)]
pub(crate) struct Derive {
    /// The map document whose chains are built.
    map: PathBuf,
    /// The data directory the collections are read from and written to.
    data: PathBuf,
    /// The collections to build, each with the ones it is built from; every collection the
    /// recipes and the map's chains describe when none is named.
    collections: Vec<String>,
    /// A recipe to rebuild whether or not it is stale, with what depends on it. May be
    /// given several times.
    #[arg(long)]
    force: Vec<String>,
}

impl Derive {
    pub(crate) fn run(self, recipes: &Recipes) -> Result<()> {
        let spec = Document::read(&self.map)?.spec;
        let options = DeriveOptions {
            force: self.force,
            targets: self.collections,
        };
        let summary = build(&spec, recipes, &self.data, &options)?;
        eprintln!("{summary}");
        if !summary.succeeded() {
            bail!("not every stale collection could be built");
        }
        Ok(())
    }
}

/// Builds what the program's recipes and the document's chains describe, where it is
/// stale.
pub(crate) fn build(
    spec: &MapSpec,
    recipes: &Recipes,
    data: &Path,
    options: &DeriveOptions,
) -> Result<DeriveSummary> {
    let mut all = recipes.clone();
    all.extend(chains(spec)?);
    arpentry_pipeline::derive(&all, data, options)
        .with_context(|| format!("cannot derive in {}", data.display()))
}
