//! `arpentry wikidata` and `arpentry item`.

use std::fs::File;
use std::path::PathBuf;

use anyhow::{Context, Result};
use arpentry_collection::Collection;
use arpentry_wikidata::{Dumps, Items, References};
use clap::Args;

use crate::dump::dump;

#[derive(Debug, Args)]
pub(crate) struct Build {
    /// The places collection the gazetteer is built from, as a path in a data directory:
    /// the items its entries link to are the ones a card can show.
    places: PathBuf,
    /// The items archive to write.
    archive: PathBuf,
    /// The Wikidata JSON dump, `latest-all.json.gz` from dumps.wikimedia.org, gzipped or
    /// not.
    #[arg(long)]
    wikidata: PathBuf,
    /// The Commons structured data dump, `latest-mediainfo.json.gz`, gzipped or not.
    #[arg(long)]
    commons: PathBuf,
    /// Commons' link targets, `commonswiki-latest-linktarget.sql.gz`, gzipped or not: which
    /// number names which category.
    #[arg(long)]
    link_targets: PathBuf,
    /// Commons' category links, `commonswiki-latest-categorylinks.sql.gz`, gzipped or not:
    /// the licence of a file that states none in its structured data, every logo among them.
    #[arg(long)]
    category_links: PathBuf,
    /// The languages to keep labels, descriptions and articles in, as Wikidata codes them.
    #[arg(long, value_delimiter = ',', default_value = "de,fr,it,rm,en")]
    languages: Vec<String>,
}

impl Build {
    pub(crate) fn run(self) -> Result<()> {
        let places = Collection::open(&self.places)
            .with_context(|| format!("cannot open {}", self.places.display()))?;
        let mut references = References::default();
        for entry in arpentry_gazetteer::entries(&places) {
            let ids = &entry.details.identifiers;
            references.extend(ids.wikidata);
            for numbers in [&ids.brand, &ids.operator, &ids.network, &ids.etymology] {
                references.extend(numbers.iter().copied());
            }
        }
        let dumps = Dumps {
            wikidata: dump(&self.wikidata)?,
            commons: dump(&self.commons)?,
            link_targets: dump(&self.link_targets)?,
            category_links: dump(&self.category_links)?,
        };
        let summary = arpentry_wikidata::build(&references, &self.languages, dumps, &self.archive)
            .with_context(|| format!("cannot write {}", self.archive.display()))?;
        eprintln!("wrote {}: {summary}", self.archive.display());
        Ok(())
    }
}

#[derive(Debug, Args)]
pub(crate) struct Item {
    /// An items archive, written by `arpentry wikidata`.
    archive: PathBuf,
    /// The item, as Wikidata names it: `Q72`.
    item: String,
}

impl Item {
    pub(crate) fn run(self) -> Result<()> {
        let number: u64 = self
            .item
            .strip_prefix(['Q', 'q'])
            .and_then(|number| number.parse().ok())
            .with_context(|| format!("{} is not an item: write it as Q72", self.item))?;
        let file = File::open(&self.archive)
            .with_context(|| format!("cannot open {}", self.archive.display()))?;
        let runtime = tokio::runtime::Builder::new_current_thread().build()?;
        let item = runtime.block_on(async {
            let items = Items::open(file).await?;
            items.get(number).await
        })?;
        match item {
            Some(item) => println!("{}", serde_json::to_string_pretty(&item.json())?),
            None => eprintln!("{} does not hold Q{number}", self.archive.display()),
        }
        Ok(())
    }
}
