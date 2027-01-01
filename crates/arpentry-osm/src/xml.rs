//! Reading the OpenStreetMap XML formats, `.osm` and `.osc`.
//!
//! Both are read through a pull parser, so a file is streamed rather than held in memory,
//! and neither iterator can be rewound.
//!
//! Attributes are parsed leniently, because the formats are written by many tools: a change
//! file omits the coordinates of a node it deletes, and some exporters drop the editing
//! metadata. What a lenient parse cannot invent is reported as an error rather than guessed.
//!
//! ```no_run
//! # fn main() -> Result<(), arpentry_osm::Error> {
//! let file = std::fs::File::open("monaco.osm")?;
//! for entity in arpentry_osm::xml::entities(std::io::BufReader::new(file)) {
//!     println!("{:?}", entity?.id());
//! }
//! # Ok(()) }
//! ```
//!
//! Ported from `XmlEntitySpliterator.java` and `XmlChangeSpliterator.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::collections::HashMap;
use std::io::BufRead;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::{Error, Format, Result};
use crate::model::{
    Bound, Change, ChangeKind, Coord, Entity, Header, Info, Member, MemberKind, Node, Relation,
    Tags, Way,
};

/// Reads an `.osm` file as a sequence of entities.
pub fn entities<R: BufRead>(reader: R) -> Entities<R> {
    Entities {
        cursor: Cursor::new(reader),
        done: false,
    }
}

/// Reads an `.osc` change file as a sequence of changes.
pub fn changes<R: BufRead>(reader: R) -> Changes<R> {
    Changes {
        cursor: Cursor::new(reader),
        done: false,
    }
}

/// An iterator over the entities of an `.osm` file.
///
/// Created by [`entities`].
#[derive(Debug)]
pub struct Entities<R> {
    cursor: Cursor<R>,
    done: bool,
}

