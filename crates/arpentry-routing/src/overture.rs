//! Overture Maps' transportation segments into a [`Graph`].
//!
//! The other source of a graph beside [`crate::import`]: the `segment` type of Overture's
//! transportation theme, as `GeoParquet` files, read a row group at a time on every core. A
//! segment is a stretch of road with its `connectors`, the places other segments meet it,
//! each named and placed a fraction of the way along; two segments join where they name
//! one connector, and nowhere else, so the `connector` type is not read: its identifier is
//! the junction and the segment's own line says where it is.
//!
//! What a segment says of itself -- its class, whether it is a link, a bridge, who may
//! use it, how fast -- it may say of a part only, between two fractions of its length. A
//! segment is therefore cut where anything a profile reads changes, and each piece is
//! translated into the OpenStreetMap tags a [`Profile`] reads ([`Said::tag`]): the
//! profiles are stated once, over tags, and Overture's schema is one more way to spell
//! them. `docs/routing.md` says what that translation cannot recover.
//!
//! A piece is then what a way is to the other import: a line some of whose points are
//! named. A connector named twice among the pieces kept, or at the end of one, is a
//! junction; one named once along the way is only shape. A piece that comes back to where
//! it started is split at its middle so that no edge is a loop.
//!
//! Given a [`Terrain`], every edge is then laid on the ground ([`crate::ground`]).

use std::path::{Path, PathBuf};

use arpentry_dem::terrain::Terrain;
use arpentry_geoparquet::{Columns, Crs, Reader, Value};
use geo::Geometry;
use rayon::prelude::*;

use crate::graph::{Graph, Way};
use crate::ground::elevate;
use crate::point::{self, Point};
use crate::profile::{Class, Profile, Speeds};
use crate::{Error, Result};

/// The columns of a segment a graph is made from.
const COLUMNS: [&str; 8] = [
    "subtype",
    "class",
    "connectors",
    "subclass_rules",
    "road_flags",
    "access_restrictions",
    "speed_limits",
    "road_surface",
];

/// Reads the routable graph out of files of Overture's segments, laid on a terrain if one
/// is given. The same files in the same order give the same graph.
///
/// # Errors
///
/// [`Error::Overture`] for a file that cannot be read, [`Error::NotSegments`] for one that
/// is not of segments, and [`Error::Terrain`] if the terrain cannot be read.
///
/// # Panics
///
/// If the graph would hold 2^32 vertices or more.
pub fn import(files: &[PathBuf], terrain: Option<&Terrain>) -> Result<Graph> {
    let pieces = read(files)?;
    let (points, mut edges, structures) = cut(&pieces);
    // The edges hold all that is kept of these.
    drop(pieces);
    if let Some(terrain) = terrain {
        elevate(&mut edges, &structures, terrain)?;
    }
    Ok(Graph::new(points, edges))
}

/// A point of a piece that has a name: a place pieces may meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    /// A connector, by the 128 bits of its identifier.
    Connector(u128),
    /// Where a segment was cut because what it says changes: the `cut`th such place of the
    /// segment at `row` of the `file`th file.
    Cut { file: u32, row: u64, cut: u32 },
}

/// The pieces some profile may travel: their points end to end, where each piece ends,
/// which of the points are nodes, in the order of the points, and what each piece allows.
/// A piece begins and ends at a node.
#[derive(Default)]
struct Pieces {
    points: Vec<Point>,
    ends: Vec<usize>,
    nodes: Vec<(usize, Node)>,
    speeds: Vec<[Speeds; 3]>,
    classes: Vec<Class>,
    /// Whether the piece is a bridge or a tunnel: off the ground the model describes.
    structures: Vec<bool>,
}

impl Pieces {
    /// Adds the pieces of another, read after these.
    fn append(&mut self, other: Pieces) {
        let offset = self.points.len();
        self.points.extend(other.points);
        self.ends
            .extend(other.ends.into_iter().map(|end| end + offset));
        self.nodes.extend(
            other
                .nodes
                .into_iter()
                .map(|(position, node)| (position + offset, node)),
        );
        self.speeds.extend(other.speeds);
        self.classes.extend(other.classes);
        self.structures.extend(other.structures);
    }
}

