//! Building the collections a set of recipes describes, and only the stale ones.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use arpentry_collection::{
    Collection, CollectionError, CollectionWriter, Feature, Provenance, Zooms, check_name,
};
use arpentry_pmtiles::{TileCoord, TileId};
use rayon::prelude::*;

use crate::clip::clip;
use crate::recipes::{Batch, PartitionFn, Probes, Recipe, Recipes, Shape, Stored};
use crate::region::Regions;
use crate::tile;

/// The deepest zoom a partition may run at: an output's identifier is its tile's shifted
/// left by 24, and the tile identifiers of deeper zooms do not leave room for that.
const DEEPEST: u8 = 18;

/// The most features one tile of a partition may return, so that its outputs' identifiers
/// fit below the next tile's.
const PER_TILE: usize = 1 << 24;

/// What `derive` is asked to do beyond bringing stale collections up to date.
#[derive(Clone, Debug, Default)]
pub struct DeriveOptions {
    /// Recipes to rebuild whether or not they are stale, with everything that depends on
    /// them. For a recipe written in code whose function changed but whose version did not.
    pub force: Vec<String>,
    /// The collections wanted, each with the collections it is built from; when empty,
    /// every collection the recipes describe. A recipe nothing wanted reads is left as it
    /// is, stale or not, and the summary does not name it. A collection no recipe writes,
    /// an import's, may be named, and asks for nothing.
    pub targets: Vec<String>,
}

/// A collection a recipe built.
#[derive(Clone, Debug)]
pub struct Built {
    pub name: String,
    pub features: u64,
    pub elapsed: Duration,
}

/// What `derive` did, recipe by recipe.
#[derive(Clone, Debug, Default)]
pub struct DeriveSummary {
    /// The collections rebuilt, in the order they were finished.
    pub built: Vec<Built>,
    /// The recipes whose collection was already up to date.
    pub fresh: Vec<String>,
    /// The recipes that failed, and why. Their old collection stays as it was.
    pub failed: Vec<(String, String)>,
    /// The recipes that did not run because something they read failed.
    pub blocked: Vec<String>,
}

impl DeriveSummary {
    /// Whether every stale recipe was rebuilt.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.failed.is_empty() && self.blocked.is_empty()
    }
}

/// One line, as the command line prints it.
impl fmt::Display for DeriveSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let built: Vec<String> = self
            .built
            .iter()
            .map(|built| {
                format!(
                    "{} ({} in {:.1} s)",
                    built.name,
                    built.features,
                    built.elapsed.as_secs_f64()
                )
            })
            .collect();
        write!(formatter, "built {}", self.built.len())?;
        if !built.is_empty() {
            write!(formatter, ": {}", built.join(", "))?;
        }
        write!(formatter, "; {} up to date", self.fresh.len())?;
        for (name, reason) in &self.failed {
            write!(formatter, "; {name} failed: {reason}")?;
        }
        if !self.blocked.is_empty() {
            write!(formatter, "; not run: {}", self.blocked.join(", "))?;
        }
        Ok(())
    }
}

/// What is wrong with a set of recipes, found before any of them runs.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DeriveError {
    #[error("two recipes write '{0}'")]
    Duplicate(String),

    #[error(
        "the recipe '{recipe}' reads '{input}', which no recipe writes and the data directory \
         does not hold: import it first"
    )]
    MissingInput { recipe: String, input: String },

    #[error("the recipe '{recipe}' reads '{input}', which cannot be opened: {error}")]
    UnreadableInput {
        recipe: String,
        input: String,
        #[source]
        error: CollectionError,
    },

    #[error("these recipes read one another in a cycle: {}", .0.join(", "))]
    Cycle(Vec<String>),

    #[error("the recipe '{recipe}' partitions at zoom {zoom}; the deepest is {DEEPEST}")]
    Deep { recipe: String, zoom: u8 },

    #[error("--force names '{0}', which no recipe writes")]
    UnknownForce(String),

    #[error("'{0}' is wanted, and no recipe writes it and no import wrote it")]
    UnknownTarget(String),

    #[error("the recipe '{recipe}': {error}")]
    Name {
        recipe: String,
        #[source]
        error: CollectionError,
    },
}

