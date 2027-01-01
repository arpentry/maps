//! A decoded data block, read straight from its bytes.
//!
//! The format stores coordinates as integers scaled by a per-block granularity and offset,
//! timestamps as integers scaled by a per-block date granularity, and strings by index into
//! a per-block string table. Dense nodes additionally delta-encode every field against the
//! previous node, as do way node references and relation member identifiers.
//!
//! None of that reaches a caller: the views hand out degrees, instants and strings. What a
//! caller does see is that they *borrow*. A block holds around 8000 entities and keeps the
//! bytes it was decompressed from, so walking one allocates nothing at all, and a caller
//! copies only what it decides to keep.
//!
//! The packed arrays are left where they lie and read as they are walked. Building a `Vec`
//! for each of them, as a generated decoder does, cost more than the decompression that
//! precedes it: a country extract spent about 0.8 of its 1.3 seconds there.
//!
//! # What this reader does not accept
//!
//! Every repeated scalar field of the schema is declared `[packed = true]`, and every writer
//! in practice emits it that way. A file that spells one of them out field by field is
//! rejected by name rather than read as if it were empty.

use std::ops::Range;

use time::OffsetDateTime;

use super::wire::{Cursor, Field, Varints, Wire, as_i32, as_i64, fields, zigzag, zigzag_i32};
use crate::error::{Error, Format, Result};
use crate::model::{Bound, Coord, Entity, Header, Info, Member, MemberKind, Node, Relation, Way};

/// Header bounding boxes are stored in nanodegrees, and so is what a coordinate scales to.
const NANODEGREE: f64 = 1e-9;

/// Decodes the header block, which describes the file.
pub(super) fn header(bytes: &[u8]) -> Result<super::HeaderBlock> {
    let (mut header, mut bound) = (Header::default(), None);
    for field in fields(bytes) {
        match field.ok_or_else(|| malformed("a malformed header block"))? {
            (1, Field::Bytes(bbox)) => bound = Some(bounding_box(bbox)?),
            (16, Field::Bytes(program)) => header.writing_program = Some(text(program)?),
            (17, Field::Bytes(source)) => header.source = Some(text(source)?),
            (32, Field::Varint(seconds)) => {
                header.replication_timestamp = Some(timestamp(as_i64(seconds), 1_000)?);
            }
            (33, Field::Varint(number)) => {
                header.replication_sequence_number = Some(as_i64(number));
            }
            (34, Field::Bytes(url)) => header.replication_url = Some(text(url)?),
            _ => {}
        }
    }
    Ok(super::HeaderBlock { header, bound })
}

fn text(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| malformed("a header block that is not UTF-8"))
}

/// The box of a header, which states its four sides in nanodegrees: left, right, top, bottom.
#[expect(
    clippy::cast_precision_loss,
    reason = "180 degrees are 1.8e11 nanodegrees, well inside the 9.0e15 an f64 holds exactly"
)]
fn bounding_box(bytes: &[u8]) -> Result<Bound> {
    let mut sides = [None; 4];
    for field in fields(bytes) {
        if let (side @ 1..=4, Field::Varint(value)) =
            field.ok_or_else(|| malformed("a malformed bounding box"))?
        {
            sides[side as usize - 1] = Some(zigzag(value) as f64 * NANODEGREE);
        }
    }
    let [Some(min_lon), Some(max_lon), Some(max_lat), Some(min_lat)] = sides else {
        return Err(malformed("a bounding box without its four sides"));
    };
    Ok(Bound {
        max_lat,
        max_lon,
        min_lat,
        min_lon,
    })
}

/// The field numbers this reader knows, named so that the parse reads as the schema does.
mod field {
    pub(super) const STRING_TABLE: u32 = 1;
    pub(super) const GROUP: u32 = 2;
    pub(super) const GRANULARITY: u32 = 17;
    pub(super) const DATE_GRANULARITY: u32 = 18;
    pub(super) const LAT_OFFSET: u32 = 19;
    pub(super) const LON_OFFSET: u32 = 20;

    pub(super) const STRING: u32 = 1;

    pub(super) const NODES: u32 = 1;
    pub(super) const DENSE: u32 = 2;
    pub(super) const WAYS: u32 = 3;
    pub(super) const RELATIONS: u32 = 4;

    pub(super) const ID: u32 = 1;
    pub(super) const KEYS: u32 = 2;
    pub(super) const VALS: u32 = 3;
    pub(super) const INFO: u32 = 4;
    pub(super) const LAT: u32 = 8;
    pub(super) const LON: u32 = 9;

    pub(super) const WAY_REFS: u32 = 8;

    pub(super) const ROLES: u32 = 8;
    pub(super) const MEMIDS: u32 = 9;
    pub(super) const TYPES: u32 = 10;

    pub(super) const DENSE_IDS: u32 = 1;
    pub(super) const DENSE_INFO: u32 = 5;
    pub(super) const DENSE_LAT: u32 = 8;
    pub(super) const DENSE_LON: u32 = 9;
    pub(super) const DENSE_KEYS_VALS: u32 = 10;

    pub(super) const VERSION: u32 = 1;
    pub(super) const TIMESTAMP: u32 = 2;
    pub(super) const CHANGESET: u32 = 3;
    pub(super) const UID: u32 = 4;
}

fn malformed(detail: &str) -> Error {
    Error::malformed(Format::Pbf, detail.to_owned())
}

/// A repeated field this reader only accepts packed, met unpacked.
fn unpacked(field: &str) -> Error {
    Error::malformed(
        Format::Pbf,
        format!("{field} is written unpacked, which this reader does not support"),
    )
}

/// A block of entities, decoded but not materialised.
///
/// Holds the bytes it was decompressed from, an index of its string table, and where each of
/// its groups begins. Everything else is read on the way past.
#[derive(Clone, PartialEq)]
pub struct DataBlock {
    bytes: Vec<u8>,
    /// The string table, concatenated. One copy of a few tens of kilobytes per block, which
    /// buys `&str` lookups that neither allocate nor re-validate.
    table: String,
    strings: Vec<Range<u32>>,
    groups: Vec<Range<u32>>,
    granularity: i64,
    date_granularity: i64,
    lat_offset: i64,
    lon_offset: i64,
}

impl std::fmt::Debug for DataBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataBlock")
            .field("bytes", &self.bytes.len())
            .field("strings", &self.strings.len())
            .field("groups", &self.groups.len())
            .finish_non_exhaustive()
    }
}