impl<R: BufRead> Iterator for Entities<R> {
    type Item = Result<Entity>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.cursor.next_entity() {
            Ok(Some(entity)) => Some(Ok(entity)),
            Ok(None) => {
                self.done = true;
                None
            }
            // A pull parser cannot resynchronise after a malformed document, so the error
            // ends the iteration rather than repeating at every subsequent read.
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

/// An iterator over the changes of an `.osc` file.
///
/// Created by [`changes`].
#[derive(Debug)]
pub struct Changes<R> {
    cursor: Cursor<R>,
    done: bool,
}

impl<R: BufRead> Iterator for Changes<R> {
    type Item = Result<Change>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.cursor.next_change() {
            Ok(Some(change)) => Some(Ok(change)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}

/// The attributes of one element, owned so that reading the children of an element does not
/// borrow against them.
type Attributes = HashMap<String, String>;

/// A cursor over an XML document, shared by the two formats: an `.osc` file holds the same
/// node, way and relation elements as an `.osm` file, wrapped in change groups.
#[derive(Debug)]
struct Cursor<R> {
    reader: Reader<R>,
    buffer: Vec<u8>,
}

impl<R: BufRead> Cursor<R> {
    fn new(reader: R) -> Self {
        let mut reader = Reader::from_reader(reader);
        let config = reader.config_mut();
        config.trim_text(true);
        config.expand_empty_elements = false;
        Cursor {
            reader,
            buffer: Vec::new(),
        }
    }

    /// Reads up to the next entity, or `None` at the end of the document.
    fn next_entity(&mut self) -> Result<Option<Entity>> {
        loop {
            let Some(open) = self.open()? else {
                return Ok(None);
            };
            match open.name.as_str() {
                "osm" => return Ok(Some(Entity::Header(header(&open.attributes)?))),
                "bound" | "bounds" => {
                    let bound = bound(&open.attributes)?;
                    self.skip(&open)?;
                    return Ok(Some(Entity::Bound(bound)));
                }
                "node" | "way" | "relation" => return self.element(&open).map(Some),
                // A wrapper this format does not name, or an element of a change file being
                // read as an `.osm` file: its children are the interesting part.
                _ => {}
            }
        }
    }

    /// Reads up to the next change group, or `None` at the end of the document.
    fn next_change(&mut self) -> Result<Option<Change>> {
        loop {
            let Some(open) = self.open()? else {
                return Ok(None);
            };
            let kind = match open.name.as_str() {
                "create" => ChangeKind::Create,
                "modify" => ChangeKind::Modify,
                "delete" => ChangeKind::Delete,
                // The root element of the document, whose children are the changes.
                "osmChange" => continue,
                other => {
                    return Err(Error::malformed(
                        Format::Xml,
                        format!("unexpected element in a change file: {other}"),
                    ));
                }
            };
            let mut entities = Vec::new();
            while let Some(child) = self.child(&open)? {
                match child.name.as_str() {
                    "node" | "way" | "relation" => entities.push(self.element(&child)?),
                    _ => self.skip(&child)?,
                }
            }
            return Ok(Some(Change { kind, entities }));
        }
    }

    /// Reads the node, way or relation the cursor has opened.
    fn element(&mut self, open: &Open) -> Result<Entity> {
        let id = number(&open.attributes, "id")?;
        let info = info(&open.attributes)?;
        let mut tags = Tags::new();
        let mut refs = Vec::new();
        let mut members = Vec::new();

        while let Some(child) = self.child(open)? {
            match child.name.as_str() {
                "tag" => {
                    let key = attribute(&child.attributes, "k")?;
                    let value = attribute(&child.attributes, "v")?;
                    tags.insert(key.to_owned(), value.to_owned());
                }
                "nd" => refs.push(number(&child.attributes, "ref")?),
                "member" => members.push(Member {
                    reference: number(&child.attributes, "ref")?,
                    kind: member_kind(attribute(&child.attributes, "type")?)?,
                    role: child.attributes.get("role").cloned().unwrap_or_default(),
                }),
                _ => {}
            }
            self.skip(&child)?;
        }

        Ok(match open.name.as_str() {
            "node" => Entity::Node(Node {
                id,
                info,
                tags,
                coord: coord(&open.attributes)?,
            }),
            "way" => Entity::Way(Way {
                id,
                info,
                tags,
                refs,
            }),
            _ => Entity::Relation(Relation {
                id,
                info,
                tags,
                members,
            }),
        })
    }

    /// Advances to the next element that opens, or `None` at the end of the document.
    fn open(&mut self) -> Result<Option<Open>> {
        loop {
            self.buffer.clear();
            match self.reader.read_event_into(&mut self.buffer)? {
                Event::Start(start) => return Ok(Some(Open::new(&start, false)?)),
                Event::Empty(start) => return Ok(Some(Open::new(&start, true)?)),
                Event::Eof => return Ok(None),
                _ => {}
            }
        }
    }

    /// Advances to the next child of the open element, or `None` once it closes.
    fn child(&mut self, parent: &Open) -> Result<Option<Open>> {
        if parent.empty {
            return Ok(None);
        }
        loop {
            self.buffer.clear();
            match self.reader.read_event_into(&mut self.buffer)? {
                Event::Start(start) => return Ok(Some(Open::new(&start, false)?)),
                Event::Empty(start) => return Ok(Some(Open::new(&start, true)?)),
                Event::End(_) => return Ok(None),
                Event::Eof => {
                    return Err(Error::malformed(
                        Format::Xml,
                        format!("unclosed element: {}", parent.name),
                    ));
                }
                _ => {}
            }
        }
    }

    /// Reads past the children of an element, leaving the cursor on its closing tag.
    fn skip(&mut self, open: &Open) -> Result<()> {
        if open.empty {
            return Ok(());
        }
        let mut depth = 1usize;
        while depth > 0 {
            self.buffer.clear();
            match self.reader.read_event_into(&mut self.buffer)? {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth -= 1,
                Event::Eof => {
                    return Err(Error::malformed(
                        Format::Xml,
                        format!("unclosed element: {}", open.name),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// An element the cursor has opened, with its attributes taken before its children are read.
#[derive(Debug)]
struct Open {
    name: String,
    attributes: Attributes,
    /// Whether the element was written self-closing, and so has no children.
    empty: bool,
}

impl Open {
    fn new(start: &BytesStart<'_>, empty: bool) -> Result<Self> {
        let name = String::from(start.local_name().as_ref());
        let mut attributes = Attributes::new();
        for attribute in start.attributes() {
            let attribute = attribute.map_err(quick_xml::Error::from)?;
            let key = String::from(attribute.key.local_name().as_ref());
            let value = attribute
                // OSM files are XML 1.0; the version only selects which characters the
                // parser will unescape.
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)?
                .into_owned();
            attributes.insert(key, value);
        }
        Ok(Open {
            name,
            attributes,
            empty,
        })
    }
}

fn attribute<'a>(attributes: &'a Attributes, name: &str) -> Result<&'a str> {
    attributes
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| Error::malformed(Format::Xml, format!("missing attribute: {name}")))
}

fn number(attributes: &Attributes, name: &str) -> Result<i64> {
    attribute(attributes, name)?
        .parse()
        .map_err(|_| Error::malformed(Format::Xml, format!("attribute {name} is not a number")))
}

fn header(attributes: &Attributes) -> Result<Header> {
    // Prefer the replication timestamp: the plain timestamp is the time of the export, which
    // can be later than the state the file was cut from.
    let replication_timestamp = match attributes.get("osmosis_replication_timestamp") {
        Some(value) => Some(timestamp(value)?),
        None => match attributes.get("timestamp") {
            Some(value) => Some(timestamp(value)?),
            None => None,
        },
    };
    Ok(Header {
        replication_sequence_number: attributes
            .get("osmosis_replication_sequence_number")
            .map(|value| value.parse())
            .transpose()
            .map_err(|_| {
                Error::malformed(Format::Xml, "replication sequence number is not a number")
            })?,
        replication_timestamp,
        replication_url: attributes.get("osmosis_replication_url").cloned(),
        source: attributes.get("source").cloned(),
        writing_program: attributes.get("generator").cloned(),
    })
}

fn bound(attributes: &Attributes) -> Result<Bound> {
    let edge = |name: &str| -> Result<f64> {
        attributes
            .get(name)
            .and_then(|value| degrees(value))
            .ok_or_else(|| Error::malformed(Format::Xml, format!("missing bound: {name}")))
    };
    Ok(Bound {
        max_lat: edge("maxlat")?,
        max_lon: edge("maxlon")?,
        min_lat: edge("minlat")?,
        min_lon: edge("minlon")?,
    })
}

/// Reads a coordinate. Rust parses "nan" and "inf" too, and neither is a place.
fn degrees(value: &str) -> Option<f64> {
    value.parse().ok().filter(|value: &f64| value.is_finite())
}

/// Reads the position of a node. A change file leaves it out for a node it deletes, which is
/// an absence rather than a malformed file.
fn coord(attributes: &Attributes) -> Result<Option<Coord>> {
    let (Some(lon), Some(lat)) = (attributes.get("lon"), attributes.get("lat")) else {
        return Ok(None);
    };
    let (Some(x), Some(y)) = (degrees(lon), degrees(lat)) else {
        return Err(Error::malformed(Format::Xml, "coordinates are not numbers"));
    };
    Ok(Some(Coord { x, y }))
}

/// Reads the editing metadata, which is absent as a whole from a file exported without it.
fn info(attributes: &Attributes) -> Result<Option<Info>> {
    let parse = |name: &str| attributes.get(name).map(String::as_str);
    let version: Option<i32> = parse("version").and_then(|value| value.parse().ok());
    let changeset: Option<i64> = parse("changeset").and_then(|value| value.parse().ok());
    let uid: Option<i32> = parse("uid").and_then(|value| value.parse().ok());
    let timestamp = match attributes.get("timestamp") {
        Some(value) => Some(timestamp(value)?),
        None => None,
    };
    if version.is_none() && changeset.is_none() && uid.is_none() && timestamp.is_none() {
        return Ok(None);
    }
    Ok(Some(Info {
        version: version.unwrap_or(-1),
        timestamp,
        changeset: changeset.unwrap_or(-1),
        uid: uid.unwrap_or(-1),
    }))
}

fn member_kind(value: &str) -> Result<MemberKind> {
    match value {
        "node" => Ok(MemberKind::Node),
        "way" => Ok(MemberKind::Way),
        "relation" => Ok(MemberKind::Relation),
        other => Err(Error::malformed(
            Format::Xml,
            format!("unknown member type: {other}"),
        )),
    }
}

fn timestamp(value: &str) -> Result<OffsetDateTime> {
    OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|_| Error::malformed(Format::Xml, format!("malformed timestamp: {value}")))
}