/// The pieces of every file, in the order of the files and of their rows.
fn read(files: &[PathBuf]) -> Result<Pieces> {
    let columns = Columns::Named(COLUMNS.iter().map(|&column| column.to_owned()).collect());
    let mut groups = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let failed = |source| Error::Overture {
            path: file.clone(),
            source,
        };
        let reader = Reader::open_with(file, &columns).map_err(failed)?;
        let degrees = matches!(reader.crs(), Some(Crs::Geographic) | None);
        if !degrees || !reader.columns().iter().any(|name| name == "connectors") {
            return Err(Error::NotSegments(file.clone()));
        }
        let index = u32::try_from(index).expect("fewer than 2^32 files");
        groups.extend(
            reader
                .row_groups()
                .into_iter()
                .map(move |group| (index, file.as_path(), group)),
        );
    }
    let read: Vec<Pieces> = groups
        .into_par_iter()
        .map(|(index, file, group)| read_group(index, file, group))
        .collect::<Result<_>>()?;
    let mut pieces = Pieces::default();
    for group in read {
        pieces.append(group);
    }
    Ok(pieces)
}

/// The pieces of one row group of a file.
fn read_group(file: u32, path: &Path, group: Reader) -> Result<Pieces> {
    let names = group.columns().to_vec();
    let mut pieces = Pieces::default();
    for record in group {
        let record = record.map_err(|source| Error::Overture {
            path: path.to_path_buf(),
            source,
        })?;
        let Some(Geometry::LineString(line)) = record.geometry else {
            continue;
        };
        let cell = |column: &str| {
            let index = names.iter().position(|name| name == column)?;
            record.values[index].as_ref()
        };
        // A segment is a road, a railway or a waterway; a road of a class no profile knows
        // is one Overture added since, and is left out.
        let text = |column: &str| cell(column).and_then(Value::as_text);
        let (Some("road"), Some(highway)) = (text("subtype"), text("class").and_then(highway))
        else {
            continue;
        };
        let segment = Segment {
            shape: line
                .coords()
                .map(|coord| Point::from_degrees(coord.x, coord.y))
                .collect(),
            connectors: cell("connectors").map(connectors).unwrap_or_default(),
            rules: COLUMNS
                .iter()
                .filter_map(|&column| Some((column, cell(column)?)))
                .flat_map(|(column, cell)| rules(column, cell, highway))
                .collect(),
            highway,
        };
        segment.cut(file, record.number, &mut pieces);
    }
    Ok(pieces)
}

/// The `highway` values of a class of Overture's roads: of the road itself, and of its
/// links. Overture's classes are OpenStreetMap's, less the links, which it says with a
/// flag; `unknown` is a road of no stated class, which is what `highway=road` is.
const HIGHWAYS: [(&str, [&str; 2]); 17] = [
    ("motorway", ["motorway", "motorway_link"]),
    ("trunk", ["trunk", "trunk_link"]),
    ("primary", ["primary", "primary_link"]),
    ("secondary", ["secondary", "secondary_link"]),
    ("tertiary", ["tertiary", "tertiary_link"]),
    ("residential", ["residential", "residential"]),
    ("living_street", ["living_street", "living_street"]),
    ("unclassified", ["unclassified", "unclassified"]),
    ("service", ["service", "service"]),
    ("pedestrian", ["pedestrian", "pedestrian"]),
    ("footway", ["footway", "footway"]),
    ("steps", ["steps", "steps"]),
    ("path", ["path", "path"]),
    ("track", ["track", "track"]),
    ("cycleway", ["cycleway", "cycleway"]),
    ("bridleway", ["bridleway", "bridleway"]),
    ("unknown", ["road", "road"]),
];

/// The `highway` values of a class, `None` for a class this does not know.
fn highway(class: &str) -> Option<[&'static str; 2]> {
    HIGHWAYS
        .iter()
        .find(|(name, _)| *name == class)
        .map(|&(_, highways)| highways)
}

/// A segment as its row says it.
struct Segment {
    shape: Vec<Point>,
    /// Each connector and the fraction of the segment's length it is at.
    connectors: Vec<(u128, f64)>,
    rules: Vec<Rule>,
    /// The `highway` of the segment, and of the parts of it that are links.
    highway: [&'static str; 2],
}

/// Something a segment says of itself between two fractions of its length, or of the whole
/// of it.
#[derive(Debug, Clone, PartialEq)]
struct Rule {
    between: Option<(f64, f64)>,
    fact: Fact,
}

/// What a rule says, in the terms a profile reads.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fact {
    /// A slip road: the class's `_link`.
    Link,
    /// A bridge or a tunnel.
    Structure,
    /// Under construction or abandoned: no road yet, or no longer.
    Unbuilt,
    /// An OpenStreetMap tag.
    Tag(&'static str, &'static str),
    /// A speed limit, in km/h.
    Limit(f64),
}