impl DataBlock {
    /// Reads the structure of a block: its scales, its string table, and where its groups
    /// begin. The entities are checked and left in the bytes until something walks them.
    pub(super) fn new(bytes: Vec<u8>) -> Result<Self> {
        // The defaults the schema declares, which a writer is free to omit.
        let mut block = DataBlock {
            table: String::new(),
            strings: Vec::new(),
            groups: Vec::new(),
            granularity: 100,
            date_granularity: 1_000,
            lat_offset: 0,
            lon_offset: 0,
            bytes,
        };

        let mut cursor = Cursor::new(&block.bytes);
        let mut table = StringTable::default();
        let mut groups = Vec::new();
        while !cursor.is_empty() {
            let (number, wire) = cursor.tag().ok_or_else(|| malformed("malformed block"))?;
            match (number, wire) {
                (field::STRING_TABLE, Wire::Bytes) => {
                    table = read_string_table(
                        cursor
                            .bytes()
                            .ok_or_else(|| malformed("truncated string table"))?,
                    )?;
                }
                (field::GROUP, Wire::Bytes) => {
                    let slice = cursor.bytes().ok_or_else(|| malformed("truncated group"))?;
                    let end = cursor.offset();
                    groups.push(range(end - slice.len(), end)?);
                }
                (field::GRANULARITY, Wire::Varint) => {
                    block.granularity = signed(&mut cursor)?;
                }
                (field::DATE_GRANULARITY, Wire::Varint) => {
                    block.date_granularity = signed(&mut cursor)?;
                }
                (field::LAT_OFFSET, Wire::Varint) => block.lat_offset = signed(&mut cursor)?,
                (field::LON_OFFSET, Wire::Varint) => block.lon_offset = signed(&mut cursor)?,
                // A field written against a later schema than this one.
                _ => {
                    cursor
                        .skip(wire)
                        .ok_or_else(|| malformed("malformed block"))?;
                }
            }
        }

        block.table = table.text;
        block.strings = table.strings;
        block.groups = groups;
        block.check()?;
        Ok(block)
    }

    /// Reads the fields of every entity once, and fails on one that is malformed.
    ///
    /// Done here so that walking the block cannot fail: an iterator that met a malformed
    /// entity could only stop, and would drop the entities after it without a word. What
    /// it costs is a pass over the fields and not over the packed arrays, which are looked at
    /// only where they end: scanning them took a quarter again of the decoding.
    ///
    /// So every entity, reference and member is walked, and a value among them may still be
    /// wrong without a word. One too long to be a varint reads as zero; so does one missing
    /// from an array shorter than the one it goes with, where a key without a value is no
    /// tag. The metadata of an entity that is not dense is read as far as it goes.
    fn check(&self) -> Result<()> {
        for group in self.groups() {
            let mut cursor = Cursor::new(group);
            while !cursor.is_empty() {
                let (number, wire) = cursor.tag().ok_or_else(|| malformed("malformed group"))?;
                if wire != Wire::Bytes {
                    cursor
                        .skip(wire)
                        .ok_or_else(|| malformed("malformed group"))?;
                    continue;
                }
                let bytes = cursor.bytes().ok_or_else(|| malformed("truncated group"))?;
                match number {
                    field::NODES => drop(read_node(self, bytes)?),
                    field::DENSE => drop(read_dense(bytes)?),
                    field::WAYS => drop(read_way(self, bytes)?),
                    field::RELATIONS => drop(read_relation(self, bytes)?),
                    // Changesets, which no file carries, or a later schema's.
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The nodes of the block, in file order, dense and sparse alike.
    #[must_use]
    pub fn nodes(&self) -> Nodes<'_> {
        Nodes {
            block: self,
            group: 0,
            dense: None,
            sparse: None,
        }
    }

    /// The ways of the block, in file order.
    #[must_use]
    pub fn ways(&self) -> Ways<'_> {
        Ways(Entities::new(self, field::WAYS))
    }

    /// The relations of the block, in file order.
    #[must_use]
    pub fn relations(&self) -> Relations<'_> {
        Relations(Entities::new(self, field::RELATIONS))
    }

    /// Copies the block into owned entities, in file order.
    ///
    /// The convenience against the views, and the one call in the crate that allocates per
    /// entity. A reader of a whole planet should walk the views instead.
    #[must_use]
    pub fn to_entities(&self) -> Vec<Entity> {
        let mut entities = Vec::with_capacity(self.entity_hint());
        entities.extend(self.nodes().map(|node| Entity::Node(node.to_node())));
        entities.extend(self.ways().map(|way| Entity::Way(way.to_way())));
        entities.extend(
            self.relations()
                .map(|relation| Entity::Relation(relation.to_relation())),
        );
        entities
    }

    /// Roughly how many entities the block holds, from the dense node arrays alone: they are
    /// the great majority, and counting them is a pass over bytes rather than a decode.
    fn entity_hint(&self) -> usize {
        self.groups()
            .filter_map(dense_arrays)
            .map(|dense| Varints::count(dense.ids))
            .sum()
    }

    /// Resolves a string table index.
    ///
    /// An index past the end is the one way a block can lie about itself that would otherwise
    /// pass silently; it comes back as the empty string rather than failing a whole file for
    /// one tag.
    fn string(&self, index: u64) -> &str {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.strings.get(index))
            .and_then(|range| self.table.get(range.start as usize..range.end as usize))
            .unwrap_or_default()
    }

    fn groups(&self) -> impl Iterator<Item = &[u8]> {
        self.groups
            .iter()
            .map(|range| &self.bytes[range.start as usize..range.end as usize])
    }

    fn group(&self, index: usize) -> Option<&[u8]> {
        let range = self.groups.get(index)?;
        Some(&self.bytes[range.start as usize..range.end as usize])
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "as for the header: a place in nanodegrees is exact in an f64"
    )]
    fn coord(&self, lon: i64, lat: i64) -> Coord {
        Coord {
            x: (self
                .granularity
                .wrapping_mul(lon)
                .wrapping_add(self.lon_offset)) as f64
                * NANODEGREE,
            y: (self
                .granularity
                .wrapping_mul(lat)
                .wrapping_add(self.lat_offset)) as f64
                * NANODEGREE,
        }
    }
}

fn range(start: usize, end: usize) -> Result<Range<u32>> {
    let start = u32::try_from(start).map_err(|_| malformed("block is too large"))?;
    let end = u32::try_from(end).map_err(|_| malformed("block is too large"))?;
    Ok(start..end)
}

fn varint(cursor: &mut Cursor<'_>) -> Result<u64> {
    cursor.varint().ok_or_else(|| malformed("truncated field"))
}

/// Reads a varint field that the schema declares signed, which the wire spells as its
/// two's complement.
fn signed(cursor: &mut Cursor<'_>) -> Result<i64> {
    varint(cursor).map(as_i64)
}