/// Why a recipe failed while it ran. Its old collection is left as it was.
#[derive(Debug, thiserror::Error)]
enum RecipeError {
    #[error(transparent)]
    Collection(#[from] CollectionError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("tile {0} returned more than 2^24 features")]
    Crowded(TileCoord),
}

/// Builds the collections the recipes describe, in `data`.
///
/// 1. **Checks the set**, and refuses a cycle, an input that is neither imported nor
///    written by a recipe, and two recipes writing one collection. Where the options name
///    targets, it keeps only the recipes they need.
/// 2. **Finds what is stale.** A recipe's collection is stale when it does not exist, when
///    its provenance names another version or other inputs, when an input's generation
///    differs from the one it records, or when an input is being rebuilt in this run.
/// 3. **Rebuilds** the stale ones in dependency order, independent ones at the same time.
///    Each new collection replaces the old one when it is complete. When a recipe fails,
///    its old collection stays, the recipes that depend on it do not run, and the rest go
///    on; the summary says which.
///
/// A second run over the same data therefore does nothing.
///
/// # Errors
///
/// A [`DeriveError`] when the set itself is wrong; nothing runs then. A recipe that fails
/// while it runs is reported in the summary, not as an error.
pub fn derive(
    recipes: &Recipes,
    data: &Path,
    options: &DeriveOptions,
) -> Result<DeriveSummary, DeriveError> {
    let list = &recipes.list;
    let mut order = check(list, data, options)?;
    if !options.targets.is_empty() {
        let wanted = wanted(list, data, &options.targets)?;
        order.retain(|index| wanted.contains(index));
    }
    let produced: HashMap<&str, usize> = list
        .iter()
        .enumerate()
        .map(|(index, recipe)| (recipe.name.as_str(), index))
        .collect();
    let dependencies = |index: usize| {
        list[index]
            .inputs
            .iter()
            .filter_map(|input| produced.get(input.as_str()).copied())
    };

    let mut state = vec![State::Pending; list.len()];
    let mut summary = DeriveSummary::default();
    for &index in &order {
        let recipe = &list[index];
        let outdated = options.force.contains(&recipe.name)
            || dependencies(index).any(|dependency| state[dependency] == State::Pending)
            || !fresh(recipe, data);
        if !outdated {
            state[index] = State::Done;
            summary.fresh.push(recipe.name.clone());
        }
    }

    // A recipe starts the moment everything it reads is done, and what it unblocks starts
    // the moment it finishes: a chain's levels follow one another without waiting for the
    // slowest of the other chains. Each recipe runs its features on every core already,
    // on threads of its own (`run`), so the recipes running side by side share the cores as
    // the system shares them between threads: none waits for another to be done.
    let (sender, receiver) = mpsc::channel::<(usize, Result<Built, String>)>();
    std::thread::scope(|scope| {
        let mut running = 0usize;
        loop {
            for &index in &order {
                if state[index] != State::Pending {
                    continue;
                }
                if dependencies(index).any(|dependency| state[dependency] == State::Failed) {
                    state[index] = State::Failed;
                    summary.blocked.push(list[index].name.clone());
                } else if dependencies(index).all(|dependency| state[dependency] == State::Done) {
                    state[index] = State::Running;
                    running += 1;
                    let sender = sender.clone();
                    scope.spawn(move || {
                        let outcome =
                            match catch_unwind(AssertUnwindSafe(|| run(&list[index], data))) {
                                Ok(outcome) => outcome.map_err(|error| error.to_string()),
                                Err(panic) => Err(panicked(&panic)),
                            };
                        // The receiver outlives every recipe, so this cannot fail.
                        let _ = sender.send((index, outcome));
                    });
                }
            }
            if running == 0 {
                break;
            }
            let Ok((index, outcome)) = receiver.recv() else {
                break;
            };
            running -= 1;
            match outcome {
                Ok(built) => {
                    state[index] = State::Done;
                    summary.built.push(built);
                }
                Err(reason) => {
                    state[index] = State::Failed;
                    summary.failed.push((list[index].name.clone(), reason));
                }
            }
        }
    });
    Ok(summary)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Pending,
    Running,
    Done,
    Failed,
}

/// Checks a set of recipes and returns them in an order where every recipe comes after
/// the ones it reads.
fn check(list: &[Recipe], data: &Path, options: &DeriveOptions) -> Result<Vec<usize>, DeriveError> {
    let mut names = HashMap::new();
    for (index, recipe) in list.iter().enumerate() {
        check_name(&recipe.name).map_err(|error| DeriveError::Name {
            recipe: recipe.name.clone(),
            error,
        })?;
        if names.insert(recipe.name.as_str(), index).is_some() {
            return Err(DeriveError::Duplicate(recipe.name.clone()));
        }
        if let Shape::Partition { partition, .. } = &recipe.shape
            && partition.zoom > DEEPEST
        {
            return Err(DeriveError::Deep {
                recipe: recipe.name.clone(),
                zoom: partition.zoom,
            });
        }
    }
    for force in &options.force {
        if !names.contains_key(force.as_str()) {
            return Err(DeriveError::UnknownForce(force.clone()));
        }
    }
    for recipe in list {
        for input in &recipe.inputs {
            if names.contains_key(input.as_str()) {
                continue;
            }
            let (recipe, input) = (recipe.name.clone(), input.clone());
            match Collection::open(&data.join(&input)) {
                Ok(_) => {}
                Err(CollectionError::NotFound(_)) => {
                    return Err(DeriveError::MissingInput { recipe, input });
                }
                Err(error) => {
                    return Err(DeriveError::UnreadableInput {
                        recipe,
                        input,
                        error,
                    });
                }
            }
        }
    }

    // Kahn's order: a recipe is placed once every recipe it reads is. What is never placed
    // reads itself through the others.
    let mut waiting: Vec<usize> = list
        .iter()
        .map(|recipe| {
            recipe
                .inputs
                .iter()
                .filter(|input| names.contains_key(input.as_str()))
                .count()
        })
        .collect();
    let mut order: Vec<usize> = (0..list.len())
        .filter(|&index| waiting[index] == 0)
        .collect();
    let mut next = 0;
    while next < order.len() {
        let placed = &list[order[next]].name;
        for (index, recipe) in list.iter().enumerate() {
            let reads = recipe
                .inputs
                .iter()
                .filter(|input| *input == placed)
                .count();
            if reads > 0 {
                waiting[index] -= reads;
                if waiting[index] == 0 {
                    order.push(index);
                }
            }
        }
        next += 1;
    }
    if order.len() < list.len() {
        let placed: BTreeSet<usize> = order.into_iter().collect();
        return Err(DeriveError::Cycle(
            (0..list.len())
                .filter(|index| !placed.contains(index))
                .map(|index| list[index].name.clone())
                .collect(),
        ));
    }
    Ok(order)
}

/// The recipes the targets need: each writing a target, and every recipe writing what a
/// needed one reads. Closed over the inputs, so a needed recipe never waits on one that
/// is not.
fn wanted(
    list: &[Recipe],
    data: &Path,
    targets: &[String],
) -> Result<BTreeSet<usize>, DeriveError> {
    let writer: HashMap<&str, usize> = list
        .iter()
        .enumerate()
        .map(|(index, recipe)| (recipe.name.as_str(), index))
        .collect();
    let mut pending = Vec::new();
    for target in targets {
        match writer.get(target.as_str()) {
            Some(&index) => pending.push(index),
            None if Collection::open(&data.join(target)).is_ok() => {}
            None => return Err(DeriveError::UnknownTarget(target.clone())),
        }
    }
    let mut wanted = BTreeSet::new();
    while let Some(index) = pending.pop() {
        if wanted.insert(index) {
            pending.extend(
                list[index]
                    .inputs
                    .iter()
                    .filter_map(|input| writer.get(input.as_str()).copied()),
            );
        }
    }
    Ok(wanted)
}

/// Whether a recipe's collection is up to date with the version and the inputs it was
/// built from, as far as what is on disk says. Whether an input is being rebuilt in this
/// run is the caller's to add.
fn fresh(recipe: &Recipe, data: &Path) -> bool {
    let Ok(output) = Collection::open(&data.join(&recipe.name)) else {
        return false;
    };
    let Some(provenance) = &output.header().provenance else {
        return false;
    };
    let read: BTreeSet<&str> = provenance.inputs.keys().map(String::as_str).collect();
    let wanted: BTreeSet<&str> = recipe.inputs.iter().map(String::as_str).collect();
    provenance.version == recipe.version
        && read == wanted
        && recipe.inputs.iter().all(|input| {
            Collection::open(&data.join(input)).is_ok_and(|collection| {
                provenance.inputs.get(input) == Some(&collection.header().generation)
            })
        })
}

/// Runs one recipe and publishes its collection.
fn run(recipe: &Recipe, data: &Path) -> Result<Built, RecipeError> {
    let start = Instant::now();
    let inputs = recipe
        .inputs
        .iter()
        .map(|name| Ok((name.clone(), Collection::open(&data.join(name))?)))
        .collect::<Result<Vec<(String, Collection)>, CollectionError>>()?;
    let mut writer = CollectionWriter::create(&data.join(&recipe.name))?;

    let pool = &pool()?;

    let (input, probes) = (&inputs[0].1, &inputs[1..]);
    match &recipe.shape {
        Shape::Map(function) => stream(pool, &mut writer, |sender, stop| {
            input
                .par_iter()
                .chunks(BATCH)
                .for_each_with(sender.clone(), |sender, features| {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let batch: Vec<(u64, Feature)> = features
                        .into_iter()
                        .filter_map(|feature| Some((feature.id(), function(&feature)?)))
                        .collect();
                    send(sender, stop, batch);
                });
        })?,
        // Each run of neighbouring features a thread takes keeps the shapes they asked
        // about, for the next batch of them to ask again.
        Shape::Join { reach, function } => stream(pool, &mut writer, |sender, stop| {
            input.par_iter().chunks(BATCH).for_each_init(
                || (sender.clone(), RefCell::new(Regions::default())),
                |(sender, regions), features| {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let batch: Vec<(u64, Feature)> = features
                        .into_iter()
                        .filter_map(|feature| {
                            let probes = Probes {
                                collections: probes,
                                limit: tile::grow(feature.envelope(), *reach),
                                regions,
                            };
                            Some((feature.id(), function(&feature, &probes)?))
                        })
                        .collect();
                    regions.get_mut().age();
                    send(sender, stop, batch);
                },
            );
        })?,
        Shape::Partition {
            partition,
            function,
        } => {
            let buffer = partition.buffer * tile::pixel(partition.zoom);
            let tiles = pool.install(|| tiles(&inputs, partition.zoom, buffer));
            stream(pool, &mut writer, |sender, stop| {
                partition_tiles(pool, &inputs, &tiles, buffer, &**function, sender, stop);
            })?;
        }
        Shape::Whole(function) => {
            let stored = Stored { inputs: &inputs };
            stream(pool, &mut writer, |sender, stop| {
                let mut numbered = function(stored).enumerate().peekable();
                while numbered.peek().is_some() && !stop.load(Ordering::Relaxed) {
                    let batch: Vec<(u64, Feature)> = numbered
                        .by_ref()
                        .take(BATCH)
                        .map(|(position, feature)| (position as u64, feature))
                        .collect();
                    send(sender, stop, batch);
                }
            })?;
        }
    }

    let provenance = Provenance {
        recipe: recipe.name.clone(),
        version: recipe.version.clone(),
        inputs: inputs
            .iter()
            .map(|(name, collection)| (name.clone(), collection.header().generation.clone()))
            .collect(),
    };
    let collection = pool.install(|| writer.finish(Some(provenance)))?;
    Ok(Built {
        name: recipe.name.clone(),
        features: collection.len() as u64,
        elapsed: start.elapsed(),
    })
}

/// What a producer hands the writer at a time: a run of features, not one. The channel
/// between them is taken under a lock, and every core produces into it, so handed a feature
/// at a time the cores spend their time on the lock and the writer waits for them.
type Output = Result<Vec<(u64, Feature)>, RecipeError>;

/// How many features a producer gathers before handing them over.
const BATCH: usize = 256;

/// How many batches may wait for the writer.
const IN_FLIGHT: usize = 64;

/// A pool for one recipe, as wide as the machine.
///
/// On one pool for all, the recipes do not share: its threads finish the work they have
/// before taking what another recipe hands in, so the most expensive recipe holds every
/// core and a chain's level that would take a second waits for it, with every level after
/// it. The planet's first derive spent its three hours so. With a pool each, the system
/// gives every running recipe its turn, a cheap recipe is done in about its own time, and a
/// thread waiting for a recipe's writer holds up that recipe only. The threads are many and
/// mostly asleep.
fn pool() -> io::Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .build()
        .map_err(io::Error::other)
}

