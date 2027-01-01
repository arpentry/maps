//! Reading the dumps: the Wikidata items, and the structured data of the Commons files.
//!
//! Both are one JSON entity per line, inside a JSON array, with the identifier in the first
//! few bytes: `{"type":"item","id":"Q31",...` and `{"type":"mediainfo","id":"M76","title":
//! "File:Bustaxi.jpg",...`. So a line is tested against what the build wants before it is
//! parsed, and only the lines that pass are -- one in thirty of the Wikidata dump for the
//! planet, one in three thousand for Switzerland. The pass costs the decompression and
//! little else.
//!
//! An item no feature links to is wanted too when it says it is at one that is -- a
//! festival held in a town -- and has an article in the map's languages. Which items those
//! are is known only from their own statements, so such a line is tested by [`Relating`]
//! for the bytes it would need to hold, a sitelink and a relation, before it is parsed.
//!
//! Only the fields a record keeps are deserialized; serde skips the rest of a line without
//! building it. Wikidata is written by PHP, which writes an empty object as an empty array
//! (`"claims":[]`), so every object here is read as either.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead};
use std::marker::PhantomData;

use memchr::memmem::{Finder, FinderRev};
use serde::Deserialize;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess};
use serde_json::Value;

use crate::item::{Date, Item, Localized, Population, Precision, Relation, Role};
use crate::licence::Licence;

/// The language Wikidata gives a label that is the same in every language: a person's
/// name, a brand's. Kept whatever languages the map asks for, as the fallback for all of
/// them.
pub(crate) const EVERY_LANGUAGE: &str = "mul";

/// How far into a line the identifier is looked for. It is the second key of every
/// entity, so it is within the first fifty bytes; the margin is for a dump that one day
/// writes a key before it.
const HEAD: usize = 512;

/// Calls `visit` with every entity line of a dump, without its trailing comma, and says how
/// many there were. The array's brackets, on lines of their own, are not entities.
pub(crate) fn lines(mut reader: impl BufRead, mut visit: impl FnMut(&[u8])) -> io::Result<u64> {
    let mut line = Vec::with_capacity(1 << 16);
    let mut count = 0;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(count);
        }
        let mut entity = line.as_slice();
        while let [rest @ .., b'\n' | b'\r' | b',' | b' '] = entity {
            entity = rest;
        }
        if entity.len() > 2 {
            count += 1;
            visit(entity);
        }
    }
}