/// The strings of a block, one after the other, and where each of them lies.
#[derive(Default)]
struct StringTable {
    text: String,
    strings: Vec<Range<u32>>,
}

fn read_string_table(bytes: &[u8]) -> Result<StringTable> {
    let mut cursor = Cursor::new(bytes);
    let mut table = StringTable {
        text: String::with_capacity(bytes.len()),
        strings: Vec::new(),
    };
    while !cursor.is_empty() {
        let (number, wire) = cursor
            .tag()
            .ok_or_else(|| malformed("malformed string table"))?;
        if number == field::STRING && wire == Wire::Bytes {
            let entry = cursor
                .bytes()
                .ok_or_else(|| malformed("truncated string"))?;
            // Bytes that are not UTF-8 are replaced rather than failing the file.
            let start = table.text.len();
            table.text.push_str(&String::from_utf8_lossy(entry));
            table.strings.push(range(start, table.text.len())?);
        } else {
            cursor
                .skip(wire)
                .ok_or_else(|| malformed("malformed string table"))?;
        }
    }
    Ok(table)
}

/// The editing metadata as the block stores it, converted only if a caller asks for it.
///
/// A pass that builds geometry never looks at metadata, and turning a scaled integer into an
/// instant for nine billion nodes that no one reads is work a reader should not do on spec.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RawInfo {
    version: i32,
    timestamp: Option<i64>,
    changeset: i64,
    uid: i32,
}

impl RawInfo {
    fn resolve(self, date_granularity: i64) -> Info {
        Info {
            version: self.version,
            timestamp: self
                .timestamp
                .and_then(|value| timestamp(value, date_granularity).ok()),
            changeset: self.changeset,
            uid: self.uid,
        }
    }

    /// Reads an `Info` submessage.
    fn parse(bytes: &[u8]) -> Self {
        let mut cursor = Cursor::new(bytes);
        let mut info = RawInfo {
            version: -1,
            timestamp: None,
            changeset: -1,
            uid: -1,
        };
        while let Some((number, wire)) = cursor.tag() {
            match (number, wire) {
                (field::VERSION, Wire::Varint) => {
                    info.version = as_i32(cursor.varint().unwrap_or(0));
                }
                (field::TIMESTAMP, Wire::Varint) => {
                    info.timestamp = Some(as_i64(cursor.varint().unwrap_or(0)));
                }
                (field::CHANGESET, Wire::Varint) => {
                    info.changeset = as_i64(cursor.varint().unwrap_or(0));
                }
                (field::UID, Wire::Varint) => info.uid = as_i32(cursor.varint().unwrap_or(0)),
                _ => {
                    if cursor.skip(wire).is_none() {
                        break;
                    }
                }
            }
        }
        info
    }
}

/// Where an entity's metadata is, read only if asked for.
#[derive(Debug, Clone, Copy)]
enum InfoSource<'a> {
    /// The file carries none.
    Absent,
    /// An `Info` submessage, not yet read.
    Message(&'a [u8]),
    /// Already accumulated, because a dense run leaves no choice: every value is a delta
    /// against the one before it.
    Raw(RawInfo),
}

impl InfoSource<'_> {
    fn resolve(self, date_granularity: i64) -> Option<Info> {
        match self {
            InfoSource::Absent => None,
            InfoSource::Message(bytes) => Some(RawInfo::parse(bytes).resolve(date_granularity)),
            InfoSource::Raw(info) => Some(info.resolve(date_granularity)),
        }
    }
}

/// Where an entity's tags sit, which differs between the dense and sparse encodings.
#[derive(Debug, Clone, Copy)]
enum TagSource<'a> {
    /// A run of the flat keys/values array, alternating key and value.
    Dense(&'a [u8]),
    /// Two parallel arrays of string table indices.
    Sparse(&'a [u8], &'a [u8]),
}

/// The tags of an entity, borrowed from the block's string table.
#[derive(Debug, Clone, Copy)]
pub struct TagsRef<'a> {
    block: &'a DataBlock,
    source: TagSource<'a>,
}

impl<'a> TagsRef<'a> {
    fn sparse(block: &'a DataBlock, keys: &'a [u8], values: &'a [u8]) -> Self {
        TagsRef {
            block,
            source: TagSource::Sparse(keys, values),
        }
    }

    /// The pairs, in the order the block wrote them. Allocates nothing.
    #[must_use]
    pub fn iter(&self) -> TagPairs<'a> {
        let (keys, values) = match self.source {
            TagSource::Dense(run) => (run, run),
            TagSource::Sparse(keys, values) => (keys, values),
        };
        TagPairs {
            block: self.block,
            dense: matches!(self.source, TagSource::Dense(_)),
            keys: Varints::new(keys),
            values: Varints::new(values),
            started: false,
            remaining: self.len(),
        }
    }

    /// The value of a key, or `None`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.iter().find(|(k, _)| *k == key).map(|(_, value)| value)
    }

    /// The number of pairs.
    #[must_use]
    pub fn len(&self) -> usize {
        match self.source {
            TagSource::Dense(run) => Varints::count(run) / 2,
            TagSource::Sparse(keys, _) => Varints::count(keys),
        }
    }

    /// Whether the entity carries no tags, which most nodes do not.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn to_tags(self) -> crate::model::Tags {
        self.iter().collect()
    }
}

impl<'a> IntoIterator for TagsRef<'a> {
    type Item = (&'a str, &'a str);
    type IntoIter = TagPairs<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &TagsRef<'a> {
    type Item = (&'a str, &'a str);
    type IntoIter = TagPairs<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over the tags of an entity.
///
/// The dense encoding interleaves keys and values in one array and the sparse one keeps two,
/// so this walks either as a pair of cursors: for the dense case both point at the same run,
/// one of them one step ahead.
#[derive(Debug, Clone)]
pub struct TagPairs<'a> {
    block: &'a DataBlock,
    dense: bool,
    keys: Varints<'a>,
    values: Varints<'a>,
    started: bool,
    remaining: usize,
}

