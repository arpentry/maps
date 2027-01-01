//! Reading a collection in place.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use arpentry_index::{Entry, PackedRTree, Rect};
use arpentry_store::Mapped;
use geo::Geometry;
use rayon::prelude::*;

use crate::CollectionError;
use crate::codec::Record;
use crate::feature::{Feature, Tags, ValueRef, Zooms};
use crate::grid;
use crate::header::Header;
use crate::publish;

/// The files of a collection, and what each one begins or ends with.
pub(crate) const FEATURES: &str = "features";
pub(crate) const INDEX: &str = "index";
pub(crate) const IDS: &str = "ids";
pub(crate) const HEADER: &str = "header.json";

/// What `features` ends with: after the records, the offset of each of them and of the end
/// of the last, then this magic, the version of the layout and the number of records.
pub(crate) const FEATURES_MAGIC: [u8; 4] = *b"BMPF";
pub(crate) const FEATURES_VERSION: u32 = 1;
pub(crate) const FOOTER_BYTES: usize = 16;

/// Bytes per entry of `ids`: an identifier and the position of its record, both `u64`.
pub(crate) const ID_BYTES: usize = 16;

/// A set of stored features that can be read by area.
///
/// A collection is a directory: its features in storage order, a packed tree over their
/// envelopes, their identifiers sorted, and a header. All of it is mapped and read in
/// place, so opening one costs the same whatever its size, and any number of threads can
/// read it at once.
///
/// Once open, nothing fails. Everything that could be wrong with the files is checked by
/// [`open`](Self::open), and a record that is damaged anyway reads as less rather than as
/// an error or a panic.
pub struct Collection {
    path: PathBuf,
    header: Header,
    records: Mapped,
    /// Where the table of record offsets starts in `records`.
    offsets: usize,
    count: usize,
    index: PackedRTree<Mapped>,
    ids: Mapped,
}

impl Collection {
    /// Opens the collection at a path in a data directory.
    ///
    /// # Errors
    ///
    /// [`CollectionError::NotFound`] if there is none, [`CollectionError::Corrupt`] if its
    /// files are not a collection this version can read, and [`CollectionError::Io`] if they
    /// cannot be read.
    pub fn open(path: &Path) -> Result<Self, CollectionError> {
        // A writer may publish between the moment the name is resolved and the moment the
        // files are opened, and remove the generation that was resolved. Resolving again
        // finds the one that replaced it.
        let mut attempts = 0;
        loop {
            let resolved = publish::resolve(path)?;
            match Self::read(path, &resolved) {
                Err(CollectionError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                    attempts += 1;
                    if attempts > 3 {
                        return Err(CollectionError::corrupt(
                            path,
                            "a file is missing, or this is a directory of something else",
                        ));
                    }
                }
                result => return result,
            }
        }
    }

    /// Reads the files in `directory` as the collection at `path`.
    pub(crate) fn read(path: &Path, directory: &Path) -> Result<Self, CollectionError> {
        let corrupt = |detail: &str| CollectionError::corrupt(path, detail);
        let header: Header = serde_json::from_slice(&fs::read(directory.join(HEADER))?)
            .map_err(|error| corrupt(&format!("header.json: {error}")))?;
        let count = usize::try_from(header.count).map_err(|_| corrupt("too many features"))?;
        if !header.keys.is_sorted() {
            return Err(corrupt("the keys of header.json are not sorted"));
        }

        let records = Mapped::open(&directory.join(FEATURES))?;
        let offsets = check_features(&records, count).map_err(|detail| corrupt(&detail))?;

        let index = PackedRTree::new(Mapped::open(&directory.join(INDEX))?)
            .ok_or_else(|| corrupt("the index is not a packed tree"))?;
        if index.len() != count {
            return Err(corrupt("the index and the header count differently"));
        }

        let ids = Mapped::open(&directory.join(IDS))?;
        if ids.len() != count * ID_BYTES {
            return Err(corrupt("the identifiers and the header count differently"));
        }

        Ok(Self {
            path: path.to_owned(),
            header,
            records,
            offsets,
            count,
            index,
            ids,
        })
    }

