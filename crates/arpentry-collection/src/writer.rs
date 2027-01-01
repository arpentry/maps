//! Writing a collection.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use arpentry_index::{Entry, hilbert, pack};
use arpentry_store::Mapped;
use rayon::prelude::*;

use crate::CollectionError;
use crate::codec::{self, Kind, Shape, Snapped};
use crate::collection::{
    Collection, FEATURES, FEATURES_MAGIC, FEATURES_VERSION, HEADER, IDS, INDEX,
};
use crate::feature::{Feature, Zooms};
use crate::grid::from_grid;
use crate::header::{self, Header, Provenance};
use crate::mercator;
use crate::publish::{self, Staging};

/// Where records wait, in the order they were added, until they are sorted.
const UNSORTED: &str = "unsorted";

/// Builds a collection, and publishes it whole.
///
/// Features are added in any order, from any source, each under an identifier the caller
/// chose. [`finish`](Self::finish) sorts them into storage order, indexes them and renames
/// the result into place, so that the collection appears whole or not at all: a writer
/// dropped before it finishes leaves nothing behind, and a reader of the collection it
/// replaces never sees a part of either.
///
/// Storage order is the writer's decision and is deterministic: features are sorted by the
/// Hilbert key of their envelope's centre, and then by identifier. The same features
/// therefore come out in the same order however they went in, and neighbours on the ground
/// are neighbours on disk.
///
/// Most of what adding a feature costs is its own: snapping its geometry to the grid and
/// encoding it. A writer with many features to take and many cores to take them with hands
/// out [encoders](Self::encoder), which do that work on any thread into a [`Batch`], and
/// [appends](Self::append) the batches, which is then little more than a copy.
#[derive(Debug)]
pub struct CollectionWriter {
    target: PathBuf,
    name: String,
    generation: String,
    staging: Staging,
    unsorted: BufWriter<File>,
    written: u64,
    pending: Vec<Pending>,
    keys: Arc<Keys>,
    kinds: [bool; Kind::ALL.len()],
    zooms: Option<Zooms>,
    envelope: Option<Entry>,
    /// What [`add`](Self::add) encodes with, and into.
    encoder: Encoder,
    batch: Batch,
}

/// The number each key of a collection being written was first given, which is what a
/// record is written with until the collection is finished and its keys are sorted. Shared
/// by the writer and its encoders, on whatever threads they are.
#[derive(Debug, Default)]
struct Keys(RwLock<HashMap<String, u32>>);

impl Keys {
    /// The number a key is written with, given the first time it is seen.
    fn number(&self, key: &str) -> u32 {
        if let Some(number) = self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
        {
            return *number;
        }
        let mut numbers = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let next = u32::try_from(numbers.len()).expect("fewer than four billion keys");
        *numbers.entry(key.to_owned()).or_insert(next)
    }
}

/// Encodes features into the records of one [`CollectionWriter`], on any thread: each
/// thread takes a clone.
#[derive(Debug, Clone)]
pub struct Encoder {
    keys: Arc<Keys>,
    /// The numbers this encoder has already asked for, so that a key met a billion times
    /// is asked of the shared table once.
    known: HashMap<String, u32>,
    scratch: Vec<u8>,
}

/// Records encoded for one [`CollectionWriter`], waiting to be appended to it.
#[derive(Debug)]
pub struct Batch {
    keys: Arc<Keys>,
    /// The records end to end, and where each ends, with what the writer keeps of it.
    records: Vec<u8>,
    encoded: Vec<Encoded>,
}

/// What the writer keeps of an encoded record.
#[derive(Clone, Copy, Debug)]
struct Encoded {
    end: usize,
    id: u64,
    entry: Entry,
    kind: Kind,
    zooms: Zooms,
}

impl Batch {
    /// The number of records waiting.
    #[must_use]
    pub fn len(&self) -> usize {
        self.encoded.len()
    }

    /// Whether no record is waiting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.encoded.is_empty()
    }

    /// Forgets the records, and keeps the room they took for the next ones.
    pub fn clear(&mut self) {
        self.records.clear();
        self.encoded.clear();
    }
}

impl Encoder {
    /// A batch to encode into, empty.
    #[must_use]
    pub fn batch(&self) -> Batch {
        Batch {
            keys: Arc::clone(&self.keys),
            records: Vec::new(),
            encoded: Vec::new(),
        }
    }

