//! The build: the items a map links to, out of the dumps, into an archive.

use std::collections::HashMap;
use std::fmt;
use std::io::BufRead;
use std::path::Path;

use crate::archive::{self, Record};
use crate::dump;
use crate::error::Result;
use crate::item::{Image, Role};
use crate::licence::Licence;
use crate::references::References;
use crate::related::Kept;
use crate::sql;

/// The dumps a build reads, decompressed. Each is read once, in this order: which files
/// matter is known only once the items are, and which pages to look up in the categories
/// only once the files' structured data has been read.
pub struct Dumps<'a> {
    /// The Wikidata JSON dump, `wikidatawiki/entities/latest-all.json`.
    pub wikidata: Box<dyn BufRead + 'a>,
    /// The Commons structured data dump, `other/wikibase/commonswiki/latest-mediainfo.json`.
    pub commons: Box<dyn BufRead + 'a>,
    /// Which number names which page on Commons, among them every category:
    /// `commonswiki/latest/commonswiki-latest-linktarget.sql`.
    pub link_targets: Box<dyn BufRead + 'a>,
    /// Which page is in which category: `commonswiki-latest-categorylinks.sql`. Read for a
    /// file whose structured data states no licence, which is every logo (see `licence`).
    pub category_links: Box<dyn BufRead + 'a>,
}

impl fmt::Debug for Dumps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dumps").finish_non_exhaustive()
    }
}

/// The namespace categories are in, as the table dumps number it.
const CATEGORY_NAMESPACE: &[u8] = b"14";

/// What a build came to: how much of what the map links to the dumps held, and how
/// large the archive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Items the map links to.
    pub referenced: usize,
    /// Of those, the ones the Wikidata dump holds. The rest were merged into another item,
    /// which the dump leaves out, or created after it.
    pub found: usize,
    /// Pictures the items name, and of those the ones Commons allows to be shown.
    pub pictures: usize,
    pub shown: usize,
    /// Of those shown, the ones whose licence came from their categories rather than their
    /// structured data: the logos, mostly.
    pub categorized: usize,
    /// Items no feature links to that say they are at one that does -- a festival held in
    /// a town -- kept as related to it, and how many places have any.
    pub related: usize,
    pub places_related: usize,
    /// Lines of either dump that held an item or a file wanted and did not read as one.
    pub unread: usize,
    pub blocks: usize,
    pub bytes: u64,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {} items, {} related to {} of them, {} of {} pictures shown ({} by their \
             categories), {} lines unread, {} blocks, {} bytes",
            self.found,
            self.referenced,
            self.related,
            self.places_related,
            self.shown,
            self.pictures,
            self.categorized,
            self.unread,
            self.blocks,
            self.bytes
        )
    }
}

/// Writes the archive of the items `references` names to `path`, in `languages`, from the
/// dumps: one pass over each, and nothing asked of any service. `languages` are Wikidata's
/// language codes, which are also Wikipedia's editions: `de`, `fr`.
pub fn build(
    references: &References,
    languages: &[String],
    dumps: Dumps<'_>,
    path: &Path,
) -> Result<Summary> {
    let Pass {
        mut records,
        files,
        found,
        related,
        places_related,
        unread,
    } = records(dumps.wikidata, references, languages)?;

    // The files any record names, and how each may be shown once the dump has said.
    let mut wanted: HashMap<String, Option<(Licence, Option<String>)>> = files
        .iter()
        .flatten()
        .map(|(_, file)| (file.clone(), None))
        .collect();
    // And the ones whose structured data states no licence, by page, for the categories.
    let mut unstated: HashMap<u64, String> = HashMap::new();
    dump::lines(dumps.commons, |line| {
        let Some(name) = dump::file_name(line) else {
            return;
        };
        let Some(slot) = wanted.get_mut(&name) else {
            return;
        };
        *slot = dump::licensed(line);
        if slot.is_none()
            && let Some(page) = dump::page_number(line)
        {
            unstated.insert(page, name);
        }
    })?;

    let by_category = categorized(dumps.link_targets, dumps.category_links, &unstated)?;
    for (name, licence) in &by_category {
        // No credit: a file that states nothing structured names nobody either, and the
        // page links its file page, which does.
        wanted.insert(name.clone(), Some((*licence, None)));
    }

    let mut pictures = 0;
    let mut shown = 0;
    let mut categorized = 0;
    for (record, files) in records.iter_mut().zip(files) {
        for (role, file) in files {
            pictures += 1;
            let Some(Some((licence, credit))) = wanted.get(&file) else {
                continue;
            };
            shown += 1;
            categorized += usize::from(by_category.contains_key(&file));
            // Appended: a record's fields may come in any order.
            Image {
                role,
                file,
                licence: *licence,
                credit: credit.clone(),
            }
            .encode(&mut record.bytes);
        }
    }

    let written = archive::write(records, path)?;
    Ok(Summary {
        referenced: references.len(),
        found,
        pictures,
        shown,
        categorized,
        related,
        places_related,
        unread,
        blocks: written.blocks,
        bytes: written.bytes,
    })
}