/// Runs `produce` in the recipe's pool, which spreads the work over every core, and adds
/// what it sends to the writer on this thread. The first error on either side stops both.
fn stream(
    pool: &rayon::ThreadPool,
    writer: &mut CollectionWriter,
    produce: impl FnOnce(&SyncSender<Output>, &AtomicBool) + Send,
) -> Result<(), RecipeError> {
    let (sender, receiver) = mpsc::sync_channel::<Output>(IN_FLIGHT);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = &stop;
        let producer = scope.spawn(move || pool.install(|| produce(&sender, stop)));
        let mut outcome = Ok(());
        for output in &receiver {
            outcome = output.and_then(|batch| {
                for (id, feature) in &batch {
                    writer.add(*id, feature)?;
                }
                Ok(())
            });
            if outcome.is_err() {
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }
        drop(receiver);
        // A recipe function that panicked is reported with its own message, not with the
        // scope's, so the producer is joined here rather than by the scope.
        if let Err(panic) = producer.join() {
            std::panic::resume_unwind(panic);
        }
        outcome
    })
}

/// Sends a batch unless it is empty or the run has stopped, and stops the run when the
/// writer has hung up.
fn send(sender: &SyncSender<Output>, stop: &AtomicBool, batch: Vec<(u64, Feature)>) {
    if !batch.is_empty() {
        deliver(sender, stop, Ok(batch));
    }
}