    /// Every feature whose envelope meets `area` and whose zooms meet `zooms`, in storage
    /// order.
    ///
    /// Exact on envelopes, not on geometries: a feature whose envelope meets the area but
    /// whose shape does not is returned too. Callers clip. The envelope is compared as it
    /// is stored, on the grid, so the answer is the one a scan over every envelope gives.
    pub fn query(&self, area: Rect, zooms: Zooms) -> impl Iterator<Item = FeatureRef<'_>> {
        self.index
            .search(grid::query(area, zooms))
            .map(move |position| self.feature(position))
    }

    /// Every feature, in storage order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = FeatureRef<'_>> {
        (0..self.count).map(move |position| self.feature(position))
    }

    /// Every feature, split across threads. The same features as [`iter`](Self::iter);
    /// an ordered collect puts them back in storage order.
    #[must_use]
    pub fn par_iter(&self) -> impl IndexedParallelIterator<Item = FeatureRef<'_>> {
        (0..self.count)
            .into_par_iter()
            .map(move |position| self.feature(position))
    }

    /// The feature with an identifier, or `None` when there is none.
    #[must_use]
    pub fn get(&self, id: u64) -> Option<FeatureRef<'_>> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = low + (high - low) / 2;
            let (stored, position) = self.id_entry(middle);
            match stored.cmp(&id) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => {
                    return usize::try_from(position)
                        .ok()
                        .filter(|position| *position < self.count)
                        .map(|position| self.feature(position));
                }
            }
        }
        None
    }

    /// The key of this collection's tags with a name, or `None` when no feature of the
    /// collection has such a tag.
    ///
    /// For whoever asks many features for the same tags: [`FeatureRef::get`] finds the key
    /// among the collection's on every call, and this finds it once.
    #[must_use]
    pub fn key(&self, name: &str) -> Option<Key> {
        key_of(&self.header.keys, name)
    }

    /// What the collection says about itself.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The name of the collection.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.header.name
    }

    /// The path the collection was opened at.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The number of features.
    #[must_use]
    pub fn len(&self) -> usize {
        self.count
    }

    /// Whether the collection holds no features.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The feature at a position in storage order, which is below the count.
    fn feature(&self, position: usize) -> FeatureRef<'_> {
        let bytes = self
            .offset(position)
            .zip(self.offset(position + 1))
            .and_then(|(start, end)| self.records.get(start..end))
            .unwrap_or_default();
        FeatureRef {
            record: Record::parse(bytes),
            keys: &self.header.keys,
            entry: self
                .index
                .get(position)
                .unwrap_or(Entry::new([0; 2], [0; 2], 0..0)),
        }
    }

    fn offset(&self, position: usize) -> Option<usize> {
        let at = self.offsets + position * 8;
        let bytes = self.records.get(at..at + 8)?;
        usize::try_from(u64::from_le_bytes(bytes.try_into().ok()?)).ok()
    }

    fn id_entry(&self, index: usize) -> (u64, u64) {
        let at = index * ID_BYTES;
        let read = |at: usize| {
            u64::from_le_bytes(
                self.ids[at..at + 8]
                    .try_into()
                    .expect("eight bytes are eight bytes"),
            )
        };
        (read(at), read(at + 8))
    }
}

/// Checks the end of `features` and returns where its offsets start.
fn check_features(records: &[u8], count: usize) -> Result<usize, String> {
    let length = records.len();
    let footer = length
        .checked_sub(FOOTER_BYTES)
        .map(|start| &records[start..])
        .ok_or("features is too short to be a collection's")?;
    if footer[..4] != FEATURES_MAGIC || footer[4..8] != FEATURES_VERSION.to_le_bytes() {
        return Err("features was written by another version, or is not a collection's".into());
    }
    let stored = u64::from_le_bytes(footer[8..16].try_into().unwrap_or_default());
    if usize::try_from(stored).ok() != Some(count) {
        return Err("features and the header count differently".into());
    }
    let table = (count + 1)
        .checked_mul(8)
        .and_then(|table| (length - FOOTER_BYTES).checked_sub(table))
        .ok_or("features is too short for its table of offsets")?;
    let read = |at: usize| u64::from_le_bytes(records[at..at + 8].try_into().unwrap_or_default());
    if read(table) != 0 || read(table + count * 8) > table as u64 {
        return Err("the offsets of features point outside it".into());
    }
    Ok(table)
}

