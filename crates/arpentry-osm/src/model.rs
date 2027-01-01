//! The entities of an OpenStreetMap dataset.
//!
//! The model departs from the source formats in three places, each to remove a value the
//! caller would otherwise have to know to distrust:
//!
//! - Missing editing metadata is `None` rather than a record of sentinels. Both formats can
//!   leave it out: PBF files written with `omitmeta`, and XML exported without the history.
//! - A node with no position is `None` rather than a pair of `NaN`. Only change files
//!   produce one, for a node being deleted.
//! - Tag values are strings, which is all either format can encode.

use time::OffsetDateTime;

/// The tags of an element: free-form key/value pairs, kept in the order the file wrote them.
///
/// A sequence rather than a hash map, because the median element carries two or three tags.
/// Hashing a key costs more than walking three pairs, and a map is two allocations per
/// element where this is one. Reading a file of any size should not build these at all --
/// [`pbf`](crate::pbf) hands out borrowed tags that allocate nothing -- but the XML reader
/// and every owned entity pay for one, so the constant matters.
#[derive(Debug, Clone, Default, Eq)]
pub struct Tags(Vec<(String, String)>);

impl Tags {
    /// Creates an empty set of tags.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the value of a key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.as_str())
    }

    /// Whether a key is present.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Adds a pair, replacing the value if the key is already present.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(pair) => pair.1 = value.into(),
            None => self.0.push((key, value.into())),
        }
    }

    /// Returns the pairs, in the order the file wrote them.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// The number of pairs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the element carries no tags, which most nodes do not.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Compares tags as a mapping rather than as a sequence: the same pairs written in a
/// different order are the same tags, and the two formats do not agree on an order.
impl PartialEq for Tags {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}

/// Collects pairs that are already unique, which is what both formats encode: a key repeated
/// within one element is not something either can express. Skipping the scan that
/// [`Tags::insert`] does for its own callers makes this linear rather than quadratic.
impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for Tags {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(pairs: I) -> Self {
        let pairs = pairs.into_iter();
        let mut tags = Vec::with_capacity(pairs.size_hint().0);
        tags.extend(pairs.map(|(key, value)| (key.into(), value.into())));
        Tags(tags)
    }
}

/// A position in the coordinate reference system of the file, which is always WGS 84.
pub type Coord = geo::Coord<f64>;

/// Anything an OpenStreetMap file can hold.
#[derive(Debug, Clone, PartialEq)]
pub enum Entity {
    /// The description of the file itself.
    Header(Header),
    /// The area the file covers.
    Bound(Bound),
    /// A point.
    Node(Node),
    /// An ordered sequence of nodes.
    Way(Way),
    /// A set of members that carry a role.
    Relation(Relation),
}

impl Entity {
    /// Returns the identifier of the element, or `None` for the two entities that describe
    /// the file rather than a feature of the map.
    #[must_use]
    pub fn id(&self) -> Option<i64> {
        match self {
            Entity::Node(node) => Some(node.id),
            Entity::Way(way) => Some(way.id),
            Entity::Relation(relation) => Some(relation.id),
            Entity::Header(_) | Entity::Bound(_) => None,
        }
    }

    /// Returns the tags of the element, or `None` as with [`Entity::id`].
    #[must_use]
    pub fn tags(&self) -> Option<&Tags> {
        match self {
            Entity::Node(node) => Some(&node.tags),
            Entity::Way(way) => Some(&way.tags),
            Entity::Relation(relation) => Some(&relation.tags),
            Entity::Header(_) | Entity::Bound(_) => None,
        }
    }

    /// Returns the editing metadata of the element, absent from a file that carries none.
    #[must_use]
    pub fn info(&self) -> Option<&Info> {
        match self {
            Entity::Node(node) => node.info.as_ref(),
            Entity::Way(way) => way.info.as_ref(),
            Entity::Relation(relation) => relation.info.as_ref(),
            Entity::Header(_) | Entity::Bound(_) => None,
        }
    }
}

/// A point of the map, and the anchor every other geometry is built from.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// The identifier of the node.
    pub id: i64,
    /// The editing metadata, absent from a file that carries none.
    pub info: Option<Info>,
    /// The tags of the node. Most nodes carry none: they are there to give a way its shape.
    pub tags: Tags,
    /// The position of the node, absent only for a node a change file deletes.
    pub coord: Option<Coord>,
}

/// An ordered sequence of nodes, forming a line or, when it closes, an area.
#[derive(Debug, Clone, PartialEq)]
pub struct Way {
    /// The identifier of the way.
    pub id: i64,
    /// The editing metadata, absent from a file that carries none.
    pub info: Option<Info>,
    /// The tags of the way.
    pub tags: Tags,
    /// The nodes of the way, in order, named by identifier. A file is not required to
    /// contain them.
    pub refs: Vec<i64>,
}

/// A set of members, each carrying a role that says what it contributes.
#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    /// The identifier of the relation.
    pub id: i64,
    /// The editing metadata, absent from a file that carries none.
    pub info: Option<Info>,
    /// The tags of the relation, which say what kind of relation it is.
    pub tags: Tags,
    /// The members of the relation, in order.
    pub members: Vec<Member>,
}

/// A member of a relation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The identifier of the referenced entity.
    pub reference: i64,
    /// The kind of entity referenced.
    pub kind: MemberKind,
    /// What the member contributes to the relation, e.g. `outer` for a ring of a
    /// multipolygon. May be empty.
    pub role: String,
}

/// The kind of entity a relation member references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemberKind {
    /// The member is a node.
    Node,
    /// The member is a way.
    Way,
    /// The member is a relation.
    Relation,
}

/// The editing metadata of an element: who changed it, when, and as part of which changeset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The version of the element, incremented by every edit.
    pub version: i32,
    /// When the version was created. A file may carry the rest of the metadata without it.
    pub timestamp: Option<OffsetDateTime>,
    /// The changeset the edit belongs to.
    pub changeset: i64,
    /// The identifier of the user who made the edit.
    pub uid: i32,
}

/// The description of a file: where it came from and how far its replication has run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Header {
    /// The sequence number of the replication state the file was cut from.
    pub replication_sequence_number: Option<i64>,
    /// The timestamp of that replication state.
    pub replication_timestamp: Option<OffsetDateTime>,
    /// The replication server the file can be updated from.
    pub replication_url: Option<String>,
    /// The source of the data.
    pub source: Option<String>,
    /// The program that wrote the file.
    pub writing_program: Option<String>,
}

/// The area a file covers, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bound {
    /// The northern edge.
    pub max_lat: f64,
    /// The eastern edge.
    pub max_lon: f64,
    /// The southern edge.
    pub min_lat: f64,
    /// The western edge.
    pub min_lon: f64,
}

/// A group of entities a change file creates, modifies or deletes together.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// What the change does to its entities.
    pub kind: ChangeKind,
    /// The entities the change applies to.
    pub entities: Vec<Entity>,
}

/// What a change does to its entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    /// The entities are new.
    Create,
    /// The entities replace earlier versions of themselves.
    Modify,
    /// The entities are removed.
    Delete,
}

/// How far the replication of a dataset has run, as published by a replication server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    /// The sequence number of the state, which names its replication files.
    pub sequence_number: u64,
    /// The instant the state was cut.
    pub timestamp: OffsetDateTime,
}