    /// Encodes a feature under an identifier at the end of a batch.
    ///
    /// A feature whose geometry has no coordinates, or none left once they are snapped to
    /// the grid, is not stored: it would meet no area and could never be read back by one.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] if the geometry is a collection of geometries, which
    /// a feature cannot be, if the record is larger than four gigabytes, or if the batch is
    /// another writer's.
    pub fn encode(&mut self, id: u64, feature: &Feature, batch: &mut Batch) -> io::Result<()> {
        let invalid = |reason: String| io::Error::new(io::ErrorKind::InvalidInput, reason);
        if !Arc::ptr_eq(&self.keys, &batch.keys) {
            return Err(invalid("the batch is another collection's".to_owned()));
        }
        let shape = match Shape::snap(&feature.geometry) {
            Snapped::Shape(shape) => shape,
            Snapped::Empty => return Ok(()),
            Snapped::Collection => {
                return Err(invalid(format!(
                    "feature {id} is a geometry collection, which a collection cannot store"
                )));
            }
        };
        let mut tags = Vec::with_capacity(feature.tags.len());
        for (key, value) in feature.tags.iter() {
            let number = if let Some(number) = self.known.get(key) {
                *number
            } else {
                let number = self.keys.number(key);
                self.known.insert(key.to_owned(), number);
                number
            };
            tags.push((number, value.as_ref()));
        }
        let start = batch.records.len();
        codec::encode_record(
            id,
            feature.zooms,
            &shape,
            tags.into_iter(),
            &mut self.scratch,
            &mut batch.records,
        );
        if u32::try_from(batch.records.len() - start).is_err() {
            batch.records.truncate(start);
            return Err(invalid(format!(
                "feature {id} is larger than four gigabytes"
            )));
        }
        batch.encoded.push(Encoded {
            end: batch.records.len(),
            id,
            entry: shape.envelope(feature.zooms),
            kind: shape.kind(),
            zooms: feature.zooms,
        });
        Ok(())
    }
}

/// A record waiting to be sorted: where it lies among the unsorted ones, the key it is
/// sorted by, and its envelope.
#[derive(Clone, Copy, Debug)]
struct Pending {
    order: u64,
    id: u64,
    offset: u64,
    length: u32,
    entry: Entry,
}

impl CollectionWriter {
    /// Starts a collection that will be published at `path`, a directory in a data
    /// directory named after the collection. The data directory is created if needed.
    ///
    /// # Errors
    ///
    /// [`CollectionError::InvalidName`] if the last component of the path is not a
    /// collection name, and [`CollectionError::Io`] if the staging directory beside it
    /// cannot be created.
    pub fn create(path: &Path) -> Result<Self, CollectionError> {
        let name = publish::name_of(path)?;
        let generation = header::generation();
        let staging = Staging::create(path, &name, &generation)?;
        let unsorted = BufWriter::new(File::create(staging.path().join(UNSORTED))?);
        let keys = Arc::new(Keys::default());
        let encoder = Encoder {
            keys: Arc::clone(&keys),
            known: HashMap::new(),
            scratch: Vec::new(),
        };
        Ok(Self {
            target: path.to_owned(),
            name,
            generation,
            staging,
            unsorted,
            written: 0,
            pending: Vec::new(),
            kinds: [false; Kind::ALL.len()],
            zooms: None,
            envelope: None,
            batch: encoder.batch(),
            encoder,
            keys,
        })
    }

    /// An encoder of this collection's records, to clone for each thread that encodes.
    #[must_use]
    pub fn encoder(&self) -> Encoder {
        self.encoder.clone()
    }

    /// Adds a feature under an identifier. Features can be added in any order.
    ///
    /// A feature whose geometry has no coordinates, or none left once they are snapped to
    /// the grid, is not stored: it would meet no area and could never be read back by one.
    ///
    /// # Errors
    ///
    /// Fails if the feature cannot be written, or with [`io::ErrorKind::InvalidInput`] if
    /// its geometry is a collection of geometries, which a feature cannot be.
    pub fn add(&mut self, id: u64, feature: &Feature) -> io::Result<()> {
        let mut batch = std::mem::replace(&mut self.batch, self.encoder.batch());
        batch.clear();
        let added = self
            .encoder
            .encode(id, feature, &mut batch)
            .and_then(|()| self.append(&batch, 0));
        self.batch = batch;
        added
    }