impl<'a> Iterator for TagPairs<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        if self.dense && !self.started {
            // Both cursors walk one array; the values cursor starts one value along.
            self.started = true;
            self.values.next()?;
        }
        let key = self.keys.next()?;
        let value = self.values.next()?;
        if self.dense {
            // Each cursor steps over the other's value.
            self.keys.next();
            self.values.next();
        }
        Some((self.block.string(key), self.block.string(value)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for TagPairs<'_> {}

/// A node of a block.
#[derive(Debug, Clone, Copy)]
pub struct NodeRef<'a> {
    block: &'a DataBlock,
    id: i64,
    lon: i64,
    lat: i64,
    info: InfoSource<'a>,
    tags: TagsRef<'a>,
}

impl<'a> NodeRef<'a> {
    /// The identifier of the node.
    #[must_use]
    pub fn id(&self) -> i64 {
        self.id
    }

    /// The position of the node, in degrees.
    #[must_use]
    pub fn coord(&self) -> Coord {
        self.block.coord(self.lon, self.lat)
    }

    /// The tags of the node.
    #[must_use]
    pub fn tags(&self) -> TagsRef<'a> {
        self.tags
    }

    /// The editing metadata, absent from a file that carries none.
    #[must_use]
    pub fn info(&self) -> Option<Info> {
        self.info.resolve(self.block.date_granularity)
    }

    /// Copies the node into an owned one.
    #[must_use]
    pub fn to_node(&self) -> Node {
        Node {
            id: self.id,
            info: self.info(),
            tags: self.tags.to_tags(),
            coord: Some(self.coord()),
        }
    }
}

/// A way of a block.
#[derive(Debug, Clone, Copy)]
pub struct WayRef<'a> {
    block: &'a DataBlock,
    id: i64,
    refs: &'a [u8],
    tags: TagsRef<'a>,
    info: InfoSource<'a>,
}

impl<'a> WayRef<'a> {
    /// The identifier of the way.
    #[must_use]
    pub fn id(&self) -> i64 {
        self.id
    }

    /// The nodes of the way, in order. Delta-decoded as it goes, allocating nothing.
    pub fn refs(&self) -> impl Iterator<Item = i64> + 'a {
        let mut reference = 0i64;
        Varints::new(self.refs).map(move |delta| {
            reference = reference.wrapping_add(zigzag(delta));
            reference
        })
    }

    /// The number of nodes of the way.
    #[must_use]
    pub fn len(&self) -> usize {
        Varints::count(self.refs)
    }

    /// Whether the way names no nodes at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }

    /// The tags of the way.
    #[must_use]
    pub fn tags(&self) -> TagsRef<'a> {
        self.tags
    }

    /// The editing metadata, absent from a file that carries none.
    #[must_use]
    pub fn info(&self) -> Option<Info> {
        self.info.resolve(self.block.date_granularity)
    }

    /// Copies the way into an owned one.
    #[must_use]
    pub fn to_way(&self) -> Way {
        Way {
            id: self.id,
            info: self.info(),
            tags: self.tags.to_tags(),
            refs: self.refs().collect(),
        }
    }
}

/// A relation of a block.
#[derive(Debug, Clone, Copy)]
pub struct RelationRef<'a> {
    block: &'a DataBlock,
    id: i64,
    roles: &'a [u8],
    memids: &'a [u8],
    types: &'a [u8],
    tags: TagsRef<'a>,
    info: InfoSource<'a>,
}

impl<'a> RelationRef<'a> {
    /// The identifier of the relation.
    #[must_use]
    pub fn id(&self) -> i64 {
        self.id
    }

    /// The members of the relation, in order. Delta-decoded as it goes.
    pub fn members(&self) -> impl Iterator<Item = MemberRef<'a>> + 'a {
        let block = self.block;
        let mut roles = Varints::new(self.roles);
        let mut types = Varints::new(self.types);
        let mut reference = 0i64;
        Varints::new(self.memids).map(move |delta| {
            reference = reference.wrapping_add(zigzag(delta));
            MemberRef {
                reference,
                kind: match types.next_or_zero() {
                    1 => MemberKind::Way,
                    2 => MemberKind::Relation,
                    // The schema's own default, and what a writer omitting the field means.
                    _ => MemberKind::Node,
                },
                role: block.string(roles.next_or_zero()),
            }
        })
    }

    /// The tags of the relation.
    #[must_use]
    pub fn tags(&self) -> TagsRef<'a> {
        self.tags
    }

    /// The editing metadata, absent from a file that carries none.
    #[must_use]
    pub fn info(&self) -> Option<Info> {
        self.info.resolve(self.block.date_granularity)
    }

    /// Copies the relation into an owned one.
    #[must_use]
    pub fn to_relation(&self) -> Relation {
        Relation {
            id: self.id,
            info: self.info(),
            tags: self.tags.to_tags(),
            members: self
                .members()
                .map(|member| Member {
                    reference: member.reference,
                    kind: member.kind,
                    role: member.role.to_owned(),
                })
                .collect(),
        }
    }
}

/// A member of a relation, whose role borrows from the block.
#[derive(Debug, Clone, Copy)]
pub struct MemberRef<'a> {
    /// The identifier of the referenced entity.
    pub reference: i64,
    /// The kind of entity referenced.
    pub kind: MemberKind,
    /// What the member contributes to the relation.
    pub role: &'a str,
}

/// The packed arrays of a run of dense nodes.
#[derive(Debug, Clone, Copy, Default)]
struct DenseArrays<'a> {
    ids: &'a [u8],
    lats: &'a [u8],
    lons: &'a [u8],
    keys_vals: &'a [u8],
    info: Option<DenseInfoArrays<'a>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct DenseInfoArrays<'a> {
    versions: &'a [u8],
    timestamps: &'a [u8],
    changesets: &'a [u8],
    uids: &'a [u8],
}

/// The dense node arrays of a group, if it holds any.
fn dense_arrays(group: &[u8]) -> Option<DenseArrays<'_>> {
    read_dense(Messages::new(group, field::DENSE).next()?).ok()
}

fn read_dense(bytes: &[u8]) -> Result<DenseArrays<'_>> {
    let mut dense = DenseArrays::default();
    let mut cursor = Cursor::new(bytes);
    while !cursor.is_empty() {
        let (number, wire) = cursor
            .tag()
            .ok_or_else(|| malformed("malformed dense nodes"))?;
        match (number, wire) {
            (field::DENSE_IDS, Wire::Bytes) => dense.ids = packed(&mut cursor, "dense id")?,
            (field::DENSE_LAT, Wire::Bytes) => dense.lats = packed(&mut cursor, "dense lat")?,
            (field::DENSE_LON, Wire::Bytes) => dense.lons = packed(&mut cursor, "dense lon")?,
            (field::DENSE_KEYS_VALS, Wire::Bytes) => {
                dense.keys_vals = packed(&mut cursor, "dense keys_vals")?;
            }
            (field::DENSE_INFO, Wire::Bytes) => {
                let bytes = cursor
                    .bytes()
                    .ok_or_else(|| malformed("truncated dense info"))?;
                dense.info = Some(read_dense_info(bytes)?);
            }
            (
                field::DENSE_IDS | field::DENSE_LAT | field::DENSE_LON | field::DENSE_KEYS_VALS,
                _,
            ) => {
                return Err(unpacked("a dense node array"));
            }
            _ => {
                cursor
                    .skip(wire)
                    .ok_or_else(|| malformed("malformed dense nodes"))?;
            }
        }
    }
    Ok(dense)
}

