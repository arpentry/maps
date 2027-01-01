//! What a reader reads about an entry once they have chosen it.

use crate::codec::{byte, put_signed, put_text, put_varint, signed, take_text, varint};
use crate::hours::{Hours, Schedule};

/// What a reader reads about an entry once they have chosen it: what it is, where to find
/// it, when it opens, how to reach it, and where else it is described.
///
/// Typed rather than kept as the source's tags, so that whoever builds the entries settles
/// once what a value means and nobody downstream meets one that does not parse: a website
/// here is a link, hours are a schedule a page can evaluate, a Wikidata item is a number.
/// A value the builder could not read is absent, not wrong. Every field is optional, as
/// the source is.
///
/// Carried and never searched: no detail keys the entry, and none is ranked by. Every one
/// is stored in the shard the entry is read from, so a query's first read grows with them,
/// and which are worth their bytes is the builder's call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub category: Option<Category>,
    pub address: Option<Address>,
    pub hours: Option<Hours>,
    /// Telephone numbers as written, the main one first.
    pub phones: Vec<String>,
    /// A web address, with its scheme: `https://example.ch`.
    pub website: Option<String>,
    pub email: Option<String>,
    /// The brand it trades under: `Coop`, `Migros`.
    pub brand: Option<String>,
    /// Whoever runs it: `SBB CFF FFS`, `Stadt Zürich`.
    pub operator: Option<String>,
    pub wheelchair: Option<Access>,
    /// Height above sea level in metres, rounded: a summit's height, a pass's.
    pub elevation: Option<i32>,
    /// Its menu, a page or a file, as a link with its scheme: `https://dieci.ch/carte`.
    pub menu: Option<String>,
    /// Whether it takes reservations, and how much it wants them.
    pub reservation: Option<Reservation>,
    /// Whether it has seats outside: a terrace, a garden.
    pub outdoor_seating: Option<bool>,
    pub identifiers: Identifiers,
}

/// What an entry is, as the source classes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    /// The class: `amenity`, `shop`, `tourism`.
    pub key: String,
    /// What it is within the class, the most telling first: `restaurant`, `bakery`.
    pub values: Vec<String>,
    /// What sort of one it is, where the source says: a restaurant's cuisine, a pitch's
    /// sport, a church's religion.
    pub specialties: Vec<String>,
}

/// Where an entry is, as a letter would be addressed to it. Any part may be missing, but
/// not all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Address {
    pub street: Option<String>,
    pub housenumber: Option<String>,
    pub postcode: Option<String>,
    pub city: Option<String>,
}

/// Whether a wheelchair gets in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Access {
    Yes = 0,
    Limited = 1,
    No = 2,
}

/// Whether a place takes reservations, as OpenStreetMap's `reservation` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reservation {
    Yes = 0,
    Recommended = 1,
    Required = 2,
    No = 3,
}

/// Where else the entry is described: the identifiers other datasets know it by.
///
/// Stored as each dataset's own key rather than as a link, since a link is one use of an
/// identifier and a page builds it: a Wikidata item is a number, a Wikipedia article a
/// language and a title.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identifiers {
    /// The Wikidata item the entry is, as its number: `72` for `Q72`.
    pub wikidata: Option<u64>,
    /// The Wikipedia article about it.
    pub wikipedia: Option<Article>,
    /// Its page on Wikimedia Commons, with the namespace: `Category:Matterhorn`.
    pub commons: Option<String>,
    /// The Wikidata items of the brands it trades under: one, nearly always.
    pub brand: Vec<u64>,
    /// The Wikidata items of whoever runs it.
    pub operator: Vec<u64>,
    /// The Wikidata items of the networks it belongs to: a stop's transit network, a
    /// trail's route system.
    pub network: Vec<u64>,
    /// The Wikidata items of whom or what its name comes from: a street's namesake.
    pub etymology: Vec<u64>,
    /// The UIC code of a station or a stop, which is how timetables name it:
    /// `8503000` is Zürich HB.
    pub uic: Option<u64>,
}

