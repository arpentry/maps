//! What a record holds: what the card shows of an item, and nothing it does not.

use serde_json::{Map, Value, json};

use crate::codec::{byte, put_signed, put_text, put_varint, signed, take_text, varint};
use crate::licence::Licence;

/// A Wikidata item as the card shows it: what it is called and how it is described in the
/// map's languages, where Wikipedia has an article about it, a picture, and the few facts
/// whose value is a literal.
///
/// Typed rather than kept as Wikidata's JSON, so that the build settles once what a value
/// means: a date is a date with its precision, a picture is a file with a licence the page
/// can credit. A fact whose value is another item -- what it is an instance of, who built
/// it -- is not here: it would need that item's label, and the feature's own tags and the
/// description already say it (`docs/wikidata.md` §3). Every field may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub labels: Vec<Localized>,
    pub descriptions: Vec<Localized>,
    /// The title of its Wikipedia article, by the edition's language.
    pub articles: Vec<Localized>,
    /// At most one picture of each [`Role`].
    pub images: Vec<Image>,
    /// When it came to be: a castle's building, a company's founding (P571).
    pub inception: Option<Date>,
    /// When a person was born and died (P569, P570): whom a street is named after.
    pub born: Option<Date>,
    pub died: Option<Date>,
    pub population: Option<Population>,
    /// A species' scientific name (P225).
    pub taxon: Option<String>,
    /// What a species is called in a language (P1843).
    pub common_names: Vec<Localized>,
    /// The items that say they are here -- a festival held in a town, a company
    /// headquartered in it, a novel set in it -- and that no feature of the map links to:
    /// what OpenStreetMap does not map but Wikidata places here. The most widely written
    /// about first, as the build ranks them (`docs/wikidata.md` §12).
    pub related: Vec<Related>,
}

/// Text in a language, as Wikidata codes it: `de`, `fr`, `mul`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Localized {
    pub language: String,
    pub text: String,
}

/// A picture on Wikimedia Commons, with what showing it requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub role: Role,
    /// The file's name on Commons, without its namespace: `Chillon castle.jpg`.
    pub file: String,
    pub licence: Licence,
    /// Whom to credit, as the file names them, when it does by name rather than by
    /// another item: the page credits the file page alone when this is absent.
    pub credit: Option<String>,
}

/// What a picture is of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Role {
    /// A picture of the thing (P18).
    Image = 0,
    /// A brand's or an operator's logo (P154).
    Logo = 1,
    /// A municipality's coat of arms (P94).
    Arms = 2,
}

/// An item that says it is here, and how, with what it is called and how it is described
/// in the map's languages: enough to list it, and to choose whether to read its
/// article, without reading its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    pub relation: Relation,
    pub item: u64,
    pub labels: Vec<Localized>,
    pub descriptions: Vec<Localized>,
}

/// How an item says it is at a place, as the statement whose value is the place names it.
/// The other way round from every other field of a record: the statement is the related
/// item's, and its value is the item the record is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Relation {
    /// Held or kept there (P276), or within it as an administrative area (P131): a
    /// festival, a championship, a building.
    Location = 0,
    /// An organisation's seat (P159).
    Headquarters = 1,
    /// Where an organisation or a band was formed (P740).
    Founding = 2,
    /// Where a story takes place (P840).
    Setting = 3,
    /// Where a film was shot (P915).
    Filming = 4,
    /// Where a work was made (P1071).
    Creation = 5,
}

impl Relation {
    const ALL: [Self; 6] = [
        Self::Location,
        Self::Headquarters,
        Self::Founding,
        Self::Setting,
        Self::Filming,
        Self::Creation,
    ];

    /// What the relation is called in an answer.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Location => "location",
            Self::Headquarters => "headquarters",
            Self::Founding => "founding",
            Self::Setting => "setting",
            Self::Filming => "filming",
            Self::Creation => "creation",
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|relation| *relation as u8 == byte)
    }
}

/// A point in time as precisely as Wikidata knows it. The fields finer than the precision
/// are zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    /// Negative before the common era, as Wikidata writes it.
    pub year: i64,
    pub month: u8,
    pub day: u8,
    pub precision: Precision,
}

/// How precisely a date is known, as Wikidata numbers it. Coarser than a century is not
/// kept: "the second millennium" says nothing a card would show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Precision {
    Century = 7,
    Decade = 8,
    Year = 9,
    Month = 10,
    Day = 11,
}