impl std::fmt::Debug for Collection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Collection")
            .field("path", &self.path)
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

/// A key of one collection's tags, found by name with [`Collection::key`].
///
/// It names the key to the features of that collection and to no others: asked of a
/// feature of another collection, it reads whichever tag that collection numbered alike.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Key(u32);

/// The key with a name among a collection's, which are sorted: one the collection does
/// not have is refused without looking at a feature.
fn key_of(keys: &[String], name: &str) -> Option<Key> {
    let position = keys
        .binary_search_by(|stored| stored.as_str().cmp(name))
        .ok()?;
    u32::try_from(position).ok().map(Key)
}

/// A stored feature, read in place.
///
/// It borrows from the collection's bytes: reading a tag copies nothing, and the geometry
/// is decoded only when it is asked for. [`to_owned`](Self::to_owned) copies it into a
/// [`Feature`], which is what a recipe returns.
#[derive(Clone, Copy)]
pub struct FeatureRef<'a> {
    record: Record<'a>,
    keys: &'a [String],
    entry: Entry,
}

impl<'a> FeatureRef<'a> {
    /// The identifier the feature was stored under.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.record.id
    }

    /// The zooms the feature may be drawn at.
    #[must_use]
    pub fn zooms(&self) -> Zooms {
        self.record.zooms
    }

    /// The value of a tag.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<ValueRef<'a>> {
        self.value(key_of(self.keys, key)?)
    }

    /// The value of the tag with a key of this feature's collection.
    #[must_use]
    pub fn value(&self, key: Key) -> Option<ValueRef<'a>> {
        self.record.tags().value_of(key.0)
    }

    /// The tags by key, in the order they were stored: every tag in one pass, for whoever
    /// wants several of them.
    pub fn keyed(&self) -> impl Iterator<Item = (Key, ValueRef<'a>)> + use<'a> {
        self.record.tags().map(|(key, value)| (Key(key), value))
    }

    /// Whether a tag is present.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// The tags, in the order they were stored.
    pub fn tags(&self) -> impl Iterator<Item = (&'a str, ValueRef<'a>)> + use<'a> {
        let keys = self.keys;
        self.record
            .tags()
            .map(move |(key, value)| (keys.get(key as usize).map_or("", String::as_str), value))
    }

    /// The geometry, in metres.
    #[must_use]
    pub fn geometry(&self) -> Geometry<f64> {
        self.record.geometry()
    }

    /// The kind of the geometry, as GeoJSON and the style specification name it:
    /// `Point`, `LineString`, `Polygon` or one of their multi forms.
    #[must_use]
    pub fn geometry_type(&self) -> &'static str {
        self.record.kind.map_or("Unknown", |kind| kind.name())
    }

    /// The envelope of the geometry, in metres, as the index holds it: without decoding
    /// the geometry.
    #[must_use]
    pub fn envelope(&self) -> Rect {
        grid::rect(&self.entry)
    }

    /// The feature, copied out of the collection.
    #[must_use]
    pub fn to_owned(&self) -> Feature {
        Feature {
            zooms: self.zooms(),
            tags: self
                .tags()
                .map(|(key, value)| (key, value.to_owned()))
                .collect::<Tags>(),
            geometry: self.geometry(),
        }
    }
}

impl std::fmt::Debug for FeatureRef<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FeatureRef")
            .field("id", &self.id())
            .field("zooms", &self.zooms())
            .field("tags", &self.tags().collect::<Vec<_>>())
            .field("geometry", &self.geometry_type())
            .finish()
    }
}