/// A Wikipedia article: `de:Matterhorn`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    /// The edition's language code: `de`, `fr`, `gsw`.
    pub language: String,
    pub title: String,
}

impl Reservation {
    const ALL: [Self; 4] = [Self::Yes, Self::Recommended, Self::Required, Self::No];

    /// What the reservation is called in an answer: a wire format, like
    /// [`Kind::name`](crate::Kind::name).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Recommended => "recommended",
            Self::Required => "required",
            Self::No => "no",
        }
    }
}

impl Access {
    const ALL: [Self; 3] = [Self::Yes, Self::Limited, Self::No];

    /// What the access is called in an answer: a wire format, like
    /// [`Kind::name`](crate::Kind::name).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Limited => "limited",
            Self::No => "no",
        }
    }
}

/// The field a stored detail is, as the byte before it.
///
/// Every detail is written as this byte, its length, then its value, and only when
/// present. A reader skips a field it does not know by its length, so a later version can
/// add one without an older reader failing on it; and a value this version cannot read is
/// skipped the same way, so one bad field costs that field rather than the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Field {
    Category = 1,
    Address = 2,
    Schedule = 3,
    Text = 4,
    Phones = 5,
    Website = 6,
    Email = 7,
    Brand = 8,
    Operator = 9,
    Wheelchair = 10,
    Elevation = 11,
    Wikidata = 12,
    Wikipedia = 13,
    Commons = 14,
    BrandWikidata = 15,
    OperatorWikidata = 16,
    Uic = 17,
    NetworkWikidata = 18,
    EtymologyWikidata = 19,
    Menu = 20,
    Reservation = 21,
    OutdoorSeating = 22,
}

impl Field {
    const ALL: [Self; 22] = [
        Self::Category,
        Self::Address,
        Self::Schedule,
        Self::Text,
        Self::Phones,
        Self::Website,
        Self::Email,
        Self::Brand,
        Self::Operator,
        Self::Wheelchair,
        Self::Elevation,
        Self::Wikidata,
        Self::Wikipedia,
        Self::Commons,
        Self::BrandWikidata,
        Self::OperatorWikidata,
        Self::Uic,
        Self::NetworkWikidata,
        Self::EtymologyWikidata,
        Self::Menu,
        Self::Reservation,
        Self::OutdoorSeating,
    ];

    fn from_byte(byte: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|field| *field as u8 == byte)
    }
}

impl Details {
    /// Whether there is nothing to read, which is what most streets and hamlets have.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        let mut value = Vec::new();
        let mut field = |field: Field, write: &dyn Fn(&mut Vec<u8>)| {
            value.clear();
            write(&mut value);
            out.push(field as u8);
            put_varint(out, value.len() as u64);
            out.extend_from_slice(&value);
        };
        let texts = |out: &mut Vec<u8>, texts: &[String]| {
            put_varint(out, texts.len() as u64);
            for text in texts {
                put_text(out, text);
            }
        };