/// The number of the Wikidata item a line holds, without parsing it: `31` for a line
/// beginning `{"type":"item","id":"Q31"`. `None` for a property or a lexeme.
pub(crate) fn item_number(line: &[u8]) -> Option<u64> {
    number_after(line, br#""id":"Q"#)
}

/// The page a Commons file's line describes, without parsing it: a file's structured data
/// is named after its page, so `M76` is page 76. The page is how the table dumps name it.
pub(crate) fn page_number(line: &[u8]) -> Option<u64> {
    number_after(line, br#""id":"M"#)
}

/// The number written after `marker` near the start of a line.
fn number_after(line: &[u8], marker: &[u8]) -> Option<u64> {
    let head = &line[..line.len().min(HEAD)];
    let at = find(head, marker)? + marker.len();
    let digits = line[at..].iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&line[at..at + digits])
        .ok()?
        .parse()
        .ok()
}

/// The name of the Commons file a line holds, without parsing the rest of it: as
/// [`file_key`] writes it, so that it compares with the names Wikidata gives.
pub(crate) fn file_name(line: &[u8]) -> Option<String> {
    let marker = br#""title":""#;
    let head = &line[..line.len().min(HEAD)];
    let open = find(head, marker).or_else(|| find(line, marker))? + marker.len() - 1;
    // The closing quote is the first one not escaped.
    let mut at = open + 1;
    loop {
        match line.get(at)? {
            b'\\' => at += 2,
            b'"' => break,
            _ => at += 1,
        }
    }
    let title: String = serde_json::from_slice(&line[open..=at]).ok()?;
    Some(file_key(&title))
}

/// A Commons file's name as both dumps can be compared by: without the `File:` namespace,
/// and with spaces where a title written as a URL has underscores.
pub(crate) fn file_key(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix("File:").unwrap_or(name).replace('_', " ")
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// What a Wikidata line comes to: its record without pictures, and the files its pictures
/// would be, which the Commons dump decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) item: Item,
    pub(crate) files: Vec<(Role, String)>,
    /// The items it says it is at, and how: each once, by the first relation that names
    /// it.
    pub(crate) relations: Vec<(Relation, u64)>,
    /// How many wikis have a page about it, in any language: how widely it is written
    /// about, which is what the items related to a place are ranked by.
    pub(crate) sitelinks: usize,
}

/// Which properties say that an item is at another, and how, as [`Claims::relations`]
/// reads them. Not a person's birth or
/// death: a famous person is written about in more languages than any festival, and would
/// crowd out of a town what happens there for who passed through it.
const RELATIONS: [(&str, Relation); 7] = [
    ("P276", Relation::Location),
    ("P131", Relation::Location),
    ("P159", Relation::Headquarters),
    ("P740", Relation::Founding),
    ("P840", Relation::Setting),
    ("P915", Relation::Filming),
    ("P1071", Relation::Creation),
];

/// Whether a line may hold an item worth relating to a place, from its bytes alone: a
/// sitelink to a Wikipedia in the map's languages, and a key of one of the [`RELATIONS`].
///
/// It may say yes to a line that holds neither as a statement -- a relation's key in a
/// qualifier, an edition's name in a title -- which parsing then sets aside. It never says
/// no to one that holds both, so it only saves parsing.
pub(crate) struct Relating {
    sitelinks: FinderRev<'static>,
    editions: Vec<Finder<'static>>,
    properties: Vec<Finder<'static>>,
}

impl Relating {
    pub(crate) fn new(languages: &[String]) -> Self {
        Self {
            sitelinks: FinderRev::new(br#""sitelinks":"#).into_owned(),
            editions: languages
                .iter()
                .map(|language| {
                    Finder::new(format!(r#""{language}wiki":"#).as_bytes()).into_owned()
                })
                .collect(),
            properties: RELATIONS
                .iter()
                .map(|(property, _)| {
                    Finder::new(format!(r#""{property}":"#).as_bytes()).into_owned()
                })
                .collect(),
        }
    }

    /// The sitelinks are the last object of a line but its revision, so the editions are
    /// looked for after them, which skips the claims that are most of a line.
    pub(crate) fn may(&self, line: &[u8]) -> bool {
        let Some(at) = self.sitelinks.rfind(line) else {
            return false;
        };
        let sitelinks = &line[at..];
        self.editions
            .iter()
            .any(|edition| edition.find(sitelinks).is_some())
            && self
                .properties
                .iter()
                .any(|property| property.find(&line[..at]).is_some())
    }
}

/// The record a Wikidata line holds, in `languages` and in [`EVERY_LANGUAGE`]. `None` for a
/// line that is not an item as the dump writes one.
pub(crate) fn item(line: &[u8], languages: &[String]) -> Option<Found> {
    let entity: Entity = serde_json::from_slice(line).ok()?;
    let in_languages = |texts: &HashMap<String, Term>| -> Vec<Localized> {
        languages
            .iter()
            .map(String::as_str)
            .chain([EVERY_LANGUAGE])
            .filter_map(|language| {
                Some(Localized {
                    language: language.to_owned(),
                    text: texts.get(language)?.value.clone(),
                })
            })
            .collect()
    };
    let articles = languages
        .iter()
        .filter_map(|language| {
            Some(Localized {
                language: language.clone(),
                text: entity
                    .sitelinks
                    .get(&format!("{language}wiki"))?
                    .title
                    .clone(),
            })
        })
        .collect();

    let claims = &entity.claims;
    let first_date = |statements: &[Statement]| best(statements).find_map(|s| date(s.value()?));
    let common_names = best(&claims.common_names)
        .filter_map(|statement| {
            let value = statement.value()?;
            let language = value.get("language")?.as_str()?;
            let text = value.get("text")?.as_str()?;
            languages.iter().any(|l| l == language).then(|| Localized {
                language: language.to_owned(),
                text: text.to_owned(),
            })
        })
        .collect();
    let files = [
        (Role::Image, &claims.image),
        (Role::Logo, &claims.logo),
        (Role::Arms, &claims.arms),
    ]
    .into_iter()
    .filter_map(|(role, statements)| {
        let name = best(statements).find_map(|s| s.value()?.as_str())?;
        Some((role, file_key(name)))
    })
    .collect();

    let mut relations: Vec<(Relation, u64)> = Vec::new();
    for ((_, relation), statements) in RELATIONS.into_iter().zip(claims.relations()) {
        for place in best(statements).filter_map(|s| s.value()?.get("numeric-id")?.as_u64()) {
            if !relations.iter().any(|&(_, kept)| kept == place) {
                relations.push((relation, place));
            }
        }
    }

    Some(Found {
        item: Item {
            labels: in_languages(&entity.labels),
            descriptions: in_languages(&entity.descriptions),
            articles,
            images: Vec::new(),
            inception: first_date(&claims.inception),
            born: first_date(&claims.born),
            died: first_date(&claims.died),
            population: population(&claims.population),
            taxon: best(&claims.taxon).find_map(|s| Some(s.value()?.as_str()?.to_owned())),
            common_names,
            related: Vec::new(),
        },
        files,
        relations,
        sitelinks: entity.sitelinks.len(),
    })
}

/// What a Commons file says about showing it: the licence, if it is one this crate knows,
/// and whom to credit. `None` for a file that is not to be shown -- no licence, or one not
/// known -- and for a line that is not a file as the dump writes one.
pub(crate) fn licensed(line: &[u8]) -> Option<(Licence, Option<String>)> {
    let file: MediaInfo = serde_json::from_slice(line).ok()?;
    let statements = &file.statements;
    let numbered = |statement: &Statement| statement.value()?.get("numeric-id")?.as_u64();
    let licence = best(&statements.licence)
        .filter_map(numbered)
        .find_map(Licence::stated)
        .or_else(|| {
            best(&statements.status)
                .filter_map(numbered)
                .find_map(Licence::status)
        })?;
    Some((licence, credit(&statements.creator)))
}

/// Whom a file credits, by name: the author's name or Wikimedia username qualifying each of
/// its creators. `None` when it names none, or names a creator only as another item, whose
/// name is in a dump this pass does not read: the page then credits the file page.
fn credit(creators: &[Statement]) -> Option<String> {
    let names = best(creators)
        .map(|creator| {
            if creator.value().is_some() {
                return None;
            }
            ["P2093", "P4174"].into_iter().find_map(|property| {
                let snak = creator.qualifiers.get(property)?.first()?;
                Some(snak.datavalue.as_ref()?.value.as_str()?.trim().to_owned())
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let names: Vec<_> = names.into_iter().filter(|name| !name.is_empty()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The statements Wikidata ranks best: the preferred ones where there are any, else the
/// normal ones. A deprecated statement is one Wikidata keeps to say it is wrong.
pub(crate) fn best(statements: &[Statement]) -> impl Iterator<Item = &Statement> {
    let preferred = statements.iter().any(|s| s.rank == Rank::Preferred);
    let wanted = if preferred {
        Rank::Preferred
    } else {
        Rank::Normal
    };
    statements.iter().filter(move |s| s.rank == wanted)
}

/// A Wikidata time, `+1291-08-01T00:00:00Z` with its precision, as a date.
fn date(value: &Value) -> Option<Date> {
    let precision = Precision::from_wikidata(value.get("precision")?.as_u64()?)?;
    let time = value.get("time")?.as_str()?;
    let (sign, rest) = time.split_at_checked(1)?;
    let mut parts = rest.split(['-', 'T']);
    let year: i64 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    Some(Date {
        year: if sign == "-" { -year } else { year },
        month: if precision >= Precision::Month {
            month
        } else {
            0
        },
        day: if precision >= Precision::Day { day } else { 0 },
        precision,
    })
}

/// The latest count among the best: a town counted every year has a statement for each.
fn population(statements: &[Statement]) -> Option<Population> {
    best(statements)
        .filter_map(|statement| {
            let amount = statement.value()?.get("amount")?.as_str()?;
            let count = amount.strip_prefix('+')?.split('.').next()?.parse().ok()?;
            let year = statement
                .qualifiers
                .get("P585")
                .and_then(|snaks| date(&snaks.first()?.datavalue.as_ref()?.value))
                .map(|date| date.year);
            Some(Population { count, year })
        })
        .max_by_key(|population| population.year)
}

/// The parts of a Wikidata line a record is made of.
#[derive(Deserialize)]
struct Entity {
    #[serde(default, deserialize_with = "object")]
    labels: HashMap<String, Term>,
    #[serde(default, deserialize_with = "object")]
    descriptions: HashMap<String, Term>,
    #[serde(default, deserialize_with = "object")]
    sitelinks: HashMap<String, Sitelink>,
    #[serde(default, deserialize_with = "object")]
    claims: Claims,
}

#[derive(Deserialize)]
pub(crate) struct Term {
    pub(crate) value: String,
}

#[derive(Deserialize)]
struct Sitelink {
    title: String,
}

/// The properties a record keeps. Every other is skipped unread.
#[derive(Default, Deserialize)]
struct Claims {
    #[serde(rename = "P18", default)]
    image: Vec<Statement>,
    #[serde(rename = "P154", default)]
    logo: Vec<Statement>,
    #[serde(rename = "P94", default)]
    arms: Vec<Statement>,
    #[serde(rename = "P571", default)]
    inception: Vec<Statement>,
    #[serde(rename = "P569", default)]
    born: Vec<Statement>,
    #[serde(rename = "P570", default)]
    died: Vec<Statement>,
    #[serde(rename = "P1082", default)]
    population: Vec<Statement>,
    #[serde(rename = "P225", default)]
    taxon: Vec<Statement>,
    #[serde(rename = "P1843", default)]
    common_names: Vec<Statement>,
    #[serde(rename = "P276", default)]
    location: Vec<Statement>,
    #[serde(rename = "P131", default)]
    located_in: Vec<Statement>,
    #[serde(rename = "P159", default)]
    headquarters: Vec<Statement>,
    #[serde(rename = "P740", default)]
    founding: Vec<Statement>,
    #[serde(rename = "P840", default)]
    setting: Vec<Statement>,
    #[serde(rename = "P915", default)]
    filming: Vec<Statement>,
    #[serde(rename = "P1071", default)]
    creation: Vec<Statement>,
}

impl Claims {
    /// The statements of each of the [`RELATIONS`], in their order.
    fn relations(&self) -> [&[Statement]; RELATIONS.len()] {
        [
            &self.location,
            &self.located_in,
            &self.headquarters,
            &self.founding,
            &self.setting,
            &self.filming,
            &self.creation,
        ]
    }
}

/// The parts of a Commons line a picture's licence and credit are made of.
#[derive(Deserialize)]
struct MediaInfo {
    #[serde(default, deserialize_with = "object")]
    statements: Statements,
}

#[derive(Default, Deserialize)]
struct Statements {
    #[serde(rename = "P275", default)]
    licence: Vec<Statement>,
    #[serde(rename = "P6216", default)]
    status: Vec<Statement>,
    #[serde(rename = "P170", default)]
    creator: Vec<Statement>,
}

#[derive(Deserialize)]
pub(crate) struct Statement {
    mainsnak: Snak,
    #[serde(default)]
    rank: Rank,
    #[serde(default, deserialize_with = "object")]
    qualifiers: HashMap<String, Vec<Snak>>,
}

impl Statement {
    /// The statement's value; `None` for one that says there is some value, or none,
    /// without saying which.
    pub(crate) fn value(&self) -> Option<&Value> {
        self.mainsnak
            .datavalue
            .as_ref()
            .map(|datavalue| &datavalue.value)
    }
}

#[derive(Deserialize)]
struct Snak {
    #[serde(default)]
    datavalue: Option<DataValue>,
}

#[derive(Deserialize)]
struct DataValue {
    value: Value,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Rank {
    Preferred,
    #[default]
    Normal,
    Deprecated,
}

/// An object, or the empty array PHP writes an empty one as.
pub(crate) fn object<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    struct Either<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de> + Default> de::Visitor<'de> for Either<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object, or an empty array for an empty one")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(de::value::MapAccessDeserializer::new(map))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<T, A::Error> {
            if seq.next_element::<IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(1, &self));
            }
            Ok(T::default())
        }
    }

    deserializer.deserialize_any(Either(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILLON: &str = r#"{"type":"item","id":"Q670436","labels":{"fr":{"language":"fr","value":"Château de Chillon"},"de":{"language":"de","value":"Schloss Chillon"},"ja":{"language":"ja","value":"x"}},"descriptions":{"en":{"language":"en","value":"castle in Veytaux, Switzerland"}},"aliases":{"fr":[{"language":"fr","value":"Chillon"}]},"claims":{"P31":[{"mainsnak":{"snaktype":"value","property":"P31","datavalue":{"value":{"entity-type":"item","numeric-id":23413,"id":"Q23413"},"type":"wikibase-entityid"}},"type":"statement","rank":"normal"}],"P18":[{"mainsnak":{"snaktype":"value","property":"P18","datavalue":{"value":"Chillon_old.jpg","type":"string"}},"type":"statement","rank":"normal"},{"mainsnak":{"snaktype":"value","property":"P18","datavalue":{"value":"Chateau de Chillon.jpg","type":"string"}},"type":"statement","rank":"preferred"}],"P571":[{"mainsnak":{"snaktype":"value","property":"P571","datavalue":{"value":{"time":"+1150-00-00T00:00:00Z","timezone":0,"before":0,"after":0,"precision":7,"calendarmodel":"http://www.wikidata.org/entity/Q1985727"},"type":"time"}},"type":"statement","rank":"normal"}],"P1082":[{"mainsnak":{"snaktype":"value","property":"P1082","datavalue":{"value":{"amount":"+900","unit":"1"},"type":"quantity"}},"type":"statement","qualifiers":{"P585":[{"snaktype":"value","property":"P585","datavalue":{"value":{"time":"+2000-00-00T00:00:00Z","timezone":0,"before":0,"after":0,"precision":9,"calendarmodel":"http://www.wikidata.org/entity/Q1985727"},"type":"time"}}]},"rank":"normal"},{"mainsnak":{"snaktype":"value","property":"P1082","datavalue":{"value":{"amount":"+950","unit":"1"},"type":"quantity"}},"type":"statement","qualifiers":{"P585":[{"snaktype":"value","property":"P585","datavalue":{"value":{"time":"+2020-00-00T00:00:00Z","timezone":0,"before":0,"after":0,"precision":9,"calendarmodel":"http://www.wikidata.org/entity/Q1985727"},"type":"time"}}]},"rank":"normal"},{"mainsnak":{"snaktype":"value","property":"P1082","datavalue":{"value":{"amount":"+5","unit":"1"},"type":"quantity"}},"type":"statement","rank":"deprecated"}]},"sitelinks":{"frwiki":{"site":"frwiki","title":"Château de Chillon","badges":[]},"jawiki":{"site":"jawiki","title":"x","badges":[]}},"lastrevid":1}"#;

    const FILE: &str = r#"{"type":"mediainfo","id":"M61106974","title":"File:Chateau de Chillon.jpg","pageid":61106974,"ns":6,"labels":[],"descriptions":[],"statements":{"P275":[{"mainsnak":{"snaktype":"value","property":"P275","datavalue":{"value":{"entity-type":"item","numeric-id":18199165,"id":"Q18199165"},"type":"wikibase-entityid"}},"type":"statement","rank":"normal"}],"P170":[{"mainsnak":{"snaktype":"somevalue","property":"P170"},"type":"statement","qualifiers":{"P2093":[{"snaktype":"value","property":"P2093","datavalue":{"value":"Jane Doe","type":"string"}}],"P4174":[{"snaktype":"value","property":"P4174","datavalue":{"value":"JaneD","type":"string"}}]},"rank":"normal"}]},"lastrevid":2}"#;

    fn languages() -> Vec<String> {
        ["de", "fr", "it", "rm", "en"].map(str::to_owned).to_vec()
    }

    #[test]
    fn a_dump_is_its_lines_without_the_brackets() {
        let dump = format!("[\n{CHILLON},\n{FILE}\n]\n");
        let mut seen = Vec::new();
        let count = lines(dump.as_bytes(), |line| seen.push(line.to_vec())).unwrap();
        assert_eq!(count, 2);
        assert_eq!(seen[0], CHILLON.as_bytes());
        assert_eq!(seen[1], FILE.as_bytes());
    }

    #[test]
    fn a_line_is_named_before_it_is_parsed() {
        assert_eq!(item_number(CHILLON.as_bytes()), Some(670_436));
        assert_eq!(item_number(br#"{"type":"property","id":"P31"}"#), None);
        assert_eq!(page_number(FILE.as_bytes()), Some(61_106_974));
        assert_eq!(page_number(CHILLON.as_bytes()), None);
        assert_eq!(
            file_name(FILE.as_bytes()).as_deref(),
            Some("Chateau de Chillon.jpg")
        );
        let escaped = concat!(
            r#"{"type":"mediainfo","id":"M1","title":"File:Caf"#,
            "\\",
            r#"u00e9 \"Z\".jpg"}"#
        );
        assert_eq!(
            file_name(escaped.as_bytes()).as_deref(),
            Some("Café \"Z\".jpg")
        );
    }

    #[test]
    fn an_item_keeps_what_the_card_shows_in_the_map_languages() {
        let found = item(CHILLON.as_bytes(), &languages()).unwrap();
        let item = found.item;
        let labels: Vec<_> = item.labels.iter().map(|l| l.language.as_str()).collect();
        // The map's order, and nothing in Japanese.
        assert_eq!(labels, ["de", "fr"]);
        assert_eq!(item.labels[1].text, "Château de Chillon");
        assert_eq!(item.articles[0].text, "Château de Chillon");
        assert_eq!(item.inception.unwrap().precision, Precision::Century);
        assert_eq!(item.inception.unwrap().year, 1150);
        // The latest count, and never the deprecated one.
        assert_eq!(
            item.population,
            Some(Population {
                count: 950,
                year: Some(2020)
            })
        );
        // The preferred picture over the normal one, its name as Commons titles it.
        assert_eq!(
            found.files,
            [(Role::Image, "Chateau de Chillon.jpg".to_owned())]
        );
    }

    const FESTIVAL: &str = r#"{"type":"item","id":"Q669118","labels":{"en":{"language":"en","value":"Montreux Jazz Festival"}},"claims":{"P17":[{"mainsnak":{"datavalue":{"value":{"numeric-id":39}}},"rank":"normal"}],"P276":[{"mainsnak":{"datavalue":{"value":{"numeric-id":69354}}},"rank":"normal"}],"P131":[{"mainsnak":{"datavalue":{"value":{"numeric-id":69354}}},"rank":"normal"},{"mainsnak":{"datavalue":{"value":{"numeric-id":12771}}},"rank":"normal"}],"P159":[{"mainsnak":{"datavalue":{"value":{"numeric-id":1}}},"rank":"deprecated"}]},"sitelinks":{"enwiki":{"site":"enwiki","title":"Montreux Jazz Festival","badges":[]},"jawiki":{"site":"jawiki","title":"x","badges":[]}},"lastrevid":3}"#;

    #[test]
    fn an_item_says_where_it_is_once_a_place() {
        let found = item(FESTIVAL.as_bytes(), &languages()).unwrap();
        // Montreux once, by the first relation naming it; never the deprecated seat.
        assert_eq!(
            found.relations,
            [(Relation::Location, 69_354), (Relation::Location, 12_771)]
        );
        assert_eq!(found.sitelinks, 2);
        assert!(
            item(CHILLON.as_bytes(), &languages())
                .unwrap()
                .relations
                .is_empty()
        );
    }

    #[test]
    fn a_line_is_parsed_for_its_relations_only_when_its_bytes_may_hold_one() {
        let relating = Relating::new(&languages());
        assert!(relating.may(FESTIVAL.as_bytes()));
        // A relation, and an article only in Japanese.
        let japanese = FESTIVAL.replace("enwiki", "kowiki");
        assert!(!relating.may(japanese.as_bytes()));
        // An article in French, and no relation.
        assert!(!relating.may(CHILLON.as_bytes()));
        assert!(!relating.may(br#"{"type":"item","id":"Q1","claims":{"P276":[]}}"#));
        // Every relation's key is looked for.
        for (property, _) in RELATIONS {
            let line = format!(r#"{{"claims":{{"{property}":[]}},"sitelinks":{{"dewiki":{{}}}}}}"#);
            assert!(relating.may(line.as_bytes()), "{property}");
        }
    }

    #[test]
    fn an_empty_object_written_as_an_array_is_empty() {
        let line = br#"{"type":"item","id":"Q1","labels":[],"descriptions":[],"claims":[],"sitelinks":[]}"#;
        let found = item(line, &languages()).unwrap();
        assert!(found.item.is_empty());
        assert!(found.files.is_empty());
        assert!(item(b"{not json", &languages()).is_none());
    }

    #[test]
    fn a_file_is_shown_under_a_licence_known_with_its_author_named() {
        let (licence, credit) = licensed(FILE.as_bytes()).unwrap();
        assert_eq!(licence.name(), "CC BY-SA 4.0");
        assert_eq!(credit.as_deref(), Some("Jane Doe"));

        let unlicensed = r#"{"type":"mediainfo","id":"M1","title":"File:a.jpg","statements":[]}"#;
        assert!(licensed(unlicensed.as_bytes()).is_none());

        // In the public domain, by its status; its creator named only as an item.
        let public = r#"{"type":"mediainfo","id":"M2","title":"File:b.jpg","statements":{"P6216":[{"mainsnak":{"snaktype":"value","datavalue":{"value":{"numeric-id":19652}}},"rank":"normal"}],"P170":[{"mainsnak":{"snaktype":"value","datavalue":{"value":{"numeric-id":5598}}},"rank":"normal"}]}}"#;
        let (licence, credit) = licensed(public.as_bytes()).unwrap();
        assert_eq!(licence.name(), "Public domain");
        assert_eq!(credit, None);
    }

    #[test]
    fn a_date_is_as_precise_as_wikidata_knows_it() {
        let value =
            |time: &str, precision: u64| serde_json::json!({"time": time, "precision": precision});
        let caesar = date(&value("-0044-03-15T00:00:00Z", 11)).unwrap();
        assert_eq!((caesar.year, caesar.month, caesar.day), (-44, 3, 15));
        let year = date(&value("+1291-08-01T00:00:00Z", 9)).unwrap();
        assert_eq!((year.year, year.month, year.day), (1291, 0, 0));
        // A millennium is no date a card shows.
        assert!(date(&value("+2000-00-00T00:00:00Z", 6)).is_none());
        // An hour is a day.
        assert_eq!(
            date(&value("+2000-01-01T00:00:00Z", 12)).unwrap().precision,
            Precision::Day
        );
    }
}
