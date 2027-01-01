//! `arpentry landmarks`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use arpentry_collection::CollectionWriter;
use arpentry_gazetteer::{LANDMARKS, LEAST_SITELINKS};
use clap::Args;

use crate::dump::dump;

#[derive(Debug, Args)]
pub(crate) struct Landmarks {
    /// The Wikidata JSON dump, `latest-all.json.gz` from dumps.wikimedia.org, gzipped or
    /// not.
    wikidata: PathBuf,
    /// The data directory the collection is written in, as `landmarks`.
    data: PathBuf,
}

impl Landmarks {
    pub(crate) fn run(self) -> Result<()> {
        let path = self.data.join(LANDMARKS);
        let writing = || format!("cannot write {}", path.display());
        let mut writer = CollectionWriter::create(&path).with_context(writing)?;
        // The first that cannot be stored, which the pass has no way to stop at.
        let mut stored = Ok(());
        let count = arpentry_wikidata::landmarks(
            dump(&self.wikidata)?,
            LEAST_SITELINKS.into(),
            |landmark| {
                let names = landmark
                    .names
                    .iter()
                    .map(|name| (&*name.language, &*name.text));
                let feature = arpentry_gazetteer::landmark(
                    landmark.item,
                    landmark.point,
                    landmark.sitelinks,
                    names,
                );
                if stored.is_ok() {
                    stored = writer.add(landmark.item, &feature);
                }
            },
        )
        .with_context(|| format!("cannot read {}", self.wikidata.display()))?;
        stored.with_context(writing)?;
        writer.finish(None).with_context(writing)?;
        eprintln!("wrote {}: {count} landmarks", path.display());
        Ok(())
    }
}
