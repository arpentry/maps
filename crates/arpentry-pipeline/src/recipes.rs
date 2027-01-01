//! Recipes: what turns collections into a collection.

use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

use arpentry_collection::{Collection, Feature, FeatureRef, Rect, Zooms};
use arpentry_pmtiles::TileCoord;
use geo::Point;
use rayon::prelude::*;

use crate::region::Regions;
use crate::tile;

/// The function of a `map` recipe.
pub type MapFn = dyn Fn(&FeatureRef<'_>) -> Option<Feature> + Send + Sync;
/// The function of a `join` recipe.
pub type JoinFn = dyn Fn(&FeatureRef<'_>, &Probes<'_>) -> Option<Feature> + Send + Sync;
/// The function of a `partition` recipe.
pub type PartitionFn = dyn Fn(Batch) -> Vec<Feature> + Send + Sync;
/// The function of a `whole` recipe.
pub type WholeFn = dyn for<'a> Fn(Stored<'a>) -> Outputs<'a> + Send + Sync;
/// What a `whole` recipe makes, one feature at a time, which may read its inputs as it
/// goes.
pub type Outputs<'a> = Box<dyn Iterator<Item = Feature> + Send + 'a>;

/// A set of recipes: what `derive` builds.
///
/// A recipe turns one or more input collections into exactly one output collection, which
/// has the recipe's name. Every recipe has a **version**, a string that changes whenever what
/// the recipe computes changes, and a **function**, which must be deterministic and read
/// nothing but what the engine gives it. There are four shapes, which differ in how much
/// the function sees:
///
/// - [`map`](Self::map): one feature at a time.
/// - [`join`](Self::join): one feature at a time, with lookups nearby.
/// - [`partition`](Self::partition): one tile at a time.
/// - [`whole`](Self::whole): every feature at once, held, or read where it is stored
///   ([`whole_stored`](Self::whole_stored)).
///
/// The function never sees threads, files, identifiers, partitioning, clipping or
/// staleness; the engine handles all of them, so the same function is correct on one core
/// or all of them, the first time or as a rebuild.
///
/// ```
/// use arpentry_pipeline::Recipes;
///
/// let mut recipes = Recipes::new();
/// recipes.map("landuse", "osm.areas", "1", |feature| {
///     (feature.has("landuse") && !feature.has("_covered:landuse")).then(|| feature.to_owned())
/// });
/// assert_eq!(recipes.names().collect::<Vec<_>>(), ["landuse"]);
/// ```
///
/// A set is cheap to clone: the functions are shared, not copied. That is what lets a
/// program hand its recipes over once and have the chains of each new version of a document
/// added to them.
#[derive(Clone, Default)]
pub struct Recipes {
    pub(crate) list: Vec<Recipe>,
}

#[derive(Clone)]
pub(crate) struct Recipe {
    pub(crate) name: String,
    /// Every collection the recipe reads: its input, or inputs, then its probes.
    pub(crate) inputs: Vec<String>,
    pub(crate) version: String,
    pub(crate) shape: Shape,
}

#[derive(Clone)]
pub(crate) enum Shape {
    Map(Arc<MapFn>),
    Join {
        /// How far past a feature's envelope its probes may look, in metres.
        reach: f64,
        function: Arc<JoinFn>,
    },
    Partition {
        partition: Partition,
        function: Arc<PartitionFn>,
    },
    Whole(Arc<WholeFn>),
}

/// How a `partition` recipe cuts the world: into the tiles of one zoom, each seeing its
/// neighbours up to a buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Partition {
    /// The zoom whose tiles the recipe runs once per. At most 18: an output's identifier
    /// is the tile's shifted left by 24, which the tiles of deeper zooms overflow.
    pub zoom: u8,
    /// How far past its tile a batch reaches, in pixels at that zoom.
    pub buffer: f64,
}