/// How near a point of a segment's line a fraction of its length falls, in metres, to be
/// that point. Overture cuts and joins segments at points of their lines and says where as
/// a fraction of the length [`on_the_ellipsoid`]: of the 1,551,828 connectors and ends of
/// rules of Vaud's roads, every one falls within a centimetre of a point. A fraction that
/// falls further is a place between two points, and becomes one.
const SNAP: f64 = 0.1;

/// The distance between two points near each other on the WGS 84 ellipsoid, in metres,
/// which is how Overture measures the length its fractions are of. A sphere will not do:
/// it shortens a metre going north by other than a metre going east, so that along a
/// segment that turns a fraction drifts off its point, by more than two metres on 66 of
/// Vaud's.
fn on_the_ellipsoid(a: Point, b: Point) -> f64 {
    /// The ellipsoid's semi-major axis, in metres, and the square of its eccentricity.
    const AXIS: f64 = 6_378_137.0;
    const ECCENTRICITY: f64 = 0.006_694_379_990_14;
    let latitude = f64::midpoint(a.lat(), b.lat()).to_radians();
    let flattening = (1.0 - ECCENTRICITY * latitude.sin().powi(2)).sqrt();
    let north = AXIS * (1.0 - ECCENTRICITY) / flattening.powi(3) * (b.lat() - a.lat()).to_radians();
    let east = AXIS / flattening * latitude.cos() * (b.lon() - a.lon()).to_radians();
    north.hypot(east)
}

impl Segment {
    /// Adds the pieces of the segment some profile may travel.
    fn cut(mut self, file: u32, row: u64, pieces: &mut Pieces) {
        if self.shape.len() < 2 {
            return;
        }
        let mut along = Vec::with_capacity(self.shape.len());
        let mut length = 0.0;
        along.push(length);
        for pair in self.shape.windows(2) {
            length += on_the_ellipsoid(pair[0], pair[1]);
            along.push(length);
        }
        if length <= 0.0 {
            return;
        }
        // Every place the segment is cut or joined at becomes a point of its line, known
        // by how far along it is: a distance stays true when a point is added before it.
        let mut place = |fraction: f64| {
            let at = fraction.clamp(0.0, 1.0) * length;
            let next = along.partition_point(|&distance| distance < at);
            let nearest =
                if next > 0 && (next == along.len() || at - along[next - 1] <= along[next] - at) {
                    next - 1
                } else {
                    next
                };
            if (along[nearest] - at).abs() <= SNAP {
                return along[nearest];
            }
            let (before, after) = (next - 1, next);
            let fraction = (at - along[before]) / (along[after] - along[before]);
            let point = point::between(self.shape[before], self.shape[after], fraction);
            self.shape.insert(after, point);
            along.insert(after, at);
            at
        };
        let connectors: Vec<(f64, u128)> = self
            .connectors
            .iter()
            .map(|&(id, at)| (place(at), id))
            .collect();
        let rules: Vec<(Option<(f64, f64)>, Fact)> = self
            .rules
            .iter()
            .map(|rule| {
                let between = rule.between.map(|(from, to)| (place(from), place(to)));
                (between, rule.fact)
            })
            .collect();
        let mut cuts: Vec<f64> = rules
            .iter()
            .filter_map(|(between, _)| *between)
            .flat_map(|(from, to)| [from, to])
            .chain([0.0, length])
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();

        let index = |at: f64| along.partition_point(|&distance| distance < at);
        for (cut, ends) in cuts.windows(2).enumerate() {
            let (from, to) = (ends[0], ends[1]);
            let middle = f64::midpoint(from, to);
            let said = Said::of(
                self.highway,
                rules
                    .iter()
                    .filter(|(between, _)| {
                        between.is_none_or(|(from, to)| from <= middle && middle <= to)
                    })
                    .map(|&(_, fact)| fact),
            );
            let Some((speeds, class)) = said.allows() else {
                continue;
            };
            let start = pieces.points.len();
            let (first, last) = (index(from), index(to));
            pieces.points.extend_from_slice(&self.shape[first..=last]);
            let mut nodes: Vec<(usize, Node)> = connectors
                .iter()
                .filter(|&&(at, _)| from <= at && at <= to)
                .map(|&(at, id)| (start + index(at) - first, Node::Connector(id)))
                .collect();
            nodes.sort_unstable();
            // An end that is no connector is a cut, which the piece beyond it names too.
            let cut = u32::try_from(cut).expect("fewer than 2^32 cuts of a segment");
            if nodes.first().is_none_or(|&(at, _)| at != start) {
                nodes.insert(0, (start, Node::Cut { file, row, cut }));
            }
            let end = pieces.points.len() - 1;
            if nodes.last().is_none_or(|&(at, _)| at != end) {
                let cut = cut + 1;
                nodes.push((end, Node::Cut { file, row, cut }));
            }
            pieces.nodes.extend(nodes);
            pieces.ends.push(pieces.points.len());
            pieces.speeds.push(speeds);
            pieces.classes.push(class);
            pieces.structures.push(said.structure);
        }
    }
}