    /// Adds the records of a batch one of this writer's [encoders](Self::encoder) encoded,
    /// each under the identifier it was encoded with plus `base`.
    ///
    /// The base is for records encoded before their identifiers are known: features
    /// numbered in the order they are appended in are encoded, on the threads that have
    /// them, under their position in their batch, and the thread that appends adds how many
    /// came before.
    ///
    /// # Errors
    ///
    /// Fails if the records cannot be written, or with [`io::ErrorKind::InvalidInput`] if
    /// the batch is another writer's.
    pub fn append(&mut self, batch: &Batch, base: u64) -> io::Result<()> {
        if !Arc::ptr_eq(&self.keys, &batch.keys) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the batch is another collection's",
            ));
        }
        self.pending.reserve(batch.encoded.len());
        let mut start = 0;
        for encoded in &batch.encoded {
            let id = encoded.id + base;
            // A record begins with its identifier, which is all the base changes of it.
            let record = &batch.records[start..encoded.end];
            self.unsorted.write_all(&id.to_le_bytes())?;
            self.unsorted.write_all(&record[8..])?;
            start = encoded.end;

            let length = record.len() as u64;
            self.pending.push(Pending {
                order: order(&encoded.entry),
                id,
                offset: self.written,
                // An encoder refuses a record of four gigabytes.
                length: u32::try_from(length).unwrap_or(u32::MAX),
                entry: encoded.entry,
            });
            self.written += length;
            self.kinds[Kind::ALL
                .iter()
                .position(|kind| *kind == encoded.kind)
                .unwrap_or_default()] = true;
            self.zooms = Some(
                self.zooms
                    .map_or(encoded.zooms, |zooms| zooms.union(encoded.zooms)),
            );
            self.envelope = Some(
                self.envelope
                    .map_or(encoded.entry, |envelope| cover(envelope, encoded.entry)),
            );
        }
        Ok(())
    }

    /// Sorts, indexes and publishes the collection, and opens it.
    ///
    /// `provenance` records what wrote the collection, for a recipe; an importer gives
    /// none.
    ///
    /// # Errors
    ///
    /// [`CollectionError::DuplicateId`] if two features were added under one identifier,
    /// in which case nothing is published, and [`CollectionError::Io`] if the files cannot
    /// be written.
    pub fn finish(self, provenance: Option<Provenance>) -> Result<Collection, CollectionError> {
        let pool = rayon::ThreadPoolBuilder::new()
            .stack_size(SORTING_STACK)
            .build()
            .map_err(io::Error::other)?;
        pool.install(|| self.publish(provenance))
    }

    /// What [`finish`](Self::finish) does, on the threads it is called from.
    fn publish(mut self, provenance: Option<Provenance>) -> Result<Collection, CollectionError> {
        self.unsorted.flush()?;
        let directory = self.staging.path();

        // Identifiers first: a duplicate is found before anything is written.
        let mut ids: Vec<(u64, u64)> = Vec::new();
        self.pending
            .par_sort_unstable_by_key(|pending| (pending.order, pending.id));
        ids.par_extend(
            self.pending
                .par_iter()
                .enumerate()
                .map(|(position, pending)| (pending.id, position as u64)),
        );
        ids.par_sort_unstable();
        if let Some(pair) = ids.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            return Err(CollectionError::DuplicateId(pair[0].0));
        }

        // The keys are stored sorted, so that a reader finds one by searching.
        let mut sorted: Vec<(String, u32)> = self
            .keys
            .0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .collect();
        sorted.sort_unstable();
        let mut renumbered = vec![0u32; sorted.len()];
        for (position, (_, first)) in sorted.iter().enumerate() {
            // Every key was first given a u32, so its position among them fits in one.
            renumbered[*first as usize] = u32::try_from(position).unwrap_or(u32::MAX);
        }
        let keys: Vec<String> = sorted.into_iter().map(|(key, _)| key).collect();

        // The three files are written side by side: none reads another.
        let pending = &self.pending;
        let (features, (index, identifiers)) = rayon::join(
            || write_features(pending, directory, &renumbered),
            || {
                rayon::join(
                    || {
                        let mut index = BufWriter::new(File::create(directory.join(INDEX))?);
                        pack(pending.iter().map(|pending| pending.entry), &mut index)?;
                        finish_file(index)
                    },
                    || {
                        let mut file = BufWriter::new(File::create(directory.join(IDS))?);
                        for (id, position) in &ids {
                            file.write_all(&id.to_le_bytes())?;
                            file.write_all(&position.to_le_bytes())?;
                        }
                        finish_file(file)
                    },
                )
            },
        );
        features?;
        index?;
        identifiers?;

        let header = Header {
            name: self.name.clone(),
            count: self.pending.len() as u64,
            bounds: self.envelope.map(|envelope| degrees(&envelope)),
            zooms: self.zooms.map(|zooms| [zooms.min(), zooms.end()]),
            keys,
            geometry: {
                let mut names: Vec<String> = Kind::ALL
                    .iter()
                    .zip(self.kinds)
                    .filter(|(_, present)| *present)
                    .map(|(kind, _)| kind.name().to_owned())
                    .collect();
                names.sort_unstable();
                names
            },
            generation: self.generation.clone(),
            provenance,
        };
        let mut header_file = BufWriter::new(File::create(directory.join(HEADER))?);
        serde_json::to_writer_pretty(&mut header_file, &header).map_err(io::Error::from)?;
        header_file.write_all(b"\n")?;
        finish_file(header_file)?;

        fs::remove_file(directory.join(UNSORTED))?;
        // Opened before it is published, so that a collection that cannot be read never
        // replaces one that can. The files are the ones the name will point at: publishing
        // renames a link, not them.
        let collection = Collection::read(&self.target, directory)?;
        self.staging.publish(&self.target, &self.name)?;
        Ok(collection)
    }
}