        if let Some(category) = &self.category {
            field(Field::Category, &|out| {
                put_text(out, &category.key);
                texts(out, &category.values);
                texts(out, &category.specialties);
            });
        }
        if let Some(address) = &self.address {
            field(Field::Address, &|out| {
                for part in [
                    &address.street,
                    &address.housenumber,
                    &address.postcode,
                    &address.city,
                ] {
                    put_text(out, part.as_deref().unwrap_or(""));
                }
            });
        }
        match &self.hours {
            Some(Hours::Schedule(schedule)) => field(Field::Schedule, &|out| schedule.encode(out)),
            Some(Hours::Text(text)) => field(Field::Text, &|out| put_text(out, text)),
            None => {}
        }
        if !self.phones.is_empty() {
            field(Field::Phones, &|out| texts(out, &self.phones));
        }
        for (key, text) in [
            (Field::Website, &self.website),
            (Field::Email, &self.email),
            (Field::Brand, &self.brand),
            (Field::Operator, &self.operator),
            (Field::Commons, &self.identifiers.commons),
            (Field::Menu, &self.menu),
        ] {
            if let Some(text) = text {
                field(key, &|out| put_text(out, text));
            }
        }
        if let Some(access) = self.wheelchair {
            field(Field::Wheelchair, &|out| out.push(access as u8));
        }
        if let Some(reservation) = self.reservation {
            field(Field::Reservation, &|out| out.push(reservation as u8));
        }
        if let Some(outside) = self.outdoor_seating {
            field(Field::OutdoorSeating, &|out| out.push(u8::from(outside)));
        }
        if let Some(elevation) = self.elevation {
            field(Field::Elevation, &|out| {
                put_signed(out, i64::from(elevation));
            });
        }
        let ids = &self.identifiers;
        for (key, numbers) in [
            (Field::Wikidata, ids.wikidata.as_slice()),
            (Field::BrandWikidata, &ids.brand),
            (Field::OperatorWikidata, &ids.operator),
            (Field::NetworkWikidata, &ids.network),
            (Field::EtymologyWikidata, &ids.etymology),
            (Field::Uic, ids.uic.as_slice()),
        ] {
            // A field per value: a reader of the version before, which kept one, keeps the
            // last and reads on.
            for &number in numbers {
                field(key, &|out| put_varint(out, number));
            }
        }
        if let Some(article) = &self.identifiers.wikipedia {
            field(Field::Wikipedia, &|out| {
                put_text(out, &article.language);
                put_text(out, &article.title);
            });
        }
    }

    /// The details `encode` wrote, from a record's end: every field this version knows
    /// and can read.
    pub(crate) fn decode(mut bytes: &[u8]) -> Self {
        let mut details = Self::default();
        while let Some(key) = byte(&mut bytes) {
            let Some(length) = varint(&mut bytes).and_then(|length| usize::try_from(length).ok())
            else {
                break;
            };
            let Some((mut value, rest)) = bytes.split_at_checked(length) else {
                break;
            };
            bytes = rest;
            if let Some(field) = Field::from_byte(key) {
                // A value that does not read is left out, as an unknown field is.
                let _ = details.read(field, &mut value);
            }
        }
        details
    }

    fn read(&mut self, field: Field, value: &mut &[u8]) -> Option<()> {
        let text = |value: &mut &[u8]| take_text(value).map(str::to_owned);
        let part = |value: &mut &[u8]| -> Option<Option<String>> {
            let part = take_text(value)?;
            Some((!part.is_empty()).then(|| part.to_owned()))
        };
        let texts = |value: &mut &[u8]| -> Option<Vec<String>> {
            (0..varint(value)?).map(|_| text(value)).collect()
        };
        match field {
            Field::Category => {
                self.category = Some(Category {
                    key: text(value)?,
                    values: texts(value)?,
                    specialties: texts(value)?,
                });
            }
            Field::Address => {
                self.address = Some(Address {
                    street: part(value)?,
                    housenumber: part(value)?,
                    postcode: part(value)?,
                    city: part(value)?,
                });
            }
            Field::Schedule => self.hours = Some(Hours::Schedule(Schedule::decode(value)?)),
            Field::Text => self.hours = Some(Hours::Text(text(value)?)),
            Field::Phones => self.phones = texts(value)?,
            Field::Website => self.website = Some(text(value)?),
            Field::Email => self.email = Some(text(value)?),
            Field::Brand => self.brand = Some(text(value)?),
            Field::Operator => self.operator = Some(text(value)?),
            Field::Commons => self.identifiers.commons = Some(text(value)?),
            Field::Menu => self.menu = Some(text(value)?),
            Field::Reservation => {
                self.reservation = Some(*Reservation::ALL.get(usize::from(byte(value)?))?);
            }
            Field::OutdoorSeating => {
                self.outdoor_seating = match byte(value)? {
                    0 => Some(false),
                    1 => Some(true),
                    _ => return None,
                };
            }
            Field::Wheelchair => {
                self.wheelchair = Some(*Access::ALL.get(usize::from(byte(value)?))?);
            }
            Field::Elevation => self.elevation = Some(i32::try_from(signed(value)?).ok()?),
            Field::Wikidata => self.identifiers.wikidata = Some(varint(value)?),
            Field::BrandWikidata => self.identifiers.brand.push(varint(value)?),
            Field::OperatorWikidata => self.identifiers.operator.push(varint(value)?),
            Field::NetworkWikidata => self.identifiers.network.push(varint(value)?),
            Field::EtymologyWikidata => self.identifiers.etymology.push(varint(value)?),
            Field::Uic => self.identifiers.uic = Some(varint(value)?),
            Field::Wikipedia => {
                self.identifiers.wikipedia = Some(Article {
                    language: text(value)?,
                    title: text(value)?,
                });
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hours::{Operator, Rule, Span, State};

    fn every_field() -> Details {
        Details {
            category: Some(Category {
                key: "amenity".to_owned(),
                values: vec!["restaurant".to_owned()],
                specialties: vec!["pizza".to_owned(), "italian".to_owned()],
            }),
            address: Some(Address {
                street: Some("Rue de Bourg".to_owned()),
                housenumber: Some("10".to_owned()),
                postcode: None,
                city: Some("Lausanne".to_owned()),
            }),
            hours: Some(Hours::Schedule(Schedule {
                zone: Some("Europe/Zurich".to_owned()),
                rules: vec![Rule {
                    operator: Operator::Normal,
                    dates: Vec::new(),
                    weekdays: Vec::new(),
                    holidays: false,
                    spans: vec![Span {
                        start: 660,
                        end: 1380,
                        open_end: false,
                    }],
                    state: State::Open,
                    comment: None,
                }],
            })),
            phones: vec!["+41 21 312 00 00".to_owned()],
            website: Some("https://dieci.ch".to_owned()),
            email: Some("info@dieci.ch".to_owned()),
            brand: Some("Dieci".to_owned()),
            operator: Some("Dieci SA".to_owned()),
            wheelchair: Some(Access::Limited),
            elevation: Some(-430),
            menu: Some("https://dieci.ch/carte".to_owned()),
            reservation: Some(Reservation::Recommended),
            outdoor_seating: Some(true),
            identifiers: Identifiers {
                wikidata: Some(72),
                wikipedia: Some(Article {
                    language: "de".to_owned(),
                    title: "Matterhorn".to_owned(),
                }),
                commons: Some("Category:Matterhorn".to_owned()),
                brand: vec![1],
                operator: vec![2, 3],
                network: vec![4],
                etymology: vec![5, 6],
                uic: Some(8_503_000),
            },
        }
    }

    fn round_trip(details: &Details) -> Details {
        let mut out = Vec::new();
        details.encode(&mut out);
        Details::decode(&out)
    }

    #[test]
    fn every_field_survives_its_bytes() {
        let details = every_field();
        assert_eq!(round_trip(&details), details);
        let text = Details {
            hours: Some(Hours::Text("nach Vereinbarung".to_owned())),
            ..Details::default()
        };
        assert_eq!(round_trip(&text), text);
    }

    #[test]
    fn nothing_to_read_costs_no_bytes() {
        let mut out = Vec::new();
        Details::default().encode(&mut out);
        assert!(out.is_empty());
        assert!(Details::decode(&out).is_empty());
    }

    #[test]
    fn a_field_from_a_later_version_is_skipped() {
        let mut out = vec![200, 3, 1, 2, 3];
        let details = Details {
            brand: Some("Coop".to_owned()),
            ..Details::default()
        };
        details.encode(&mut out);
        assert_eq!(Details::decode(&out), details);
    }

    #[test]
    fn a_value_that_does_not_read_costs_that_field_alone() {
        // A wheelchair byte this version does not know, then a brand.
        let mut out = vec![Field::Wheelchair as u8, 1, 9];
        Details {
            brand: Some("Coop".to_owned()),
            ..Details::default()
        }
        .encode(&mut out);
        let read = Details::decode(&out);
        assert_eq!(read.wheelchair, None);
        assert_eq!(read.brand.as_deref(), Some("Coop"));
    }
}