fn read_dense_info(bytes: &[u8]) -> Result<DenseInfoArrays<'_>> {
    let mut info = DenseInfoArrays::default();
    let mut cursor = Cursor::new(bytes);
    while !cursor.is_empty() {
        let (number, wire) = cursor
            .tag()
            .ok_or_else(|| malformed("malformed dense info"))?;
        match (number, wire) {
            (field::VERSION, Wire::Bytes) => info.versions = packed(&mut cursor, "version")?,
            (field::TIMESTAMP, Wire::Bytes) => info.timestamps = packed(&mut cursor, "timestamp")?,
            (field::CHANGESET, Wire::Bytes) => info.changesets = packed(&mut cursor, "changeset")?,
            (field::UID, Wire::Bytes) => info.uids = packed(&mut cursor, "uid")?,
            (field::VERSION | field::TIMESTAMP | field::CHANGESET | field::UID, _) => {
                return Err(unpacked("a dense info array"));
            }
            _ => {
                cursor
                    .skip(wire)
                    .ok_or_else(|| malformed("malformed dense info"))?;
            }
        }
    }
    Ok(info)
}

/// Reads a packed array, whole and ending where a varint does, so that a walk over it
/// reaches its end.
fn packed<'a>(cursor: &mut Cursor<'a>, field: &str) -> Result<&'a [u8]> {
    cursor
        .bytes()
        .filter(|array| array.last().is_none_or(|last| last & 0x80 == 0))
        .ok_or_else(|| Error::malformed(Format::Pbf, format!("malformed {field} array")))
}

/// Where a walk over a run of dense nodes has got to. Every field is delta-encoded against
/// the previous node, so the cursors carry the running totals.
#[derive(Debug, Clone)]
struct DenseCursor<'a> {
    ids: Varints<'a>,
    lats: Varints<'a>,
    lons: Varints<'a>,
    keys_vals: &'a [u8],
    kv: usize,
    info: Option<DenseInfoCursor<'a>>,
    id: i64,
    lat: i64,
    lon: i64,
}

#[derive(Debug, Clone)]
struct DenseInfoCursor<'a> {
    versions: Varints<'a>,
    timestamps: Varints<'a>,
    changesets: Varints<'a>,
    uids: Varints<'a>,
    timestamp: i64,
    changeset: i64,
    uid: i32,
}

impl<'a> DenseCursor<'a> {
    fn new(dense: DenseArrays<'a>) -> Self {
        DenseCursor {
            ids: Varints::new(dense.ids),
            lats: Varints::new(dense.lats),
            lons: Varints::new(dense.lons),
            keys_vals: dense.keys_vals,
            kv: 0,
            info: dense.info.map(|info| DenseInfoCursor {
                versions: Varints::new(info.versions),
                timestamps: Varints::new(info.timestamps),
                changesets: Varints::new(info.changesets),
                uids: Varints::new(info.uids),
                timestamp: 0,
                changeset: 0,
                uid: 0,
            }),
            id: 0,
            lat: 0,
            lon: 0,
        }
    }

    fn next(&mut self, block: &'a DataBlock) -> Option<NodeRef<'a>> {
        let delta = self.ids.next()?;
        self.id = self.id.wrapping_add(zigzag(delta));
        self.lat = self.lat.wrapping_add(self.lats.next_delta());
        self.lon = self.lon.wrapping_add(self.lons.next_delta());

        // Nineteen nodes in twenty carry no tags -- they are there to give a way its shape --
        // and the run for one that says nothing is the empty slice.
        // The run ends at a zero, which is only a terminator where a varint would start:
        // a zero byte inside a multi-byte index is a continuation, not the end.
        let start = self.kv;
        let mut end = start;
        let mut at_boundary = true;
        while end < self.keys_vals.len() {
            let byte = self.keys_vals[end];
            if at_boundary && byte == 0 {
                break;
            }
            at_boundary = byte & 0x80 == 0;
            end += 1;
        }
        let run = &self.keys_vals[start..end];
        // Step over the terminator, staying inside an empty or unterminated array.
        self.kv = (end + 1).min(self.keys_vals.len());

        // Delta-coded metadata has to be accumulated whether or not anyone reads it.
        let info = match &mut self.info {
            Some(cursor) => {
                // `uid` is a sint32 -- zigzag-coded, unlike the plain int32 `version`.
                cursor.uid = cursor
                    .uid
                    .wrapping_add(zigzag_i32(cursor.uids.next_or_zero()));
                cursor.timestamp = cursor
                    .timestamp
                    .wrapping_add(cursor.timestamps.next_delta());
                cursor.changeset = cursor
                    .changeset
                    .wrapping_add(cursor.changesets.next_delta());
                InfoSource::Raw(RawInfo {
                    version: as_i32(cursor.versions.next_or_zero()),
                    timestamp: Some(cursor.timestamp),
                    changeset: cursor.changeset,
                    uid: cursor.uid,
                })
            }
            None => InfoSource::Absent,
        };

        Some(NodeRef {
            block,
            id: self.id,
            lon: self.lon,
            lat: self.lat,
            info,
            tags: TagsRef {
                block,
                source: TagSource::Dense(run),
            },
        })
    }
}

/// The submessages of one field of a group, in order.
#[derive(Debug)]
struct Messages<'a> {
    cursor: Cursor<'a>,
    field: u32,
}

impl<'a> Messages<'a> {
    fn new(group: &'a [u8], field: u32) -> Self {
        Messages {
            cursor: Cursor::new(group),
            field,
        }
    }
}

impl<'a> Iterator for Messages<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        while let Some((number, wire)) = self.cursor.tag() {
            if number == self.field && wire == Wire::Bytes {
                return self.cursor.bytes();
            }
            self.cursor.skip(wire)?;
        }
        None
    }
}

/// An iterator over the nodes of a block.
#[derive(Debug)]
pub struct Nodes<'a> {
    block: &'a DataBlock,
    /// The group to walk once the two below run out.
    group: usize,
    dense: Option<DenseCursor<'a>>,
    sparse: Option<Messages<'a>>,
}