impl Recipes {
    /// No recipes.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a recipe whose function runs once for every feature of one input. Each `Some`
    /// becomes an output feature, stored under the identifier of the feature it came from.
    ///
    /// For filters, computed attributes, label points and zoom ranges. To combine
    /// collections, a layer lists several queries; a recipe does not union them.
    pub fn map(
        &mut self,
        name: &str,
        input: &str,
        version: &str,
        function: impl Fn(&FeatureRef<'_>) -> Option<Feature> + Send + Sync + 'static,
    ) -> &mut Self {
        self.push(
            name,
            vec![input.to_owned()],
            version,
            Shape::Map(Arc::new(function)),
        )
    }

    /// Adds a recipe that works like [`map`](Self::map), except that its function can also
    /// query the collections named in `probes` -- and only within the input feature's
    /// envelope grown by `reach`, in metres: the engine clips every query to it.
    ///
    /// The limit is what makes a join's dependencies exact: a feature's output can change
    /// only when something within its reach does.
    pub fn join(
        &mut self,
        name: &str,
        input: &str,
        probes: &[&str],
        reach: f64,
        version: &str,
        function: impl Fn(&FeatureRef<'_>, &Probes<'_>) -> Option<Feature> + Send + Sync + 'static,
    ) -> &mut Self {
        let mut inputs = vec![input.to_owned()];
        inputs.extend(probes.iter().map(|probe| (*probe).to_owned()));
        self.push(
            name,
            inputs,
            version,
            Shape::Join {
                reach,
                function: Arc::new(function),
            },
        )
    }

    /// Adds a recipe whose function runs once per tile of the partition zoom whose buffered
    /// area meets a feature of an input.
    ///
    /// The function is given a [`Batch`]: from each input, every feature whose envelope
    /// meets the tile's area grown by the buffer, at every zoom, in storage order. What it
    /// returns is clipped to the tile, without the buffer, so the outputs of neighbouring
    /// tiles meet at tile edges and never overlap. A threshold applied to a merged shape --
    /// a minimum area -- must therefore be applied before returning: clipping comes after.
    pub fn partition(
        &mut self,
        name: &str,
        inputs: &[&str],
        partition: Partition,
        version: &str,
        function: impl Fn(Batch) -> Vec<Feature> + Send + Sync + 'static,
    ) -> &mut Self {
        self.push(
            name,
            inputs.iter().map(|input| (*input).to_owned()).collect(),
            version,
            Shape::Partition {
                partition,
                function: Arc::new(function),
            },
        )
    }

    /// Adds a recipe whose function runs once over every feature of every input. Its
    /// outputs are stored as they are, numbered in the order they were returned.
    ///
    /// This is [`partition`](Self::partition) turned around. A partition gathers the
    /// neighbourhood of a tile and runs the function on it, so what the function computes
    /// depends on where the tile edges fall: a shape fused with its neighbours in one tile
    /// and left alone in the next comes out of the two differently, and the difference shows
    /// as a seam down the edge between them. Here the function sees the same thing wherever
    /// a shape lies, and its result is stored whole, so a tile that draws it clips one shape
    /// and the tile beside it clips the same one: the two meet on the edge exactly, with
    /// nothing to hide there.
    ///
    /// The price is memory: every input is held at once, and every output, where a
    /// partition holds one tile's worth. Use it for the work that has to agree across tiles
    /// -- fusing neighbours, joining lines end to end -- and a partition for work that is
    /// already local. Where the inputs are too many to hold, see
    /// [`whole_stored`](Self::whole_stored).
    pub fn whole(
        &mut self,
        name: &str,
        inputs: &[&str],
        version: &str,
        function: impl Fn(Collected) -> Vec<Feature> + Send + Sync + 'static,
    ) -> &mut Self {
        self.whole_stored(name, inputs, version, move |stored| {
            Box::new(function(stored.collect()).into_iter())
        })
    }

    /// Adds a [`whole`](Self::whole) recipe whose function is given its inputs where they
    /// are stored, and makes its outputs one at a time.
    ///
    /// The same shape, without its price: the engine holds nothing of the inputs and
    /// stores each output as it is made, so the function holds what it chooses to. For
    /// the work that sees everything and needs little of each feature to decide -- a merge
    /// by key, which sorts the keys and reads a feature again when its turn comes.
    pub fn whole_stored(
        &mut self,
        name: &str,
        inputs: &[&str],
        version: &str,
        function: impl for<'a> Fn(Stored<'a>) -> Outputs<'a> + Send + Sync + 'static,
    ) -> &mut Self {
        self.push(
            name,
            inputs.iter().map(|input| (*input).to_owned()).collect(),
            version,
            Shape::Whole(Arc::new(function)),
        )
    }

    /// Adds every recipe of another set.
    pub fn extend(&mut self, other: Recipes) -> &mut Self {
        self.list.extend(other.list);
        self
    }

    /// The names of the recipes, which are the collections they write.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|recipe| recipe.name.as_str())
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    fn push(&mut self, name: &str, inputs: Vec<String>, version: &str, shape: Shape) -> &mut Self {
        self.list.push(Recipe {
            name: name.to_owned(),
            inputs,
            version: version.to_owned(),
            shape,
        });
        self
    }
}

impl fmt::Debug for Recipes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.names()).finish()
    }
}

/// The collections a `join` function may look into, around the feature it was given.
pub struct Probes<'a> {
    pub(crate) collections: &'a [(String, Collection)],
    pub(crate) limit: Rect,
    /// The probes' shapes the features joined just before this one asked about.
    pub(crate) regions: &'a RefCell<Regions>,
}