/// What the pass over the Wikidata dump comes to: every record without its pictures, and
/// the files they would be, by record.
struct Pass {
    records: Vec<Record>,
    files: Vec<Vec<(Role, String)>>,
    /// Of the items referenced, how many the dump holds.
    found: usize,
    /// The items kept as related to a place, and how many places they are related to.
    related: usize,
    places_related: usize,
    unread: usize,
}

/// The record of every item `references` names, with the items related to each, and the
/// records of those: one pass over the Wikidata dump.
fn records(
    wikidata: impl BufRead,
    references: &References,
    languages: &[String],
) -> std::io::Result<Pass> {
    let mut records = Vec::new();
    let mut files = Vec::new();
    let mut unread = 0;
    let relating = dump::Relating::new(languages);
    let mut kept = Kept::default();
    dump::lines(wikidata, |line| {
        let Some(item) = dump::item_number(line) else {
            return;
        };
        if !references.contains(item) {
            if relating.may(line) {
                relate(&mut kept, item, line, references, languages);
            }
            return;
        }
        let Some(found) = dump::item(line, languages) else {
            unread += 1;
            return;
        };
        let mut bytes = Vec::new();
        found.item.encode(&mut bytes);
        records.push(Record {
            item,
            shared: references.is_shared(item),
            bytes,
        });
        files.push(found.files);
    })?;
    let found = records.len();

    // Appended, as the pictures are: a record's fields may come in any order.
    let (related, candidates) = kept.finish();
    let mut places_related = 0;
    for record in &mut records {
        if let Some(related) = related.get(&record.item) {
            places_related += 1;
            for related in related {
                related.encode(&mut record.bytes);
            }
        }
    }
    let related = candidates.len();
    for (item, candidate) in candidates {
        let mut bytes = Vec::new();
        candidate.item.encode(&mut bytes);
        records.push(Record {
            item,
            shared: false,
            bytes,
        });
        files.push(candidate.files);
    }
    Ok(Pass {
        records,
        files,
        found,
        related,
        places_related,
        unread,
    })
}

/// Offers the item on `line` to the places it says it is at, if it is at any the map links
/// to and has an article in the map's languages: an item with none would give a reader a
/// name and nothing to read. A line that does not parse is not counted as unread, since
/// nothing asked for it.
fn relate(kept: &mut Kept, item: u64, line: &[u8], references: &References, languages: &[String]) {
    let Some(found) = dump::item(line, languages) else {
        return;
    };
    let relations: Vec<_> = found
        .relations
        .iter()
        .copied()
        .filter(|&(_, place)| references.contains(place))
        .collect();
    if relations.is_empty() || found.item.articles.is_empty() {
        return;
    }
    kept.offer(item, found.sitelinks, &relations, || {
        (found.item, found.files)
    });
}