fn deliver(sender: &SyncSender<Output>, stop: &AtomicBool, output: Output) {
    if stop.load(Ordering::Relaxed) {
        return;
    }
    if sender.send(output).is_err() {
        stop.store(true, Ordering::Relaxed);
    }
}

/// The tiles of a partition: those at its zoom whose buffered area meets a feature of an
/// input, by tile identifier, in increasing order.
fn tiles(inputs: &[(String, Collection)], zoom: u8, buffer: f64) -> Vec<u64> {
    let mut tiles: Vec<u64> = inputs
        .par_iter()
        .flat_map_iter(|(_, collection)| collection.iter())
        .fold(Vec::new, |mut tiles, feature| {
            if let Some((columns, rows)) = tile::span(feature.envelope(), zoom, buffer) {
                for x in columns {
                    for y in rows.clone() {
                        if let Some(coord) = TileCoord::new(zoom, x, y) {
                            tiles.push(TileId::from(coord).get());
                        }
                    }
                }
            }
            tiles
        })
        .reduce(Vec::new, |mut left, right| {
            left.extend(right);
            left
        });
    tiles.par_sort_unstable();
    tiles.dedup();
    tiles
}

/// Runs a partition's function over its tiles, a tile at a time on each of as many threads
/// as the pool has, each with a pool of one thread of its own for whatever the function
/// spreads.
///
/// As tasks of the recipe's pool, the tiles were taken up by threads waiting for the
/// parallel work of the tile they had -- a function may spread its own, as a chain's level
/// does -- so a thread held any number of tiles half done, each with everything gathered for
/// it: a level of the planet's land cover grew by 40 GB a minute until the machine had none
/// left. Here there are never more tiles begun than cores, and a tile is one core's work
/// from end to end. Its small parallel steps handed to a pool the tiles share kept fourteen
/// cores of sixty-four busy, the rest asleep waiting on one another; a tile that keeps to
/// its core leaves every core a tile.
fn partition_tiles(
    pool: &rayon::ThreadPool,
    inputs: &[(String, Collection)],
    tiles: &[u64],
    buffer: f64,
    function: &PartitionFn,
    sender: &SyncSender<Output>,
    stop: &AtomicBool,
) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..pool.current_num_threads())
            .map(|_| {
                let (sender, next) = (sender.clone(), &next);
                scope.spawn(move || {
                    let own = match rayon::ThreadPoolBuilder::new().num_threads(1).build() {
                        Ok(own) => own,
                        Err(error) => {
                            let error = RecipeError::Io(io::Error::other(error));
                            return deliver(&sender, stop, Err(error));
                        }
                    };
                    while !stop.load(Ordering::Relaxed) {
                        let Some(&id) = tiles.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        own.install(|| partition_tile(inputs, id, buffer, function, &sender, stop));
                    }
                })
            })
            .collect();
        // A function that panicked is reported with its own message, not the scope's.
        for worker in workers {
            if let Err(panic) = worker.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
}