impl Probes<'_> {
    /// The features of a probe whose envelope meets `area`, at every zoom, in storage
    /// order. The area is clipped to the reach of the feature being joined.
    ///
    /// # Panics
    ///
    /// When `name` is not one of the recipe's probes: the function asked for something the
    /// engine was not told it reads, which would make its output change without the engine
    /// knowing why.
    pub fn query(&self, name: &str, area: Rect) -> impl Iterator<Item = FeatureRef<'_>> {
        let (_, collection) = self.probe(name);
        tile::intersection(area, self.limit)
            .into_iter()
            .flat_map(move |area| collection.query(area, Zooms::ALL))
    }

    /// The features of a probe that hold a point, at every zoom, in storage order: of what
    /// [`query`](Self::query) finds at the point, the ones `keep` accepts and whose shape
    /// holds the point as `geo`'s [`Contains`](geo::Contains) decides. A point on an edge is
    /// held by neither of the areas the edge divides.
    ///
    /// The answer is `geo`'s, but it costs less than asking `geo`: a shape is decoded once
    /// for the features joined around the same place rather than once for each of them,
    /// and a large area's edges are indexed, so that a country's outline is not walked
    /// round for every street in the country. `keep` is asked first, so a test of tags
    /// there spares decoding the shapes it refuses, which filtering what comes back would
    /// not.
    ///
    /// # Panics
    ///
    /// When `name` is not one of the recipe's probes, as [`query`](Self::query) does.
    pub fn containing(
        &self,
        name: &str,
        at: Point<f64>,
        keep: impl Fn(&FeatureRef<'_>) -> bool,
    ) -> impl Iterator<Item = FeatureRef<'_>> {
        let (probe, _) = self.probe(name);
        self.query(name, Rect::point([at.x(), at.y()]))
            .filter(move |feature| {
                keep(feature) && self.regions.borrow_mut().get(probe, feature).contains(at)
            })
    }

    /// A probe's position among the recipe's probes, and its collection.
    fn probe(&self, name: &str) -> (usize, &Collection) {
        let Some((position, (_, collection))) = self
            .collections
            .iter()
            .enumerate()
            .find(|(_, (probe, _))| probe == name)
        else {
            panic!("'{name}' is not a probe of this recipe; declare it among the probes");
        };
        (position, collection)
    }
}

impl fmt::Debug for Probes<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Probes")
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// What a `partition` function is given: one tile, and the features around it.
#[derive(Debug)]
pub struct Batch {
    /// The tile the function runs for.
    pub tile: TileCoord,
    /// The tile's area grown by the buffer: what the features were gathered over.
    pub area: Rect,
    pub(crate) inputs: Vec<(String, Vec<Feature>)>,
}

impl Batch {
    /// Takes the features gathered from an input, leaving none behind.
    ///
    /// # Panics
    ///
    /// When `input` is not one of the recipe's inputs.
    pub fn take(&mut self, input: &str) -> Vec<Feature> {
        let Some((_, features)) = self.inputs.iter_mut().find(|(name, _)| name == input) else {
            panic!("'{input}' is not an input of this recipe");
        };
        std::mem::take(features)
    }
}

/// What a [`whole_stored`](Recipes::whole_stored) function is given: its inputs, where
/// they are stored.
#[derive(Clone, Copy)]
pub struct Stored<'a> {
    pub(crate) inputs: &'a [(String, Collection)],
}

impl fmt::Debug for Stored<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.inputs.iter().map(|(name, _)| name);
        f.debug_list().entries(names).finish()
    }
}

impl<'a> Stored<'a> {
    /// An input, to scan, and to read a feature of again by its identifier.
    ///
    /// # Panics
    ///
    /// When `input` is not one of the recipe's inputs.
    #[must_use]
    pub fn input(&self, input: &str) -> &'a Collection {
        let Some((_, collection)) = self.inputs.iter().find(|(name, _)| name == input) else {
            panic!("'{input}' is not an input of this recipe");
        };
        collection
    }

    /// Every feature of every input, read on every core and gathered in storage order, as
    /// a scan would give them.
    fn collect(self) -> Collected {
        Collected {
            inputs: self
                .inputs
                .iter()
                .map(|(name, collection)| {
                    let features = collection
                        .par_iter()
                        .map(|feature| feature.to_owned())
                        .collect();
                    (name.clone(), features)
                })
                .collect(),
        }
    }
}

/// What a `whole` function is given: every feature of every input, in storage order.
#[derive(Debug)]
pub struct Collected {
    pub(crate) inputs: Vec<(String, Vec<Feature>)>,
}

impl Collected {
    /// Takes the features of an input, leaving none behind.
    ///
    /// # Panics
    ///
    /// When `input` is not one of the recipe's inputs.
    pub fn take(&mut self, input: &str) -> Vec<Feature> {
        let Some((_, features)) = self.inputs.iter_mut().find(|(name, _)| name == input) else {
            panic!("'{input}' is not an input of this recipe");
        };
        std::mem::take(features)
    }
}