/// The licence the categories of each of these pages say, by file: `pages` maps a page to
/// the file it is. A page filed under several licences takes the one [`Licence`] prefers,
/// and a page under none is not in the answer.
fn categorized(
    link_targets: impl BufRead,
    category_links: impl BufRead,
    pages: &HashMap<u64, String>,
) -> std::io::Result<HashMap<String, Licence>> {
    // The numbers of the categories that say a licence: `lt_id`, `lt_namespace`, `lt_title`.
    let mut licensing: HashMap<u64, (usize, Licence)> = HashMap::new();
    sql::rows(link_targets, |fields| {
        let [id, namespace, title] = fields else {
            return;
        };
        if *namespace != CATEGORY_NAMESPACE {
            return;
        }
        let found = sql::quoted(title).and_then(Licence::categorized);
        if let (Some(id), Some(found)) = (sql::number(id), found) {
            licensing.insert(id, found);
        }
    })?;
    // The pages filed in one: `cl_from` first and `cl_target_id` last.
    let mut best: HashMap<u64, (usize, Licence)> = HashMap::new();
    sql::rows(category_links, |fields| {
        let Some(&found) = fields
            .last()
            .and_then(|target| sql::number(target))
            .and_then(|target| licensing.get(&target))
        else {
            return;
        };
        let Some(page) = fields
            .first()
            .and_then(|from| sql::number(from))
            .filter(|page| pages.contains_key(page))
        else {
            return;
        };
        let kept = best.entry(page).or_insert(found);
        if found.0 < kept.0 {
            *kept = found;
        }
    })?;
    Ok(best
        .into_iter()
        .filter_map(|(page, (_, licence))| Some((pages.get(&page)?.clone(), licence)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Items;
    use crate::item::{Related, Relation};

    fn dumps<'a>(
        wikidata: &'a str,
        commons: &'a str,
        targets: &'a str,
        links: &'a str,
    ) -> Dumps<'a> {
        Dumps {
            wikidata: Box::new(wikidata.as_bytes()),
            commons: Box::new(commons.as_bytes()),
            link_targets: Box::new(targets.as_bytes()),
            category_links: Box::new(links.as_bytes()),
        }
    }

    #[tokio::test]
    async fn an_item_and_its_pictures_come_out_of_the_dumps() {
        let wikidata = concat!(
            "[\n",
            r#"{"type":"item","id":"Q1","labels":{"en":{"value":"Not linked"}}},"#,
            "\n",
            r#"{"type":"item","id":"Q670436","labels":{"fr":{"value":"Château de Chillon"}},"claims":{"P18":[{"mainsnak":{"datavalue":{"value":"Chillon.jpg"}},"rank":"normal"}],"P154":[{"mainsnak":{"datavalue":{"value":"Text logo.svg"}},"rank":"normal"}]}},"#,
            "\n",
            r#"{"type":"item","id":"Q4","claims":{"P154":[{"mainsnak":{"datavalue":{"value":"Unlicensed logo.svg"}},"rank":"normal"}]}},"#,
            "\n",
            // Held at Chillon, read in French: related to it.
            r#"{"type":"item","id":"Q669118","labels":{"fr":{"value":"Festival"}},"claims":{"P276":[{"mainsnak":{"datavalue":{"value":{"numeric-id":670436}}},"rank":"normal"}],"P18":[{"mainsnak":{"datavalue":{"value":"Chillon.jpg"}},"rank":"normal"}]},"sitelinks":{"frwiki":{"title":"Festival"}}},"#,
            "\n",
            // At Chillon too, but with no article in French.
            r#"{"type":"item","id":"Q7","claims":{"P276":[{"mainsnak":{"datavalue":{"value":{"numeric-id":670436}}},"rank":"normal"}]},"sitelinks":{"dewiki":{"title":"Sieben"}}},"#,
            "\n",
            // In French, at a place the map does not link to.
            r#"{"type":"item","id":"Q8","claims":{"P276":[{"mainsnak":{"datavalue":{"value":{"numeric-id":1}}},"rank":"normal"}]},"sitelinks":{"frwiki":{"title":"Huit"}}},"#,
            "\n",
            r#"{"type":"item","id":"Q2","labels":"#,
            "\n]\n",
        );
        let commons = concat!(
            "[\n",
            r#"{"type":"mediainfo","id":"M1","title":"File:Chillon.jpg","statements":{"P275":[{"mainsnak":{"datavalue":{"value":{"numeric-id":20007257}}},"rank":"normal"}]}},"#,
            "\n",
            r#"{"type":"mediainfo","id":"M2","title":"File:Text_logo.svg","statements":[]},"#,
            "\n",
            r#"{"type":"mediainfo","id":"M3","title":"File:Unlicensed_logo.svg","statements":[]}"#,
            "\n]\n",
        );
        // Category 7 is PD textlogo; 8 is not a licence, and 9 is PD textlogo's name in
        // another namespace.
        let targets = "INSERT INTO `linktarget` VALUES (7,14,'PD_textlogo'),(8,14,'Logos'),(9,2,'PD_textlogo');\n";
        let links = concat!(
            "INSERT INTO `categorylinks` VALUES (2,'T','2026-01-01 00:00:00','','file',1,8),",
            "(2,'T','2026-01-01 00:00:00','','file',1,7),(3,'U','2026-01-01 00:00:00','','file',1,9);\n",
        );
        let references: References = [670_436, 4, 2, 3].into_iter().collect();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("switzerland.items");
        let languages = vec!["fr".to_owned()];

        let summary = build(
            &references,
            &languages,
            dumps(wikidata, commons, targets, links),
            &path,
        )
        .unwrap();
        assert_eq!(summary.referenced, 4);
        // Q2's line is cut short; Q3 is not in the dump.
        assert_eq!(summary.found, 2);
        assert_eq!(summary.unread, 1);
        assert_eq!((summary.related, summary.places_related), (1, 1));
        // The photograph by its structured data, twice, the text logo by its category,
        // and the other logo by neither.
        assert_eq!(
            (summary.pictures, summary.shown, summary.categorized),
            (4, 3, 1)
        );

        let items = Items::open(std::fs::read(&path).unwrap()).await.unwrap();
        let chillon = items.get(670_436).await.unwrap().unwrap();
        assert_eq!(chillon.labels[0].text, "Château de Chillon");
        assert_eq!(
            chillon.image(Role::Image).unwrap().licence.name(),
            "CC BY 4.0"
        );
        let logo = chillon.image(Role::Logo).unwrap();
        assert_eq!(
            (logo.licence.name(), logo.credit.as_deref()),
            ("Public domain", None)
        );
        assert!(items.get(4).await.unwrap().unwrap().images.is_empty());
        assert_eq!(items.get(1).await.unwrap(), None);

        let festival_label = vec![crate::item::Localized {
            language: "fr".to_owned(),
            text: "Festival".to_owned(),
        }];
        assert_eq!(
            chillon.related,
            [Related {
                relation: Relation::Location,
                item: 669_118,
                labels: festival_label.clone(),
                descriptions: Vec::new(),
            }]
        );
        let festival = items.get(669_118).await.unwrap().unwrap();
        assert_eq!(festival.labels, festival_label);
        assert_eq!(festival.articles[0].text, "Festival");
        assert!(festival.image(Role::Image).is_some());
        assert_eq!(items.get(7).await.unwrap(), None);
        assert_eq!(items.get(8).await.unwrap(), None);
    }
}