/// How many people live there, and when they were counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Population {
    pub count: u64,
    pub year: Option<i64>,
}

impl Role {
    const ALL: [Self; 3] = [Self::Image, Self::Logo, Self::Arms];

    /// What the role is called in a URL and an answer.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Logo => "logo",
            Self::Arms => "arms",
        }
    }

    /// The role a URL names.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }
}

impl Precision {
    const ALL: [Self; 5] = [
        Self::Century,
        Self::Decade,
        Self::Year,
        Self::Month,
        Self::Day,
    ];

    /// The precision Wikidata numbers so; anything finer than a day is a day, anything
    /// coarser than a century is nothing.
    pub(crate) fn from_wikidata(number: u64) -> Option<Self> {
        let number = u8::try_from(number.min(Self::Day as u64)).ok()?;
        Self::ALL
            .into_iter()
            .find(|precision| *precision as u8 == number)
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Century => "century",
            Self::Decade => "decade",
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
        }
    }
}

/// The field a stored value is, as the byte before it.
///
/// Every value is written as this byte, its length, then the value, and a field holding
/// several values is written once per value. A reader skips a field it does not know by its
/// length, so a later version can add one without an older reader failing on it, and a
/// value this version cannot read costs that value rather than the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Field {
    Label = 1,
    Description = 2,
    Article = 3,
    Image = 4,
    Inception = 5,
    Born = 6,
    Died = 7,
    Population = 8,
    Taxon = 9,
    CommonName = 10,
    Related = 11,
}

impl Field {
    const ALL: [Self; 11] = [
        Self::Label,
        Self::Description,
        Self::Article,
        Self::Image,
        Self::Inception,
        Self::Born,
        Self::Died,
        Self::Population,
        Self::Taxon,
        Self::CommonName,
        Self::Related,
    ];

    fn from_byte(byte: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|field| *field as u8 == byte)
    }
}

/// Writes one field: its byte, its length, its value.
fn put_field(out: &mut Vec<u8>, field: Field, write: impl FnOnce(&mut Vec<u8>)) {
    let mut value = Vec::new();
    write(&mut value);
    out.push(field as u8);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(&value);
}

fn put_localized(out: &mut Vec<u8>, localized: &Localized) {
    put_text(out, &localized.language);
    put_text(out, &localized.text);
}

fn take_localized(bytes: &mut &[u8]) -> Option<Localized> {
    Some(Localized {
        language: take_text(bytes)?.to_owned(),
        text: take_text(bytes)?.to_owned(),
    })
}

fn put_date(out: &mut Vec<u8>, date: Date) {
    put_signed(out, date.year);
    out.extend_from_slice(&[date.precision as u8, date.month, date.day]);
}

fn take_date(bytes: &mut &[u8]) -> Option<Date> {
    Some(Date {
        year: signed(bytes)?,
        precision: Precision::from_wikidata(u64::from(byte(bytes)?))?,
        month: byte(bytes)?,
        day: byte(bytes)?,
    })
}

impl Image {
    /// Writes this picture as a field of a record. Apart from [`Item::encode`] because the
    /// build learns an item's pictures only after it has written the rest of its record:
    /// their licences are in the second dump.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        put_field(out, Field::Image, |out| {
            out.push(self.role as u8);
            put_text(out, &self.file);
            put_varint(out, self.licence.item());
            put_text(out, self.credit.as_deref().unwrap_or_default());
        });
    }

    /// A picture whose role or licence this version does not know is not read, as it
    /// would not be shown.
    fn decode(bytes: &mut &[u8]) -> Option<Self> {
        let role = byte(bytes)?;
        let role = Role::ALL.into_iter().find(|known| *known as u8 == role)?;
        let file = take_text(bytes)?.to_owned();
        let licence = Licence::of(varint(bytes)?)?;
        let credit = take_text(bytes)?;
        Some(Self {
            role,
            file,
            licence,
            credit: (!credit.is_empty()).then(|| credit.to_owned()),
        })
    }
}

impl Related {
    /// Writes this as a field of a record. Apart from [`Item::encode`] because the build
    /// learns what is related to an item only once the whole dump has been read: the
    /// statement is the other item's, which may come after it.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        put_field(out, Field::Related, |out| {
            out.push(self.relation as u8);
            put_varint(out, self.item);
            for texts in [&self.labels, &self.descriptions] {
                put_varint(out, texts.len() as u64);
                for text in texts {
                    put_localized(out, text);
                }
            }
        });
    }

    /// A relation this version does not know is not read, as it could not be said.
    fn decode(bytes: &mut &[u8]) -> Option<Self> {
        let relation = Relation::from_byte(byte(bytes)?)?;
        let item = varint(bytes)?;
        let mut texts = || -> Option<Vec<Localized>> {
            let count = varint(bytes)?;
            (0..count).map(|_| take_localized(bytes)).collect()
        };
        Some(Self {
            relation,
            item,
            labels: texts()?,
            descriptions: texts()?,
        })
    }
}