/// The stack of a thread that sorts the records. The parallel sort halves its slice on two
/// threads at each step, and a thread waiting for its other half takes up whatever sort is
/// queued, inside the one it has, so how deep its stack goes grows with the collection and
/// with how unevenly its keys split: at 2.8 billion areas, the planet's of Overture, the
/// two megabytes a thread has by default were overrun, where 2.7 billion had passed. The
/// memory is taken only as far as a stack goes.
const SORTING_STACK: usize = 256 << 20;

/// How many records are renumbered before any of them is written: what is held in memory
/// at once, some tens of megabytes of them.
const BLOCK: usize = 1 << 18;

/// How many records one core renumbers at a time.
const SLICE: usize = 1 << 12;

/// Writes the records in storage order, then the table of where each starts.
///
/// Giving a record its final key numbers is most of the work and each record's own, so a
/// block of records is renumbered on every core and then written in order: the file is the
/// one a single thread would write.
fn write_features(pending: &[Pending], directory: &Path, renumbered: &[u32]) -> io::Result<()> {
    let unsorted = Mapped::open(&directory.join(UNSORTED))?;
    let mut out = BufWriter::new(File::create(directory.join(FEATURES))?);
    let mut offsets: Vec<u64> = Vec::with_capacity(pending.len() + 1);
    let mut offset = 0u64;
    for block in pending.chunks(BLOCK) {
        // Each slice's records end to end, and where each ends among them.
        let slices: Vec<(Vec<u8>, Vec<usize>)> = block
            .par_chunks(SLICE)
            .map(|slice| {
                let (mut records, mut ends) = (Vec::new(), Vec::with_capacity(slice.len()));
                let mut scratch = Vec::new();
                for pending in slice {
                    let start = usize::try_from(pending.offset).map_err(too_large)?;
                    let record = &unsorted[start..start + pending.length as usize];
                    codec::renumber(record, renumbered, &mut scratch, &mut records);
                    ends.push(records.len());
                }
                Ok((records, ends))
            })
            .collect::<io::Result<_>>()?;
        for (records, ends) in slices {
            out.write_all(&records)?;
            let mut start = 0;
            for end in ends {
                offsets.push(offset + start as u64);
                start = end;
            }
            offset += records.len() as u64;
        }
    }
    offsets.push(offset);
    // The table is aligned to eight bytes, which costs at most seven.
    let padding = (8 - offset % 8) % 8;
    out.write_all(&[0; 8][..usize::try_from(padding).map_err(too_large)?])?;
    for offset in &offsets {
        out.write_all(&offset.to_le_bytes())?;
    }
    out.write_all(&FEATURES_MAGIC)?;
    out.write_all(&FEATURES_VERSION.to_le_bytes())?;
    out.write_all(&(pending.len() as u64).to_le_bytes())?;
    finish_file(out)
}

/// Flushes a file and makes it durable, so that a published collection survives the
/// machine and not only the process.
fn finish_file(mut writer: BufWriter<File>) -> io::Result<()> {
    writer.flush()?;
    writer.get_ref().sync_all()
}

fn too_large(_: std::num::TryFromIntError) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "the collection is larger than this machine can address",
    )
}

/// The key a feature is sorted by: the Hilbert key of its envelope's centre.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the centre of two i32 is an i32, moved into the u32 range by adding 2^31"
)]
fn order(entry: &Entry) -> u64 {
    let centre =
        |min: i32, max: i32| (i64::midpoint(i64::from(min), i64::from(max)) + (1 << 31)) as u32;
    hilbert(
        centre(entry.min[0], entry.max[0]),
        centre(entry.min[1], entry.max[1]),
    )
}

fn cover(a: Entry, b: Entry) -> Entry {
    Entry::new(
        [a.min[0].min(b.min[0]), a.min[1].min(b.min[1])],
        [a.max[0].max(b.max[0]), a.max[1].max(b.max[1])],
        a.levels[0].min(b.levels[0])..a.levels[1].max(b.levels[1]),
    )
}

/// West, south, east and north of an envelope, in degrees.
fn degrees(envelope: &Entry) -> [f64; 4] {
    let [west, south] =
        mercator::to_degrees(from_grid(envelope.min[0]), from_grid(envelope.min[1]));
    let [east, north] =
        mercator::to_degrees(from_grid(envelope.max[0]), from_grid(envelope.max[1]));
    [west, south, east, north]
}