/// Runs a partition's function over one tile: gathers, runs, clips and numbers.
fn partition_tile(
    inputs: &[(String, Collection)],
    id: u64,
    buffer: f64,
    function: &PartitionFn,
    sender: &SyncSender<Output>,
    stop: &AtomicBool,
) {
    let Some(tile_id) = TileId::new(id) else {
        return;
    };
    let coord = TileCoord::from(tile_id);
    let area = tile::area(coord);
    let gathered = tile::grow(area, buffer);
    let batch = Batch {
        tile: coord,
        area: gathered,
        inputs: inputs
            .iter()
            .map(|(name, collection)| {
                let features = collection
                    .query(gathered, Zooms::ALL)
                    .map(|feature| feature.to_owned())
                    .collect();
                (name.clone(), features)
            })
            .collect(),
    };
    let outputs = function(batch);
    if outputs.len() > PER_TILE {
        deliver(sender, stop, Err(RecipeError::Crowded(coord)));
        return;
    }
    let kept: Vec<(u64, Feature)> = outputs
        .into_iter()
        .enumerate()
        .filter_map(|(position, mut feature)| {
            feature.geometry = clip(std::mem::replace(&mut feature.geometry, empty()), area)?;
            Some(((id << 24) | position as u64, feature))
        })
        .collect();
    send(sender, stop, kept);
}

fn empty() -> geo::Geometry<f64> {
    geo::Geometry::GeometryCollection(geo::GeometryCollection::default())
}

/// What a panicking recipe said, for the summary.
fn panicked(panic: &Box<dyn std::any::Any + Send>) -> String {
    let message = panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "it panicked".to_owned());
    format!("panicked: {message}")
}