impl Item {
    /// Whether there is nothing to show, which an item with no label in the map's
    /// languages and no picture comes to.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        for (field, texts) in [
            (Field::Label, &self.labels),
            (Field::Description, &self.descriptions),
            (Field::Article, &self.articles),
            (Field::CommonName, &self.common_names),
        ] {
            for text in texts {
                put_field(out, field, |out| put_localized(out, text));
            }
        }
        for image in &self.images {
            image.encode(out);
        }
        for (field, date) in [
            (Field::Inception, self.inception),
            (Field::Born, self.born),
            (Field::Died, self.died),
        ] {
            if let Some(date) = date {
                put_field(out, field, |out| put_date(out, date));
            }
        }
        if let Some(population) = self.population {
            put_field(out, Field::Population, |out| {
                put_varint(out, population.count);
                // The year with one added, so that none is a zero.
                match population.year {
                    Some(year) => {
                        out.push(1);
                        put_signed(out, year);
                    }
                    None => out.push(0),
                }
            });
        }
        if let Some(taxon) = &self.taxon {
            put_field(out, Field::Taxon, |out| put_text(out, taxon));
        }
        for related in &self.related {
            related.encode(out);
        }
    }

    /// The record these bytes hold. Bytes that end inside a field end the record there:
    /// what was read before is kept.
    pub(crate) fn decode(mut bytes: &[u8]) -> Self {
        let mut item = Self::default();
        while let Some(field) = byte(&mut bytes) {
            let Some(length) = varint(&mut bytes).and_then(|n| usize::try_from(n).ok()) else {
                break;
            };
            let Some((mut value, rest)) = bytes.split_at_checked(length) else {
                break;
            };
            bytes = rest;
            let value = &mut value;
            // A field this version does not know, or a value it cannot read, is skipped.
            match Field::from_byte(field) {
                Some(Field::Label) => item.labels.extend(take_localized(value)),
                Some(Field::Description) => item.descriptions.extend(take_localized(value)),
                Some(Field::Article) => item.articles.extend(take_localized(value)),
                Some(Field::CommonName) => item.common_names.extend(take_localized(value)),
                Some(Field::Image) => item.images.extend(Image::decode(value)),
                Some(Field::Inception) => item.inception = take_date(value),
                Some(Field::Born) => item.born = take_date(value),
                Some(Field::Died) => item.died = take_date(value),
                Some(Field::Population) => {
                    item.population = varint(value).and_then(|count| {
                        let year = match byte(value)? {
                            0 => None,
                            _ => Some(signed(value)?),
                        };
                        Some(Population { count, year })
                    });
                }
                Some(Field::Taxon) => item.taxon = take_text(value).map(str::to_owned),
                Some(Field::Related) => item.related.extend(Related::decode(value)),
                None => {}
            }
        }
        item
    }

    /// The record as a page reads it: an object holding only what the item has, so that
    /// a page tests for a key rather than for a null. Texts are objects by language, which
    /// is what a page picks the reader's from.
    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = Map::new();
        let by_language = |texts: &[Localized]| {
            texts
                .iter()
                .map(|text| (text.language.clone(), json!(text.text)))
                .collect::<Map<_, _>>()
        };
        for (key, texts) in [
            ("labels", &self.labels),
            ("descriptions", &self.descriptions),
            ("articles", &self.articles),
            ("commonNames", &self.common_names),
        ] {
            if !texts.is_empty() {
                out.insert(key.to_owned(), Value::Object(by_language(texts)));
            }
        }
        if !self.images.is_empty() {
            let images = self.images.iter().map(|image| {
                json!({
                    "role": image.role.name(),
                    "file": image.file,
                    "licence": { "name": image.licence.name(), "url": image.licence.url() },
                    "credit": image.credit,
                })
            });
            out.insert("images".to_owned(), images.collect());
        }
        let date = |date: Date| {
            json!({
                "year": date.year,
                "month": (date.precision >= Precision::Month).then_some(date.month),
                "day": (date.precision >= Precision::Day).then_some(date.day),
                "precision": date.precision.name(),
            })
        };
        for (key, value) in [
            ("inception", self.inception),
            ("born", self.born),
            ("died", self.died),
        ] {
            if let Some(value) = value {
                out.insert(key.to_owned(), date(value));
            }
        }
        if let Some(population) = self.population {
            out.insert(
                "population".to_owned(),
                json!({ "count": population.count, "year": population.year }),
            );
        }
        if let Some(taxon) = &self.taxon {
            out.insert("taxon".to_owned(), json!(taxon));
        }
        if !self.related.is_empty() {
            let related = self.related.iter().map(|related| {
                json!({
                    "item": format!("Q{}", related.item),
                    "relation": related.relation.name(),
                    "labels": by_language(&related.labels),
                    "descriptions": by_language(&related.descriptions),
                })
            });
            out.insert("related".to_owned(), related.collect());
        }
        Value::Object(out)
    }

    /// The picture of this role, if the item has one.
    #[must_use]
    pub fn image(&self, role: Role) -> Option<&Image> {
        self.images.iter().find(|image| image.role == role)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn chillon() -> Item {
        let text = |language: &str, text: &str| Localized {
            language: language.to_owned(),
            text: text.to_owned(),
        };
        Item {
            labels: vec![
                text("fr", "Château de Chillon"),
                text("de", "Schloss Chillon"),
            ],
            descriptions: vec![text("en", "castle in Veytaux, Switzerland")],
            articles: vec![text("fr", "Château de Chillon")],
            images: vec![Image {
                role: Role::Image,
                file: "Chillon castle.jpg".to_owned(),
                licence: Licence::stated(18_199_165).unwrap(),
                credit: Some("Jane Doe".to_owned()),
            }],
            inception: Some(Date {
                year: 1150,
                month: 0,
                day: 0,
                precision: Precision::Century,
            }),
            born: None,
            died: Some(Date {
                year: -44,
                month: 3,
                day: 15,
                precision: Precision::Day,
            }),
            population: Some(Population {
                count: 140_202,
                year: Some(2023),
            }),
            taxon: Some("Tilia platyphyllos".to_owned()),
            common_names: vec![text("en", "large-leaved lime")],
            related: vec![Related {
                relation: Relation::Location,
                item: 669_118,
                labels: vec![text("en", "Montreux Jazz Festival")],
                descriptions: vec![text("en", "annual music festival in Switzerland")],
            }],
        }
    }

    #[test]
    fn a_record_survives_its_bytes() {
        let item = chillon();
        let mut bytes = Vec::new();
        item.encode(&mut bytes);
        assert_eq!(Item::decode(&bytes), item);
        assert!(Item::decode(&[]).is_empty());
    }

    #[test]
    fn a_field_this_version_does_not_know_is_skipped() {
        let mut bytes = vec![200, 3, 1, 2, 3];
        chillon().encode(&mut bytes);
        assert_eq!(Item::decode(&bytes), chillon());
    }

    #[test]
    fn a_picture_under_a_licence_this_version_does_not_know_is_not_read() {
        let mut bytes = Vec::new();
        put_field(&mut bytes, Field::Image, |out| {
            out.push(Role::Image as u8);
            put_text(out, "a.jpg");
            put_varint(out, 1);
            put_text(out, "");
        });
        assert!(Item::decode(&bytes).images.is_empty());
    }

    #[test]
    fn a_record_cut_short_keeps_what_came_before() {
        let mut bytes = Vec::new();
        chillon().encode(&mut bytes);
        let cut = Item::decode(&bytes[..bytes.len() - 2]);
        assert_eq!(cut.labels, chillon().labels);
    }

    #[test]
    fn a_page_reads_only_what_there_is() {
        let json = chillon().json();
        assert_eq!(json["labels"]["de"], "Schloss Chillon");
        assert_eq!(json["images"][0]["licence"]["name"], "CC BY-SA 4.0");
        assert_eq!(json["inception"]["precision"], "century");
        assert!(json["inception"]["month"].is_null());
        assert_eq!(json["died"]["day"], 15);
        assert!(json.get("born").is_none());
        assert_eq!(json["related"][0]["item"], "Q669118");
        assert_eq!(json["related"][0]["relation"], "location");
        assert_eq!(json["related"][0]["labels"]["en"], "Montreux Jazz Festival");
        assert_eq!(Item::default().json(), json!({}));
    }
}