/// What holds along a piece of a segment, as the OpenStreetMap tags a profile reads.
#[derive(Debug, Default, PartialEq)]
struct Said {
    highway: &'static str,
    /// The first said of a key is the one that holds, as the first rule of a column is the
    /// one a map reads.
    tags: Vec<(&'static str, &'static str)>,
    maxspeed: Option<String>,
    structure: bool,
    unbuilt: bool,
}

impl Said {
    fn of(highway: [&'static str; 2], facts: impl Iterator<Item = Fact>) -> Said {
        let mut said = Said {
            highway: highway[0],
            ..Said::default()
        };
        for fact in facts {
            match fact {
                Fact::Link => said.highway = highway[1],
                Fact::Structure => said.structure = true,
                Fact::Unbuilt => said.unbuilt = true,
                Fact::Tag(key, value) => {
                    if !said.tags.iter().any(|(said, _)| *said == key) {
                        said.tags.push((key, value));
                    }
                }
                Fact::Limit(limit) => {
                    said.maxspeed.get_or_insert_with(|| limit.to_string());
                }
            }
        }
        said
    }

    /// The value of a tag of the way OpenStreetMap would have for this piece.
    fn tag(&self, key: &str) -> Option<&str> {
        match key {
            "highway" => Some(self.highway),
            "maxspeed" => self.maxspeed.as_deref(),
            _ => self
                .tags
                .iter()
                .find(|(said, _)| *said == key)
                .map(|&(_, value)| value),
        }
    }

    /// The speeds each profile is allowed and the class of the road, `None` where no
    /// profile may go.
    fn allows(&self) -> Option<([Speeds; 3], Class)> {
        if self.unbuilt {
            return None;
        }
        let speeds = Profile::ALL.map(|profile| profile.speeds(&|key| self.tag(key)));
        let open = speeds.iter().any(|speeds| speeds.is_open());
        // A profile takes only a `highway` that has a class, which a test of the profiles
        // holds to.
        open.then(|| Class::of(self.highway).map(|class| (speeds, class)))?
    }
}

/// The connectors of a segment: each one's identifier and the fraction of the segment's
/// length it is at.
fn connectors(cell: &Value) -> Vec<(u128, f64)> {
    cell.elements()
        .filter_map(|connector| {
            let id = connector.field("connector_id")?.as_text()?;
            let Some(Value::Float(at)) = connector.field("at") else {
                return None;
            };
            Some((identifier(id), *at))
        })
        .collect()
}

/// The 128 bits a connector is known by: those its identifier spells, which is a UUID, or
/// for an identifier that is none, a hash of its text as wide.
fn identifier(id: &str) -> u128 {
    let mut bits = 0u128;
    let mut digits = 0;
    for digit in id.chars().filter(|&character| character != '-') {
        match digit.to_digit(16) {
            Some(digit) if digits < 32 => bits = bits << 4 | u128::from(digit),
            _ => return hashed(id),
        }
        digits += 1;
    }
    if digits == 32 { bits } else { hashed(id) }
}

/// The FNV-1a hash of a text, 128 bits wide.
fn hashed(text: &str) -> u128 {
    const BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    text.bytes().fold(BASIS, |hash, byte| {
        (hash ^ u128::from(byte)).wrapping_mul(PRIME)
    })
}

/// What a column of a segment says, rule by rule.
fn rules(column: &str, cell: &Value, highway: [&str; 2]) -> Vec<Rule> {
    let mut rules = Vec::new();
    for rule in cell.elements() {
        let between = between(rule);
        let mut say = |fact| rules.push(Rule { between, fact });
        match column {
            "road_flags" => {
                let flags = rule.field("values").into_iter().flat_map(Value::elements);
                for flag in flags.filter_map(Value::as_text) {
                    match flag {
                        "is_link" => say(Fact::Link),
                        "is_bridge" | "is_tunnel" => say(Fact::Structure),
                        "is_under_construction" | "is_abandoned" => say(Fact::Unbuilt),
                        _ => {}
                    }
                }
            }
            "subclass_rules" => {
                if rule.field("value").and_then(Value::as_text) == Some("link") {
                    say(Fact::Link);
                }
            }
            "access_restrictions" => restriction(rule).into_iter().for_each(say),
            "speed_limits" => limit(rule).into_iter().for_each(say),
            "road_surface" => {
                let surface = rule.field("value").and_then(Value::as_text);
                surfaced(highway[0], surface).into_iter().for_each(say);
            }
            _ => {}
        }
    }
    rules
}

/// The fractions of the segment's length a rule holds between, `None` for the whole of it.
fn between(rule: &Value) -> Option<(f64, f64)> {
    let mut ends = rule
        .field("between")?
        .elements()
        .filter_map(|end| match end {
            Value::Float(end) => Some(*end),
            _ => None,
        });
    Some((ends.next()?, ends.next()?))
}

/// The tags an access restriction is, none for one a profile does not read: one that holds
/// at some hours (`during`), for vehicles of some size (`vehicle`), or for lorries, buses
/// and the like alone.
///
/// A restriction that names a heading is a one-way rule, and the others are access tags:
/// `access` for one that names no mode of travel, and the mode's own key for one that
/// does. Overture's words for whom a road is allowed to are OpenStreetMap's values under
/// other names.
fn restriction(rule: &Value) -> Vec<Fact> {
    let when = rule.field("when");
    let said = |name: &str| when.and_then(|when| when.field(name));
    if said("during").is_some() || said("vehicle").is_some() {
        return Vec::new();
    }
    let modes: Option<Vec<&str>> =
        said("mode").map(|modes| modes.elements().filter_map(Value::as_text).collect());
    let binds = |mode: &str| modes.as_ref().is_none_or(|modes| modes.contains(&mode));
    let Some(access) = rule.field("access_type").and_then(Value::as_text) else {
        return Vec::new();
    };

    if let Some(heading) = said("heading").and_then(Value::as_text) {
        // The way the segment may still be travelled, as `oneway` says it.
        let oneway = match (access, heading) {
            ("denied", "backward") => "yes",
            ("denied", "forward") => "-1",
            _ => return Vec::new(),
        };
        let cars = modes.is_none() || ["vehicle", "motor_vehicle", "car"].into_iter().any(binds);
        let bicycles = modes.is_none() || binds("vehicle") || binds("bicycle");
        return match (cars, bicycles) {
            (false, false) => Vec::new(),
            (true, false) => vec![
                Fact::Tag("oneway", oneway),
                Fact::Tag("oneway:bicycle", "no"),
            ],
            // One way for bicycles alone is said of cycle tracks and footways, where no
            // car goes: `oneway` binds no one else there.
            (_, true) => vec![Fact::Tag("oneway", oneway)],
        };
    }

    let first = |name: &str| said(name)?.elements().find_map(Value::as_text);
    let value = match (access, first("recognized").or_else(|| first("using"))) {
        ("denied", _) => "no",
        ("designated", _) => "designated",
        ("allowed", None) => "yes",
        ("allowed", Some("at_destination")) => "destination",
        ("allowed", Some("as_customer")) => "customers",
        ("allowed", Some("to_deliver")) => "delivery",
        ("allowed", Some("to_farm")) => "agricultural",
        ("allowed", Some("for_forestry")) => "forestry",
        ("allowed", Some("as_permitted")) => "permit",
        // To residents, employees, students, the disabled: to some, and not to a stranger.
        ("allowed", Some(_)) => "private",
        _ => return Vec::new(),
    };
    let Some(modes) = modes else {
        return vec![Fact::Tag("access", value)];
    };
    [
        ("vehicle", "vehicle"),
        ("motor_vehicle", "motor_vehicle"),
        ("car", "motorcar"),
        ("bicycle", "bicycle"),
        ("foot", "foot"),
    ]
    .into_iter()
    .filter(|(mode, _)| modes.contains(mode))
    .map(|(_, key)| Fact::Tag(key, value))
    .collect()
}

/// The limit a rule of `speed_limits` sets for everyone at all times, in km/h.
fn limit(rule: &Value) -> Option<Fact> {
    let when = rule.field("when");
    let conditional = ["during", "mode", "vehicle", "using", "recognized"]
        .iter()
        .any(|name| when.and_then(|when| when.field(name)).is_some());
    if conditional {
        return None;
    }
    let speed = rule.field("max_speed")?;
    let value = match speed.field("value")? {
        #[expect(clippy::cast_precision_loss, reason = "a speed limit")]
        Value::Integer(value) => *value as f64,
        Value::Float(value) => *value,
        _ => return None,
    };
    let unit = speed.field("unit").and_then(Value::as_text);
    Some(Fact::Limit(if unit == Some("mph") {
        value * 1.609_344
    } else {
        value
    }))
}

/// What the surface of a track says of its `tracktype`, which Overture does not keep and
/// a cyclist's speed is read from. Measured on Vaud's tracks that OpenStreetMap gives
/// both: of those Overture calls `dirt`, two in three are `grade4` or `grade5`, and those
/// it calls `unpaved` spread from `grade2` to `grade5` around `grade3`; `gravel` and
/// `paved` are the firm grades, which slow no one.
fn surfaced(highway: &str, surface: Option<&str>) -> Option<Fact> {
    match (highway, surface?) {
        ("track", "dirt") => Some(Fact::Tag("tracktype", "grade4")),
        ("track", "unpaved") => Some(Fact::Tag("tracktype", "grade3")),
        _ => None,
    }
}

/// Numbers the junctions in the order of their nodes and cuts the pieces into edges
/// between them: the junctions' positions, the edges, and whether each is a structure.
fn cut(pieces: &Pieces) -> (Vec<Point>, Vec<Way>, Vec<bool>) {
    // Every mention of a node, those of one node together, the first read first.
    let mut mentions: Vec<(Node, usize)> = pieces
        .nodes
        .iter()
        .map(|&(position, node)| (node, position))
        .collect();
    mentions.par_sort_unstable();
    let is_end = |position: usize| {
        position == 0
            || pieces.ends.binary_search(&position).is_ok()
            || pieces.ends.binary_search(&(position + 1)).is_ok()
    };
    // A node is a junction if it is named twice or ends a piece, and it is where the first
    // piece to name it says: pieces meet at one point whatever their own lines say.
    let mut junctions = Vec::new();
    let mut points = Vec::new();
    for group in mentions.chunk_by(|a, b| a.0 == b.0) {
        if group.len() > 1 || is_end(group[0].1) {
            junctions.push(group[0].0);
            points.push(pieces.points[group[0].1]);
        }
    }
    drop(mentions);

    let mut edges = Vec::new();
    let mut structures = Vec::new();
    let mut nodes = pieces.nodes.iter().peekable();
    for (piece, &end) in pieces.ends.iter().enumerate() {
        let mut tail: Option<(u32, usize)> = None;
        while let Some(&(position, node)) = nodes.next_if(|&&(position, _)| position < end) {
            let Ok(head) = junctions.binary_search(&node) else {
                continue;
            };
            let head = u32::try_from(head).expect("fewer than 2^32 vertices");
            if let Some((tail, from)) = tail {
                let mut shape = pieces.points[from..=position].to_vec();
                shape[0] = points[tail as usize];
                *shape.last_mut().expect("two points at least") = points[head as usize];
                let mut edge = |tail: u32, head: u32, shape: Vec<Point>| {
                    edges.push(Way {
                        tail,
                        head,
                        shape,
                        heights: Vec::new(),
                        stretches: Vec::new(),
                        speeds: pieces.speeds[piece],
                        class: pieces.classes[piece],
                    });
                    structures.push(pieces.structures[piece]);
                };
                if tail != head {
                    edge(tail, head, shape);
                } else if shape.len() > 2 {
                    // A loop, split at its middle by a vertex of its own.
                    let middle = shape.len() / 2;
                    let vertex = u32::try_from(points.len()).expect("fewer than 2^32 vertices");
                    points.push(shape[middle]);
                    edge(tail, vertex, shape[..=middle].to_vec());
                    edge(vertex, head, shape[middle..].to_vec());
                }
            }
            tail = Some((head, position));
        }
    }
    (points, edges, structures)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Value {
        Value::Text(text.to_owned())
    }

    fn group(fields: &[(&str, Value)]) -> Value {
        Value::Group(
            fields
                .iter()
                .map(|(name, value)| ((*name).to_owned(), Some(value.clone())))
                .collect(),
        )
    }

    fn list(elements: &[Value]) -> Value {
        Value::List(elements.iter().cloned().map(Some).collect())
    }

    fn texts(texts: &[&str]) -> Value {
        list(&texts.iter().map(|value| text(value)).collect::<Vec<_>>())
    }

    /// An access restriction of this type, under these conditions.
    fn access(access_type: &str, when: &[(&str, Value)]) -> Value {
        group(&[("access_type", text(access_type)), ("when", group(when))])
    }

    /// A line running east from 7°E 46°N, a point every hundred metres or so.
    fn line(points: i32) -> Vec<Point> {
        (0..points)
            .map(|step| Point::from_degrees(7.0 + f64::from(step) * 0.0013, 46.0))
            .collect()
    }

    fn residential(shape: Vec<Point>, connectors: &[(u128, f64)], rules: Vec<Rule>) -> Segment {
        Segment {
            shape,
            connectors: connectors.to_vec(),
            rules,
            highway: highway("residential").unwrap(),
        }
    }

    fn pieces(segments: Vec<Segment>) -> Pieces {
        let mut pieces = Pieces::default();
        for (row, segment) in segments.into_iter().enumerate() {
            segment.cut(0, row as u64, &mut pieces);
        }
        pieces
    }

    #[test]
    fn a_restriction_is_the_tag_openstreetmap_has_for_it() {
        let tags = |rule: Value| restriction(&rule);
        assert_eq!(tags(access("denied", &[])), [Fact::Tag("access", "no")]);
        assert_eq!(
            tags(access("allowed", &[("recognized", texts(&["as_private"]))])),
            [Fact::Tag("access", "private")]
        );
        assert_eq!(
            tags(access(
                "allowed",
                &[
                    ("using", texts(&["at_destination"])),
                    ("mode", texts(&["motor_vehicle"]))
                ]
            )),
            [Fact::Tag("motor_vehicle", "destination")]
        );
        assert_eq!(
            tags(access(
                "designated",
                &[("mode", texts(&["foot", "bicycle"]))]
            )),
            [
                Fact::Tag("bicycle", "designated"),
                Fact::Tag("foot", "designated")
            ]
        );
        assert_eq!(
            tags(access("denied", &[("mode", texts(&["car", "motorcycle"]))])),
            [Fact::Tag("motorcar", "no")]
        );
        // Closed to lorries, or at night, is open to a profile.
        assert_eq!(tags(access("denied", &[("mode", texts(&["hgv"]))])), []);
        assert_eq!(
            tags(access("denied", &[("during", text("22:00-06:00"))])),
            []
        );
    }

    #[test]
    fn a_denied_heading_is_a_one_way() {
        let heading = |heading: &str, modes: Option<&[&str]>| {
            let mut when = vec![("heading", text(heading))];
            when.extend(modes.map(|modes| ("mode", texts(modes))));
            restriction(&access("denied", &when))
        };
        assert_eq!(heading("backward", None), [Fact::Tag("oneway", "yes")]);
        assert_eq!(heading("forward", None), [Fact::Tag("oneway", "-1")]);
        assert_eq!(
            heading("backward", Some(&["motor_vehicle"])),
            [
                Fact::Tag("oneway", "yes"),
                Fact::Tag("oneway:bicycle", "no")
            ]
        );
        assert_eq!(
            heading("backward", Some(&["bicycle"])),
            [Fact::Tag("oneway", "yes")]
        );
        assert_eq!(heading("backward", Some(&["bus"])), []);
    }

    #[test]
    fn a_piece_allows_what_its_tags_allow() {
        let said = |facts: &[Fact]| {
            Said::of(highway("residential").unwrap(), facts.iter().copied())
                .allows()
                .map(|(speeds, _)| speeds)
        };
        let [car, bike, foot] = said(&[]).unwrap();
        assert_eq!((car.forward, bike.forward, foot.forward), (30, 16, 5));
        // A limit in miles an hour is one in kilometres an hour.
        let limit = limit(&group(&[(
            "max_speed",
            group(&[("value", Value::Integer(30)), ("unit", text("mph"))]),
        )]))
        .unwrap();
        assert_eq!(said(&[limit]).unwrap()[0].forward, 43);
        // The first said of a key holds; the mode's own key over `access`.
        let [car, bike, foot] = said(&[
            Fact::Tag("access", "no"),
            Fact::Tag("access", "yes"),
            Fact::Tag("foot", "yes"),
            Fact::Tag("oneway", "yes"),
        ])
        .unwrap();
        assert!(!car.is_open());
        // Pushed, where a walker may go.
        assert_eq!((bike.forward, bike.backward), (4, 4));
        assert_eq!((foot.forward, foot.backward), (5, 5));
        assert_eq!(said(&[Fact::Unbuilt]), None);
        assert_eq!(said(&[Fact::Tag("access", "private")]), None);
        // A link of a class that has links, and a track's surface.
        let motorway = Said::of(highway("motorway").unwrap(), [Fact::Link].into_iter());
        assert_eq!(motorway.tag("highway"), Some("motorway_link"));
        assert_eq!(
            surfaced("track", Some("dirt")),
            Some(Fact::Tag("tracktype", "grade4"))
        );
        assert_eq!(surfaced("residential", Some("dirt")), None);
    }

    #[test]
    fn a_connector_is_known_by_the_bits_of_its_identifier() {
        assert_eq!(
            identifier("53a5bd61-8822-4251-8160-41064b7cbeb2"),
            0x53a5_bd61_8822_4251_8160_4106_4b7c_beb2
        );
        assert_eq!(identifier("0"), hashed("0"));
        assert_ne!(identifier("north"), identifier("south"));
    }

    #[test]
    fn segments_join_at_the_connectors_they_share() {
        // Two streets cross at connector 2, half way along each; connector 5 is named once
        // along the first, by a path left out, and is only shape.
        let across: Vec<Point> = (0..3)
            .map(|step| Point::from_degrees(7.0026, 45.999 + f64::from(step) * 0.001))
            .collect();
        let pieces = pieces(vec![
            residential(line(5), &[(1, 0.0), (2, 0.5), (5, 0.75), (3, 1.0)], vec![]),
            residential(across, &[(4, 0.0), (2, 0.5), (6, 1.0)], vec![]),
        ]);
        let (points, edges, _) = cut(&pieces);
        assert_eq!(points.len(), 5);
        let ends: Vec<(u32, u32, usize)> = edges
            .iter()
            .map(|edge| (edge.tail, edge.head, edge.shape.len()))
            .collect();
        assert_eq!(ends, [(0, 1, 3), (1, 2, 3), (3, 1, 2), (1, 4, 2)]);
        assert_eq!(points[1], Point::from_degrees(7.0026, 46.0));
    }

    #[test]
    fn a_segment_is_cut_where_what_it_says_changes() {
        // A bridge over the second quarter, at a point of the line, and a stretch closed
        // to everyone from three quarters on, which is left out.
        let rule = |from, to, fact| Rule {
            between: Some((from, to)),
            fact,
        };
        let pieces = pieces(vec![residential(
            line(5),
            &[(1, 0.0), (2, 1.0)],
            vec![
                rule(0.25, 0.5, Fact::Structure),
                rule(0.75, 1.0, Fact::Tag("access", "no")),
            ],
        )]);
        assert_eq!(pieces.structures, [false, true, false]);
        let (points, edges, structures) = cut(&pieces);
        assert_eq!(structures, [false, true, false]);
        // The connector at the start and the three cuts; the far connector ends nothing.
        assert_eq!(points.len(), 4);
        let chain: Vec<(Point, Point)> = edges
            .iter()
            .map(|edge| (points[edge.tail as usize], points[edge.head as usize]))
            .collect();
        let line = line(5);
        assert_eq!(
            chain,
            [(line[0], line[1]), (line[1], line[2]), (line[2], line[3])]
        );
    }

    #[test]
    fn a_fraction_between_two_points_of_the_line_adds_one() {
        let pieces = pieces(vec![residential(
            line(2),
            &[(1, 0.0), (2, 0.4), (3, 1.0)],
            vec![],
        )]);
        assert_eq!(pieces.points.len(), 3);
        let (first, middle, last) = (pieces.points[0], pieces.points[1], pieces.points[2]);
        assert!((first.distance(middle) / first.distance(last) - 0.4).abs() < 1e-3);
        // A fraction a hair off a point is the point.
        let pieces = self::pieces(vec![residential(
            line(3),
            &[(1, 0.0), (2, 0.500_001), (3, 1.0)],
            vec![],
        )]);
        assert_eq!(pieces.points, line(3));
    }

    #[test]
    fn a_loop_is_split_at_its_middle() {
        let mut ring = line(3);
        ring.push(Point::from_degrees(7.0013, 46.001));
        ring.push(ring[0]);
        let pieces = pieces(vec![residential(ring, &[(1, 0.0), (1, 1.0)], vec![])]);
        let (points, edges, _) = cut(&pieces);
        assert_eq!(points.len(), 2);
        let ends: Vec<(u32, u32)> = edges.iter().map(|edge| (edge.tail, edge.head)).collect();
        assert_eq!(ends, [(0, 1), (1, 0)]);
    }
}