impl<'a> Iterator for Nodes<'a> {
    type Item = NodeRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(dense) = &mut self.dense {
                if let Some(node) = dense.next(self.block) {
                    return Some(node);
                }
                self.dense = None;
            }
            if let Some(sparse) = &mut self.sparse {
                if let Some(bytes) = sparse.next() {
                    return read_node(self.block, bytes).ok();
                }
                self.sparse = None;
            }
            let group = self.block.group(self.group)?;
            self.group += 1;
            self.dense = dense_arrays(group).map(DenseCursor::new);
            self.sparse = Some(Messages::new(group, field::NODES));
        }
    }
}

/// The submessages of one field across the groups of a block.
///
/// Groups are the format's own subdivision of a block and mean nothing to a caller, so ways
/// and relations both flatten them.
#[derive(Debug)]
struct Entities<'a> {
    block: &'a DataBlock,
    field: u32,
    /// The group to walk once `messages` runs out.
    group: usize,
    messages: Option<Messages<'a>>,
}

impl<'a> Entities<'a> {
    fn new(block: &'a DataBlock, field: u32) -> Self {
        Entities {
            block,
            field,
            group: 0,
            messages: None,
        }
    }
}

impl<'a> Iterator for Entities<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(bytes) = self.messages.as_mut().and_then(Iterator::next) {
                return Some(bytes);
            }
            let group = self.block.group(self.group)?;
            self.group += 1;
            self.messages = Some(Messages::new(group, self.field));
        }
    }
}

/// An iterator over the ways of a block.
#[derive(Debug)]
pub struct Ways<'a>(Entities<'a>);

impl<'a> Iterator for Ways<'a> {
    type Item = WayRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let block = self.0.block;
        self.0.next().and_then(|bytes| read_way(block, bytes).ok())
    }
}

/// An iterator over the relations of a block.
#[derive(Debug)]
pub struct Relations<'a>(Entities<'a>);

impl<'a> Iterator for Relations<'a> {
    type Item = RelationRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let block = self.0.block;
        self.0
            .next()
            .and_then(|bytes| read_relation(block, bytes).ok())
    }
}

fn read_node<'a>(block: &'a DataBlock, bytes: &'a [u8]) -> Result<NodeRef<'a>> {
    let mut cursor = Cursor::new(bytes);
    let (mut id, mut lat, mut lon) = (0i64, 0i64, 0i64);
    let (mut keys, mut vals): (&[u8], &[u8]) = (&[], &[]);
    let mut info = InfoSource::Absent;
    while !cursor.is_empty() {
        let (number, wire) = cursor.tag().ok_or_else(|| malformed("malformed node"))?;
        match (number, wire) {
            (field::ID, Wire::Varint) => id = zigzag(varint(&mut cursor)?),
            (field::LAT, Wire::Varint) => lat = zigzag(varint(&mut cursor)?),
            (field::LON, Wire::Varint) => lon = zigzag(varint(&mut cursor)?),
            (field::KEYS, Wire::Bytes) => keys = packed(&mut cursor, "node keys")?,
            (field::VALS, Wire::Bytes) => vals = packed(&mut cursor, "node vals")?,
            (field::INFO, Wire::Bytes) => {
                info = InfoSource::Message(cursor.bytes().ok_or_else(|| malformed("info"))?);
            }
            (field::KEYS | field::VALS, Wire::Varint) => return Err(unpacked("node tags")),
            _ => {
                cursor
                    .skip(wire)
                    .ok_or_else(|| malformed("malformed node"))?;
            }
        }
    }
    Ok(NodeRef {
        block,
        id,
        lon,
        lat,
        info,
        tags: TagsRef::sparse(block, keys, vals),
    })
}

fn read_way<'a>(block: &'a DataBlock, bytes: &'a [u8]) -> Result<WayRef<'a>> {
    let mut cursor = Cursor::new(bytes);
    let mut id = 0i64;
    let (mut keys, mut vals, mut refs): (&[u8], &[u8], &[u8]) = (&[], &[], &[]);
    let mut info = InfoSource::Absent;
    while !cursor.is_empty() {
        let (number, wire) = cursor.tag().ok_or_else(|| malformed("malformed way"))?;
        match (number, wire) {
            (field::ID, Wire::Varint) => id = signed(&mut cursor)?,
            (field::KEYS, Wire::Bytes) => keys = packed(&mut cursor, "way keys")?,
            (field::VALS, Wire::Bytes) => vals = packed(&mut cursor, "way vals")?,
            (field::WAY_REFS, Wire::Bytes) => refs = packed(&mut cursor, "way refs")?,
            (field::INFO, Wire::Bytes) => {
                info = InfoSource::Message(cursor.bytes().ok_or_else(|| malformed("info"))?);
            }
            (field::WAY_REFS | field::KEYS | field::VALS, Wire::Varint) => {
                return Err(unpacked("a way array"));
            }
            _ => {
                cursor
                    .skip(wire)
                    .ok_or_else(|| malformed("malformed way"))?;
            }
        }
    }
    Ok(WayRef {
        block,
        id,
        refs,
        tags: TagsRef::sparse(block, keys, vals),
        info,
    })
}

fn read_relation<'a>(block: &'a DataBlock, bytes: &'a [u8]) -> Result<RelationRef<'a>> {
    let mut cursor = Cursor::new(bytes);
    let mut id = 0i64;
    let (mut keys, mut vals): (&[u8], &[u8]) = (&[], &[]);
    let (mut roles, mut memids, mut types): (&[u8], &[u8], &[u8]) = (&[], &[], &[]);
    let mut info = InfoSource::Absent;
    while !cursor.is_empty() {
        let (number, wire) = cursor
            .tag()
            .ok_or_else(|| malformed("malformed relation"))?;
        match (number, wire) {
            (field::ID, Wire::Varint) => id = signed(&mut cursor)?,
            (field::KEYS, Wire::Bytes) => keys = packed(&mut cursor, "relation keys")?,
            (field::VALS, Wire::Bytes) => vals = packed(&mut cursor, "relation vals")?,
            (field::ROLES, Wire::Bytes) => roles = packed(&mut cursor, "member roles")?,
            (field::MEMIDS, Wire::Bytes) => memids = packed(&mut cursor, "member ids")?,
            (field::TYPES, Wire::Bytes) => types = packed(&mut cursor, "member types")?,
            (field::INFO, Wire::Bytes) => {
                info = InfoSource::Message(cursor.bytes().ok_or_else(|| malformed("info"))?);
            }
            (
                field::KEYS | field::VALS | field::ROLES | field::MEMIDS | field::TYPES,
                Wire::Varint,
            ) => {
                return Err(unpacked("a relation array"));
            }
            _ => {
                cursor
                    .skip(wire)
                    .ok_or_else(|| malformed("malformed relation"))?;
            }
        }
    }
    Ok(RelationRef {
        block,
        id,
        roles,
        memids,
        types,
        tags: TagsRef::sparse(block, keys, vals),
        info,
    })
}

/// Converts a scaled timestamp into an instant. The scale is milliseconds per unit.
fn timestamp(value: i64, granularity: i64) -> Result<OffsetDateTime> {
    let millis = value.wrapping_mul(granularity);
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
        .map_err(|_| Error::malformed(Format::Pbf, format!("timestamp out of range: {millis} ms")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_header_block() {
        // A box of 6 to 7 east and 46 to 47 north, a feature, a program, then replication.
        let mut bytes = b"\x0a\x18".to_vec();
        for (tag, side) in [(0x08, 6), (0x10, 7), (0x18, 47), (0x20, 46)] {
            bytes.push(tag);
            let mut value: u64 = side * 2_000_000_000;
            while value >= 0x80 {
                bytes.push(value.to_le_bytes()[0] | 0x80);
                value >>= 7;
            }
            bytes.push(value.to_le_bytes()[0]);
        }
        bytes[1] = u8::try_from(bytes.len() - 2).unwrap();
        bytes.extend(b"\x22\x0aDenseNodes\x82\x01\x04test\x80\x02\x3c\x88\x02\x07");
        bytes.extend(b"\x92\x02\x03url");
        let read = header(&bytes).unwrap();
        let bound = read.bound.unwrap();
        let sides = [bound.min_lon, bound.max_lon, bound.min_lat, bound.max_lat];
        for (side, expected) in sides.into_iter().zip([6.0, 7.0, 46.0, 47.0]) {
            assert!((side - expected).abs() < 1e-9, "{sides:?}");
        }
        assert_eq!(read.header.writing_program.as_deref(), Some("test"));
        assert_eq!(read.header.source, None);
        assert_eq!(read.header.replication_url.as_deref(), Some("url"));
        assert_eq!(read.header.replication_sequence_number, Some(7));
        let at = read.header.replication_timestamp.unwrap();
        assert_eq!(at.unix_timestamp(), 60);

        assert!(header(&bytes[..bytes.len() - 1]).is_err(), "cut short");
        assert!(header(b"\x0a\x02\x08\x01").is_err(), "a box of one side");
        assert!(
            header(b"\x8a\x01\x01\xff").is_err(),
            "a source not in UTF-8"
        );
    }

    /// Just enough protobuf to build a block by hand, so that the reader can be held to a
    /// message whose bytes are written out here rather than produced by the same code that
    /// reads them.
    mod encode {
        pub(super) fn varint(value: u64, out: &mut Vec<u8>) {
            let mut value = value;
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return;
                }
                out.push(byte | 0x80);
            }
        }

        /// The sign loss is the encoding: zigzag maps a signed value onto an unsigned one.
        #[allow(clippy::cast_sign_loss)]
        pub(super) fn zigzag(value: i64) -> u64 {
            ((value << 1) ^ (value >> 63)) as u64
        }

        pub(super) fn tag(field: u32, wire: u8, out: &mut Vec<u8>) {
            varint(u64::from(field) << 3 | u64::from(wire), out);
        }

        pub(super) fn field_varint(field: u32, value: u64, out: &mut Vec<u8>) {
            tag(field, 0, out);
            varint(value, out);
        }

        pub(super) fn field_bytes(field: u32, value: &[u8], out: &mut Vec<u8>) {
            tag(field, 2, out);
            varint(value.len() as u64, out);
            out.extend_from_slice(value);
        }

        pub(super) fn packed(values: &[u64]) -> Vec<u8> {
            let mut out = Vec::new();
            for value in values {
                varint(*value, &mut out);
            }
            out
        }
    }

    use encode::{field_bytes, field_varint, packed, zigzag};

    /// A block holding one sparse node, one way and one relation -- the paths a file written
    /// with dense nodes never reaches.
    fn sparse_block() -> DataBlock {
        let mut table = Vec::new();
        for entry in ["", "highway", "primary", "outer"] {
            field_bytes(field::STRING, entry.as_bytes(), &mut table);
        }

        let mut node = Vec::new();
        field_varint(field::ID, zigzag(42), &mut node);
        field_bytes(field::KEYS, &packed(&[1]), &mut node);
        field_bytes(field::VALS, &packed(&[2]), &mut node);
        field_varint(field::LAT, zigzag(10_000_000), &mut node);
        field_varint(field::LON, zigzag(20_000_000), &mut node);

        let mut way = Vec::new();
        field_varint(field::ID, 7, &mut way);
        field_bytes(field::KEYS, &packed(&[1]), &mut way);
        field_bytes(field::VALS, &packed(&[2]), &mut way);
        // Delta coded: 10, then +5.
        field_bytes(field::WAY_REFS, &packed(&[zigzag(10), zigzag(5)]), &mut way);

        let mut relation = Vec::new();
        field_varint(field::ID, 9, &mut relation);
        field_bytes(field::ROLES, &packed(&[3]), &mut relation);
        field_bytes(field::MEMIDS, &packed(&[zigzag(7)]), &mut relation);
        field_bytes(field::TYPES, &packed(&[1]), &mut relation);

        let mut group = Vec::new();
        field_bytes(field::NODES, &node, &mut group);
        field_bytes(field::WAYS, &way, &mut group);
        field_bytes(field::RELATIONS, &relation, &mut group);

        let mut block = Vec::new();
        field_bytes(field::STRING_TABLE, &table, &mut block);
        field_bytes(field::GROUP, &group, &mut block);
        field_varint(field::GRANULARITY, 100, &mut block);

        DataBlock::new(block).expect("a well-formed block")
    }

    #[test]
    fn reads_a_sparse_node() {
        let block = sparse_block();
        let node = block.nodes().next().expect("one node");
        assert_eq!(node.id(), 42);
        let coord = node.coord();
        assert!((coord.y - 1.0).abs() < 1e-9, "lat {}", coord.y);
        assert!((coord.x - 2.0).abs() < 1e-9, "lon {}", coord.x);
        assert_eq!(node.tags().len(), 1);
        assert_eq!(node.tags().get("highway"), Some("primary"));
        // The block carries no metadata, which is an absence rather than a record of -1s.
        assert!(node.info().is_none());
    }

    #[test]
    fn reads_a_way_and_delta_decodes_its_refs() {
        let block = sparse_block();
        let way = block.ways().next().expect("one way");
        assert_eq!(way.id(), 7);
        assert_eq!(way.refs().collect::<Vec<_>>(), vec![10, 15]);
        assert_eq!(way.len(), 2);
        assert_eq!(way.tags().get("highway"), Some("primary"));
    }

    #[test]
    fn reads_a_relation_member() {
        let block = sparse_block();
        let relation = block.relations().next().expect("one relation");
        assert_eq!(relation.id(), 9);
        let members: Vec<_> = relation.members().collect();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].reference, 7);
        assert_eq!(members[0].kind, MemberKind::Way);
        assert_eq!(members[0].role, "outer");
    }

    /// A string index past the end of the table is the one lie a block can tell that would
    /// otherwise read as an ordinary empty tag.
    #[test]
    fn an_index_past_the_string_table_reads_as_empty() {
        let block = sparse_block();
        assert_eq!(block.string(99), "");
    }

    /// A block of one group holding one message of a field.
    fn block_of(field: u32, message: &[u8]) -> Result<DataBlock> {
        let mut group = Vec::new();
        field_bytes(field, message, &mut group);
        let mut bytes = Vec::new();
        field_bytes(field::GROUP, &group, &mut bytes);
        DataBlock::new(bytes)
    }

    /// Groups are walked one after the other, each once: nodes written one message each are
    /// the case where a walk over a group could run on into the next.
    #[test]
    fn walks_each_group_once() {
        let mut bytes = Vec::new();
        for id in 1..=3 {
            let mut node = Vec::new();
            field_varint(field::ID, zigzag(id), &mut node);
            let mut way = Vec::new();
            field_varint(field::ID, id.cast_unsigned(), &mut way);
            let mut group = Vec::new();
            field_bytes(field::NODES, &node, &mut group);
            field_bytes(field::WAYS, &way, &mut group);
            field_bytes(field::GROUP, &group, &mut bytes);
        }
        let block = DataBlock::new(bytes).expect("a well-formed block");
        let nodes: Vec<i64> = block.nodes().map(|node| node.id()).collect();
        assert_eq!(nodes, [1, 2, 3]);
        let ways: Vec<i64> = block.ways().map(|way| way.id()).collect();
        assert_eq!(ways, [1, 2, 3]);
    }

    /// Every repeated scalar of the schema is packed, and a file that spells one out is named
    /// rather than read as if the field were empty.
    #[test]
    fn reports_an_unpacked_array() {
        for (entity, array) in [
            (field::NODES, field::KEYS),
            (field::DENSE, field::DENSE_IDS),
            (field::WAYS, field::WAY_REFS),
            (field::RELATIONS, field::MEMIDS),
            (field::RELATIONS, field::KEYS),
        ] {
            let mut message = Vec::new();
            field_varint(array, zigzag(10), &mut message);
            let error = block_of(entity, &message).expect_err("an unpacked array");
            assert!(error.to_string().contains("unpacked"), "{error}");
        }
    }

    /// A walk over a block cannot fail, so an entity it could not read has to fail the block:
    /// stopping there would drop every entity after it without a word.
    #[test]
    fn reports_an_entity_cut_short() {
        for entity in [field::NODES, field::DENSE, field::WAYS, field::RELATIONS] {
            // A length-delimited field that announces five bytes and holds none.
            let mut message = Vec::new();
            encode::tag(field::KEYS, 2, &mut message);
            encode::varint(5, &mut message);
            assert!(block_of(entity, &message).is_err(), "field {entity}");
        }
        // The same of a group, whose last field runs past its end.
        let mut group = Vec::new();
        encode::tag(field::WAYS, 2, &mut group);
        encode::varint(5, &mut group);
        let mut bytes = Vec::new();
        field_bytes(field::GROUP, &group, &mut bytes);
        assert!(DataBlock::new(bytes).is_err());
    }

    /// The same of a number: one cut short is not a zero.
    #[test]
    fn reports_a_number_cut_short() {
        for (entity, number) in [
            (field::NODES, field::ID),
            (field::NODES, field::LAT),
            (field::NODES, field::LON),
            (field::WAYS, field::ID),
            (field::RELATIONS, field::ID),
        ] {
            let mut message = Vec::new();
            encode::tag(number, 0, &mut message);
            message.push(0x80);
            assert!(
                block_of(entity, &message).is_err(),
                "field {entity}.{number}"
            );
        }
    }

    /// A walk over an array cut short would end before it does.
    #[test]
    fn reports_an_array_cut_short() {
        for (entity, array) in [
            (field::NODES, field::KEYS),
            (field::DENSE, field::DENSE_IDS),
            (field::DENSE, field::DENSE_LAT),
            (field::DENSE, field::DENSE_KEYS_VALS),
            (field::WAYS, field::WAY_REFS),
            (field::RELATIONS, field::MEMIDS),
            (field::RELATIONS, field::ROLES),
        ] {
            let mut message = Vec::new();
            field_bytes(array, &[0x02, 0x80], &mut message);
            assert!(
                block_of(entity, &message).is_err(),
                "field {entity}.{array}"
            );
        }
    }

    /// Nor does a value too long to be a varint end it: what comes after is still there.
    #[test]
    fn walks_past_a_value_that_is_no_varint() {
        // A two, a value of twelve bytes, and another two.
        let mut values = vec![0x02];
        values.extend([0x80; 11]);
        values.extend([0x00, 0x02]);
        let block = |entity: u32, array: u32| {
            let mut message = Vec::new();
            field_bytes(array, &values, &mut message);
            block_of(entity, &message).expect("an array that ends where a value does")
        };
        let nodes = block(field::DENSE, field::DENSE_IDS);
        assert_eq!(nodes.nodes().map(|n| n.id()).collect::<Vec<_>>(), [1, 1, 2]);
        let ways = block(field::WAYS, field::WAY_REFS);
        let way = ways.ways().next().expect("one way");
        assert_eq!(way.refs().collect::<Vec<_>>(), [1, 1, 2]);
        assert_eq!(way.len(), 3);
        let relations = block(field::RELATIONS, field::MEMIDS);
        let relation = relations.relations().next().expect("one relation");
        assert_eq!(relation.members().count(), 3);
    }

    /// A field this reader does not know is stepped over by its wire type, which is what lets
    /// a file written against a later schema still read.
    #[test]
    fn skips_an_unknown_field() {
        let mut node = Vec::new();
        field_varint(field::ID, zigzag(42), &mut node);
        field_varint(99, 1234, &mut node);
        field_bytes(98, b"whatever", &mut node);
        field_varint(field::LAT, zigzag(0), &mut node);
        field_varint(field::LON, zigzag(0), &mut node);

        let block = sparse_block();
        let node = read_node(&block, &node).expect("unknown fields are skipped");
        assert_eq!(node.id(), 42);
    }
}
