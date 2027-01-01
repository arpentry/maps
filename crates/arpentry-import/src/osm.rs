//! Importing an OpenStreetMap PBF file.
//!
//! The file names geometry rather than carrying it: a way lists node identifiers, and a
//! relation lists way identifiers. So the import reads the file in passes, each over the
//! blocks of one kind of element, decoding blocks on every core and handing what they give
//! to one thread in file order:
//!
//! 1. **Relations**, first, because what a way is depends on them. For every way that is a
//!    member of a multipolygon, the import records which of the [`SUBJECTS`] the relation
//!    carries, and for every way that is a member of an administrative boundary, the levels
//!    of the boundaries. It notes every way an area relation will need the nodes of.
//! 2. **Nodes.** Every location goes into a map keyed by node identifier, backed by a mapped
//!    file so that it can be larger than memory. Nodes with tags are `osm.points`.
//! 3. **Ways.** Each is built from the locations and becomes a line or an area. A way gets a
//!    boolean tag `_covered:<key>` for every subject key its multipolygon carries, which
//!    turns "a landuse way that is not already part of a landuse multipolygon" into a test
//!    on the feature alone; and a stretch of administrative boundary gets
//!    [`BOUNDARY_LEVEL`], the lowest level among the boundaries it is a member of, which
//!    turns "a border, and of what" into one too.
//! 4. **Relations** again, now that the ways they reference are known: multipolygons and
//!    boundaries, their rings assembled, are areas.
//!
//! The file must be sorted by type and identifier, as extracts and planets are: the maps
//! the passes fill take keys in increasing order.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use arpentry_collection::{CollectionWriter, Feature, GRID, Tags, Value, Zooms, mercator, snap};
use arpentry_generalize::repair;
use arpentry_osm::geometry::{GeometryBuilder, Store};
use arpentry_osm::pbf::{DataBlock, Decoder, ReadAt, Reader, TagsRef};
use arpentry_osm::{Entity, MemberKind};
use arpentry_store::{Log, Map, RecordMap, SparseMap};
use geo::algorithm::bool_ops::FillRule;
use geo::algorithm::validation::Validation;
use geo::{BooleanOps, Coord, Geometry, LineString, MapCoords, MultiPolygon, Point, Polygon};
use rayon::prelude::*;

use crate::{ImportError, ImportSummary};

/// The collection of nodes with at least one tag.
pub const POINTS: &str = "osm.points";
/// The collection of ways that are not areas.
pub const LINES: &str = "osm.lines";
/// The collection of closed ways that are areas, and of multipolygon and boundary
/// relations with their rings assembled.
pub const AREAS: &str = "osm.areas";

/// The keys a multipolygon relation can carry for the ways that outline it.
///
/// An area can be tagged on the way that outlines it or on the multipolygon that collects
/// those ways, and a way whose relation already carries the key is that relation's outline:
/// drawing both draws one area twice. The import cannot know which keys a map draws, so it
/// records these, the keys areas are drawn by, and leaves the choice to a filter.
pub const SUBJECTS: [&str; 14] = [
    "aeroway",
    "amenity",
    "building",
    "building:part",
    "emergency",
    "historic",
    "landuse",
    "leisure",
    "man_made",
    "natural",
    "office",
    "shop",
    "tourism",
    "waterway",
];

/// The tag a stretch of administrative boundary carries: the lowest `admin_level` among the
/// `boundary=administrative` relations it is a member of, as an integer.
///
/// A border is mapped as ways, and what it is a border of -- countries, states, districts --
/// is mapped as relations that list them. The ways need not say it again, and often do not:
/// the border between the United States and Canada along the 49th parallel is ways tagged
/// with a name and a source, members of both countries, of a state and a province, and of
/// counties on either side. The relation is the area; the way is the border, once, however
/// many areas it divides. So the import writes on the way what its relations say of it,
/// and leaves what to draw it as to a recipe. The lowest level is the one it is drawn at: a
/// border between two countries is also one between two of their states, and is drawn as
/// the first.
pub const BOUNDARY_LEVEL: &str = "_boundary:admin_level";

/// The flag of a way an area relation needs the nodes of, beside the subject bits.
const NEEDED: u32 = 1 << 31;

/// The bit, in a way's flags, of administrative level 1: level `n` sets bit `LEVELS + n - 1`.
/// A bit per level, rather than the lowest level as a number, so that the flags of the
/// relations that hold a way are united as the subject bits are, in any order.
const LEVELS: u32 = 16;

/// The deepest administrative level the flags hold. OpenStreetMap uses 1 to 11.
const DEEPEST: u8 = 15;

// The subject bits, the level bits and `NEEDED` do not overlap.
const _: () = assert!(SUBJECTS.len() <= LEVELS as usize && LEVELS + DEEPEST as u32 <= 31);

/// Locations are stored as the file stores them, in units of 100 nanodegrees, which is
/// lossless and half the size of a pair of floats.
const NANODEGREES: f64 = 1e7;

/// The element kinds, as the two low bits of an identifier.
const NODE: u64 = 0;
const WAY: u64 = 1;
const RELATION: u64 = 2;

/// Whether a closed way is an area, given how to look up its tags.
///
/// The one place the policy is written, so that it is refined here: a closed way is an area
/// unless it carries `highway`, `railway` or `barrier`, which make a loop a line -- a
/// roundabout, a circle line, a fence around a field. `area` overrides that either way,
/// as OpenStreetMap defines it: `area=yes` makes a square of `highway=pedestrian` or a
/// platform the surface it outlines, and `area=no` makes any closed way a line. Read as a
/// line, a square reaches a map as its outline, and a fill drawn from an outline that a tile
/// has cut open closes it with a chord straight across the buildings beside it.
///
/// A closed way that is a `border`, a member of an administrative boundary, is a line as
/// well, unless it outlines something areas are drawn for, one of the [`SUBJECTS`]. The
/// boundary's relation is the area, and the way is the border round an enclave in it -- a
/// commune of one canton inside another. Read as an area, it was drawn as nothing, and its
/// border not at all.
fn is_area<'a>(tag: impl Fn(&str) -> Option<&'a str>, border: bool) -> bool {
    match tag("area") {
        Some("yes") => true,
        Some("no") => false,
        _ => {
            let line = ["highway", "railway", "barrier"]
                .iter()
                .any(|key| tag(key).is_some());
            let outline = SUBJECTS.iter().any(|key| tag(key).is_some());
            !line && (!border || outline)
        }
    }
}

/// Whether a relation describes an area, given how to look up its tags: a multipolygon or a
/// boundary. A coastline is not assembled, being a continent's worth of rings.
fn is_area_relation<'a>(tag: impl Fn(&str) -> Option<&'a str>) -> bool {
    matches!(tag("type"), Some("multipolygon" | "boundary")) && tag("natural") != Some("coastline")
}

/// The level of an administrative boundary relation, given how to look up its tags: its
/// `admin_level`, when it is an area relation tagged `boundary=administrative` and the
/// level is a whole number from 1 to [`DEEPEST`]. These are the boundaries the import
/// assembles into `osm.areas` as administrative areas, so a way is drawn as the border of
/// exactly the areas that hold it. A relation of another kind that lists the same ways --
/// a `multilinestring` collecting a border's sections, say -- adds nothing, since the
/// countries on either side list them too.
fn boundary_level<'a>(tag: impl Fn(&str) -> Option<&'a str> + Copy) -> Option<u8> {
    if !is_area_relation(tag) || tag("boundary") != Some("administrative") {
        return None;
    }
    let level: u8 = tag("admin_level")?.trim().parse().ok()?;
    (1..=DEEPEST).contains(&level).then_some(level)
}

/// The flag that records a boundary at `level` holds a way.
fn level_flag(level: u8) -> u32 {
    1 << (LEVELS + u32::from(level) - 1)
}

/// The lowest administrative level among the boundaries a way's flags say hold it.
fn lowest_level(flags: u32) -> Option<u8> {
    let levels = (flags >> LEVELS) & ((1 << DEEPEST) - 1);
    if levels == 0 {
        return None;
    }
    u8::try_from(levels.trailing_zeros() + 1).ok()
}

/// The identifier a feature is stored under: the element's, shifted left by two, with its
/// kind in the two low bits, so that identifiers are unique across the three collections.
#[expect(
    clippy::cast_sign_loss,
    reason = "the bits of the identifier, which the file never writes negative"
)]
fn id(element: i64, kind: u64) -> u64 {
    ((element as u64) << 2) | kind
}

/// Reads an OpenStreetMap PBF file into `osm.points`, `osm.lines` and `osm.areas` in
/// `data`.
///
/// # Errors
///
/// [`ImportError::Osm`] if the file cannot be read, [`ImportError::Unsorted`] if it is not
/// sorted by type and identifier, and [`ImportError::Collection`] or [`ImportError::Io`] if
/// the collections or the scratch files cannot be written. Nothing is published before the
/// whole file is read; the three are then published one after another, so a disk that fills
/// up at the last leaves it older than the others.
pub fn import_osm<S: ReadAt>(source: S, data: &Path) -> Result<ImportSummary, ImportError> {
    let reader = Reader::new(source)?;
    fs::create_dir_all(data)?;
    let scratch = tempfile::Builder::new()
        .prefix(".import-")
        .tempdir_in(data)?;
    let survey = survey(&reader)?;
    let mut summary = ImportSummary::default();

    let mut points = CollectionWriter::create(&data.join(POINTS))?;
    let mut lines = CollectionWriter::create(&data.join(LINES))?;
    let mut areas = CollectionWriter::create(&data.join(AREAS))?;

    let mut locations: SparseMap<[i32; 2]> = SparseMap::open(&scratch.path().join("locations"))?;
    ordered(&reader, &survey.nodes, nodes, |block| {
        for (node, location) in block.locations {
            insert(&mut locations, node, location, "nodes")?;
        }
        for (id, feature) in &block.points {
            points.add(*id, feature)?;
        }
        Ok(())
    })?;

    fs::create_dir_all(scratch.path().join("members"))?;
    let mut members: Members = RecordMap::new(
        SparseMap::open(&scratch.path().join("members/positions"))?,
        Log::open(&scratch.path().join("members/records"))?,
    );
    ordered(
        &reader,
        &survey.ways,
        |block| ways(block, &locations, &survey.flags),
        |block| {
            for (way, refs) in block.members {
                insert(&mut members, way, refs, "ways")?;
            }
            for (id, feature) in &block.lines {
                lines.add(*id, feature)?;
            }
            for (id, feature) in &block.areas {
                areas.add(*id, feature)?;
            }
            for (reason, count) in block.skipped {
                summary.skip(reason, count);
            }
            Ok(())
        },
    )?;

    let lookup = Lookup {
        locations: &locations,
        members: &members,
    };
    ordered(
        &reader,
        &survey.relations,
        |block| relations(block, lookup),
        |block| {
            for (id, feature) in &block.areas {
                areas.add(*id, feature)?;
            }
            for (reason, count) in block.skipped {
                summary.skip(reason, count);
            }
            Ok(())
        },
    )?;

    for (name, writer) in [(POINTS, points), (LINES, lines), (AREAS, areas)] {
        let collection = writer.finish(None)?;
        summary
            .collections
            .push((name.to_owned(), collection.len() as u64));
    }
    Ok(summary)
}

/// Inserts into a map filled in file order, turning a key out of order into what it means.
fn insert<V>(map: &mut impl Map<V>, element: i64, value: V, what: &str) -> Result<(), ImportError> {
    let Ok(key) = u64::try_from(element) else {
        return Err(ImportError::Unsorted(format!(
            "{what} with negative identifiers"
        )));
    };
    map.insert(key, value).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            ImportError::Unsorted(format!("{what} out of order at {element}"))
        } else {
            ImportError::Io(error)
        }
    })
}

/// What the import needs to know before it reads the elements: which blocks hold which
/// kind, and what the relations say about their member ways.
struct Survey {
    nodes: Vec<usize>,
    ways: Vec<usize>,
    relations: Vec<usize>,
    /// For each way a relation mentions: the subject keys its multipolygon carries, the
    /// levels of the administrative boundaries that hold it, and [`NEEDED`] when an area
    /// relation needs its nodes.
    flags: HashMap<i64, u32>,
}

/// The first pass: decodes every block and walks only its relations.
fn survey<S: ReadAt>(reader: &Reader<S>) -> Result<Survey, ImportError> {
    struct Block {
        index: usize,
        kinds: [bool; 3],
        flags: Vec<(i64, u32)>,
    }
    let blocks = (0..reader.len())
        .into_par_iter()
        .map_init(Decoder::new, |decoder, index| {
            let block = decoder.block(reader, index)?;
            let Some(data) = block.data() else {
                return Ok(Block {
                    index,
                    kinds: [false; 3],
                    flags: Vec::new(),
                });
            };
            let mut flags = Vec::new();
            for relation in data.relations() {
                let tags = relation.tags();
                let tag = |key: &str| tags.get(key);
                let mut mask = 0;
                if tag("type") == Some("multipolygon") {
                    for (bit, key) in SUBJECTS.iter().enumerate() {
                        if tag(key).is_some() {
                            mask |= 1 << bit;
                        }
                    }
                }
                if is_area_relation(tag) {
                    mask |= NEEDED;
                }
                if let Some(level) = boundary_level(tag) {
                    mask |= level_flag(level);
                }
                if mask != 0 {
                    flags.extend(
                        relation
                            .members()
                            .filter(|member| member.kind == MemberKind::Way)
                            .map(|member| (member.reference, mask)),
                    );
                }
            }
            Ok(Block {
                index,
                kinds: [
                    data.nodes().next().is_some(),
                    data.ways().next().is_some(),
                    data.relations().next().is_some(),
                ],
                flags,
            })
        })
        .collect::<Result<Vec<Block>, arpentry_osm::Error>>()?;

    let mut survey = Survey {
        nodes: Vec::new(),
        ways: Vec::new(),
        relations: Vec::new(),
        flags: HashMap::new(),
    };
    for block in blocks {
        for (kind, list) in
            block
                .kinds
                .iter()
                .zip([&mut survey.nodes, &mut survey.ways, &mut survey.relations])
        {
            if *kind {
                list.push(block.index);
            }
        }
        for (way, mask) in block.flags {
            *survey.flags.entry(way).or_default() |= mask;
        }
    }
    Ok(survey)
}

/// Decodes the blocks at `indices` on every core, runs `produce` on each, and hands what it
/// returns to `consume` on this thread, in the order of `indices` ([`crate::ordered`]).
fn ordered<S: ReadAt, T: Send>(
    reader: &Reader<S>,
    indices: &[usize],
    produce: impl Fn(&DataBlock) -> T + Sync,
    consume: impl FnMut(T) -> Result<(), ImportError>,
) -> Result<(), ImportError> {
    crate::ordered::ordered(
        indices.iter().copied(),
        Decoder::new,
        |decoder, index| Ok(decoder.block(reader, index)?.data().map(&produce)),
        consume,
    )
}

/// What a block of nodes gives: every location, and the nodes with tags as features.
struct Nodes {
    locations: Vec<(i64, [i32; 2])>,
    points: Vec<(u64, Feature)>,
}

fn nodes(block: &DataBlock) -> Nodes {
    let mut output = Nodes {
        locations: Vec::new(),
        points: Vec::new(),
    };
    for node in block.nodes() {
        let coord = node.coord();
        output.locations.push((node.id(), fixed(coord)));
        let tags = node.tags();
        if !tags.is_empty() {
            output.points.push((
                id(node.id(), NODE),
                Feature {
                    zooms: Zooms::ALL,
                    tags: tags_of(&tags),
                    geometry: Point::from(metres(coord)).into(),
                },
            ));
        }
    }
    output
}

/// What a block of ways gives: the lines, the areas, the references of the ways an area
/// relation needs, and what was left out.
struct Ways {
    lines: Vec<(u64, Feature)>,
    areas: Vec<(u64, Feature)>,
    members: Vec<(i64, Vec<u64>)>,
    skipped: Vec<(&'static str, u64)>,
}

fn ways(block: &DataBlock, locations: &SparseMap<[i32; 2]>, flags: &HashMap<i64, u32>) -> Ways {
    let mut output = Ways {
        lines: Vec::new(),
        areas: Vec::new(),
        members: Vec::new(),
        skipped: Vec::new(),
    };
    let (mut missing, mut degenerate) = (0, 0);
    for way in block.ways() {
        let refs: Vec<i64> = way.refs().collect();
        let flag = flags.get(&way.id()).copied().unwrap_or(0);
        if flag & NEEDED != 0 {
            #[expect(clippy::cast_sign_loss, reason = "the bits, which decode reverses")]
            output
                .members
                .push((way.id(), refs.iter().map(|node| *node as u64).collect()));
        }
        let tags = way.tags();
        let level = lowest_level(flag);
        // An untagged way is geometry for something else -- a relation's ring -- and is
        // drawn, if at all, as that. Except a stretch of administrative boundary: the
        // relation is drawn as an area, but its border is drawn way by way.
        if tags.is_empty() && level.is_none() {
            continue;
        }
        let Some(coords) = line(&refs, locations) else {
            missing += 1;
            continue;
        };
        let mut owned = tags_of(&tags);
        for (bit, key) in SUBJECTS.iter().enumerate() {
            if flag & (1 << bit) != 0 {
                owned.insert(format!("_covered:{key}"), Value::Bool(true));
            }
        }
        if let Some(level) = level {
            owned.insert(BOUNDARY_LEVEL, Value::Integer(i64::from(level)));
        }
        let closed = refs.len() >= 4 && refs.first() == refs.last();
        if closed && is_area(|key| tags.get(key), level.is_some()) {
            match area(Polygon::new(LineString::new(coords), Vec::new())) {
                Some(geometry) => output
                    .areas
                    .push((id(way.id(), WAY), feature(owned, geometry))),
                None => degenerate += 1,
            }
        } else if coords.len() >= 2 {
            let geometry = LineString::new(coords).into();
            output
                .lines
                .push((id(way.id(), WAY), feature(owned, geometry)));
        } else {
            degenerate += 1;
        }
    }
    output
        .skipped
        .push(("ways that reference a node the file lacks", missing));
    output
        .skipped
        .push(("ways that enclose nothing or go nowhere", degenerate));
    output
}

/// What a block of relations gives: the areas, and what was left out.
struct Relations {
    areas: Vec<(u64, Feature)>,
    skipped: Vec<(&'static str, u64)>,
}

fn relations(block: &DataBlock, lookup: Lookup<'_>) -> Relations {
    let mut output = Relations {
        areas: Vec::new(),
        skipped: Vec::new(),
    };
    let mut broken = 0;
    let builder = GeometryBuilder::with_store(lookup);
    for relation in block.relations() {
        let tags = relation.tags();
        // A relation that says only what type it is describes an area tagged elsewhere.
        if !is_area_relation(|key| tags.get(key)) || tags.len() < 2 {
            continue;
        }
        match builder.geometry(&Entity::Relation(relation.to_relation())) {
            Some(Geometry::MultiPolygon(polygons)) if !polygons.0.is_empty() => {
                // Assembly gives each outer ring, and each island in a hole, a polygon of
                // its own, and neighbouring ones can overlap or share an edge. Their union is
                // the area the relation describes, as polygons that do neither, and it is
                // taken once the area has been projected, so that it is settled on the grid.
                // Even-odd, as a multipolygon is read: a ring that goes back on itself
                // through a node encloses a hole, whichever way it winds. United, the rings
                // wind as a valid polygon's do, and settling may unite them again by either
                // rule.
                let mut polygons = settled(&polygons.map_coords(metres).boolean_op_with_fill_rule(
                    &MultiPolygon::new(Vec::new()),
                    geo::OpType::Union,
                    FillRule::EvenOdd,
                ));
                let geometry = match polygons.len() {
                    0 => {
                        broken += 1;
                        continue;
                    }
                    1 => Geometry::Polygon(polygons.remove(0)),
                    _ => Geometry::MultiPolygon(MultiPolygon::new(polygons)),
                };
                output.areas.push((
                    id(relation.id(), RELATION),
                    feature(tags_of(&tags), geometry),
                ));
            }
            _ => broken += 1,
        }
    }
    output
        .skipped
        .push(("relations whose rings do not close", broken));
    output
}

fn feature(tags: Tags, geometry: Geometry<f64>) -> Feature {
    Feature {
        zooms: Zooms::ALL,
        tags,
        geometry,
    }
}

/// The tags of an element, as they are: every value a string.
fn tags_of(tags: &TagsRef<'_>) -> Tags {
    tags.iter()
        .map(|(key, value)| (key, Value::from(value)))
        .collect()
}

/// The positions of a way's nodes in metres, the steps that go nowhere taken out; `None`
/// when the file lacks one of them.
fn line(refs: &[i64], locations: &SparseMap<[i32; 2]>) -> Option<Vec<Coord<f64>>> {
    let mut coords: Vec<Coord<f64>> = Vec::with_capacity(refs.len());
    for node in refs {
        let location = u64::try_from(*node)
            .ok()
            .and_then(|node| locations.get(node))?;
        let coord = from_fixed(location);
        if coords.last() != Some(&coord) {
            coords.push(coord);
        }
    }
    Some(coords)
}

/// The area a closed way encloses, as a valid polygon, or several when its ring crosses
/// itself; `None` when it encloses nothing.
///
/// An invalid ring is re-noded through the boolean operations with an even-odd fill, which
/// splits a figure eight into the two polygons it draws.
fn area(polygon: Polygon<f64>) -> Option<Geometry<f64>> {
    if polygon.is_valid() {
        return Some(polygon.into());
    }
    let mut repaired = settled(&polygon.boolean_op_with_fill_rule(
        &MultiPolygon::new(Vec::new()),
        geo::OpType::Union,
        FillRule::EvenOdd,
    ));
    match repaired.len() {
        0 => None,
        1 => repaired.pop().map(Geometry::Polygon),
        _ => Some(MultiPolygon::new(repaired).into()),
    }
}

/// The polygons a boolean operation gave, moved onto the grid and made valid there.
///
/// An operation puts a vertex wherever two edges cross, which is rarely a point of the grid,
/// and moving it there when the polygon is stored can make two rings cross again. Snapping
/// first and uniting once more is snap rounding: the second union has only the few edges the
/// snapping moved to repair, and what it gives lies on the grid all but everywhere.
fn settled(polygons: &MultiPolygon<f64>) -> Vec<Polygon<f64>> {
    repair(&snap(polygons)).0
}

/// A location as the file stores it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "degrees times 10^7 lie within ±1.8 × 10^9, inside an i32"
)]
fn fixed(coord: Coord<f64>) -> [i32; 2] {
    [
        (coord.x * NANODEGREES).round() as i32,
        (coord.y * NANODEGREES).round() as i32,
    ]
}

/// A location in degrees.
fn degrees(location: [i32; 2]) -> Coord<f64> {
    Coord {
        x: f64::from(location[0]) / NANODEGREES,
        y: f64::from(location[1]) / NANODEGREES,
    }
}

/// A location in metres, on the grid a collection stores coordinates on.
///
/// Snapped here, before a way's ring is built, so that what is repaired is what is stored:
/// a ring made valid in real coordinates can cross itself once its vertices move to the
/// grid, and one repaired on the grid stays as it is.
fn from_fixed(location: [i32; 2]) -> Coord<f64> {
    let metres = metres(degrees(location));
    Coord {
        x: (metres.x / GRID).round() * GRID,
        y: (metres.y / GRID).round() * GRID,
    }
}

fn metres(coord: Coord<f64>) -> Coord<f64> {
    let [x, y] = mercator::from_degrees(coord.x, coord.y);
    Coord { x, y }
}

/// The references of the ways an area relation needs, by way.
type Members = RecordMap<Vec<u64>, SparseMap<u64>>;

/// What assembling a relation reads: the locations of nodes, in degrees, and the references
/// of the ways it needs.
///
/// In degrees because that is what the builder is written for and tested in. Deciding which
/// ring is a hole leans on containment, and a node where an inner ring touches the outer one
/// can tip it once the node has been projected and snapped: the osm-testdata case of an
/// inner ring touching the outer in a single node lost its hole that way. The assembled area
/// is projected and settled onto the grid afterwards.
#[derive(Clone, Copy)]
struct Lookup<'a> {
    locations: &'a SparseMap<[i32; 2]>,
    members: &'a Members,
}

impl Store for Lookup<'_> {
    fn coord(&self, node: i64) -> Option<Coord<f64>> {
        let location = self.locations.get(u64::try_from(node).ok()?)?;
        Some(degrees(location))
    }

    #[expect(
        clippy::cast_possible_wrap,
        reason = "the bits the way was stored with"
    )]
    fn refs(&self, way: i64) -> Option<Cow<'_, [i64]>> {
        let refs = self.members.get(u64::try_from(way).ok()?)?;
        Some(Cow::Owned(
            refs.into_iter().map(|node| node as i64).collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{boundary_level, is_area, level_flag, lowest_level};

    /// How to look up a tag among these.
    fn lookup(tags: &[(&str, &'static str)]) -> impl Fn(&str) -> Option<&'static str> + Copy {
        move |key| {
            tags.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, value)| *value)
        }
    }

    fn closed_way_is_area(tags: &[(&str, &'static str)]) -> bool {
        is_area(lookup(tags), false)
    }

    /// The lowest level the import records for a way held by relations with these tags,
    /// united in the order given, as the survey unites them.
    fn recorded(relations: &[&[(&str, &'static str)]]) -> Option<u8> {
        let flags = relations
            .iter()
            .filter_map(|tags| boundary_level(lookup(tags)))
            .fold(0, |flags, level| flags | level_flag(level));
        lowest_level(flags)
    }

    const COUNTRY: &[(&str, &str)] = &[
        ("type", "boundary"),
        ("boundary", "administrative"),
        ("admin_level", "2"),
    ];
    const STATE: &[(&str, &str)] = &[
        ("type", "boundary"),
        ("boundary", "administrative"),
        ("admin_level", "4"),
    ];
    const COUNTY: &[(&str, &str)] = &[
        ("type", "boundary"),
        ("boundary", "administrative"),
        ("admin_level", "6"),
    ];

    #[test]
    fn a_way_in_boundaries_of_several_levels_is_recorded_at_the_lowest() {
        // The 49th parallel west of the Red River: two countries, a state and a province,
        // and a county on either side, in whatever order the file lists them.
        assert_eq!(recorded(&[COUNTY, STATE, COUNTRY, STATE, COUNTY]), Some(2));
        assert_eq!(recorded(&[COUNTY, STATE]), Some(4));
        assert_eq!(recorded(&[COUNTY]), Some(6));
        assert_eq!(recorded(&[]), None);
    }

    #[test]
    fn only_an_administrative_boundary_with_a_level_records_one() {
        let multipolygon = [
            ("type", "multipolygon"),
            ("boundary", "administrative"),
            ("admin_level", "8"),
        ];
        assert_eq!(boundary_level(lookup(&multipolygon)), Some(8));
        // The sections of a border collected apart from the countries on either side.
        let sections = [
            ("type", "multilinestring"),
            ("boundary", "administrative"),
            ("admin_level", "2"),
        ];
        assert_eq!(boundary_level(lookup(&sections)), None);
        let timezone = [("type", "boundary"), ("boundary", "timezone")];
        assert_eq!(boundary_level(lookup(&timezone)), None);
        let disputed = [
            ("type", "boundary"),
            ("boundary", "disputed"),
            ("admin_level", "2"),
        ];
        assert_eq!(boundary_level(lookup(&disputed)), None);
        // A level that is missing, not a number, or deeper than the flags hold.
        for level in [None, Some("4;6"), Some("0"), Some("16")] {
            let mut tags = vec![("type", "boundary"), ("boundary", "administrative")];
            tags.extend(level.map(|level| ("admin_level", level)));
            assert_eq!(boundary_level(lookup(&tags)), None, "{level:?}");
        }
        assert_eq!(recorded(&[&sections, COUNTY]), Some(6));
    }

    #[test]
    fn every_level_has_a_flag_of_its_own() {
        for level in 1..=super::DEEPEST {
            assert_eq!(lowest_level(level_flag(level)), Some(level));
            assert_eq!(level_flag(level) & super::NEEDED, 0);
            assert!(level_flag(level).trailing_zeros() >= super::LEVELS);
        }
        // The other flags of a way are not levels.
        assert_eq!(lowest_level(super::NEEDED | 0b11), None);
    }

    #[test]
    fn a_closed_border_is_a_line_unless_it_outlines_an_area() {
        let border = |tags: &[(&str, &'static str)]| is_area(lookup(tags), true);
        // An enclave's ring, tagged or not.
        assert!(!border(&[]));
        assert!(!border(&[
            ("boundary", "administrative"),
            ("admin_level", "4")
        ]));
        // An island's coast, or a lake, that a boundary is drawn round.
        assert!(border(&[("natural", "coastline")]));
        assert!(border(&[("natural", "water")]));
        assert!(border(&[("boundary", "administrative"), ("area", "yes")]));
        // A way that is no border is an area as it was.
        assert!(closed_way_is_area(&[("boundary", "administrative")]));
    }

    #[test]
    fn a_closed_way_is_an_area_unless_it_is_a_highway_a_railway_or_a_barrier() {
        assert!(closed_way_is_area(&[("building", "yes")]));
        assert!(!closed_way_is_area(&[("highway", "residential")]));
        assert!(!closed_way_is_area(&[("railway", "rail")]));
        assert!(!closed_way_is_area(&[("barrier", "fence")]));
    }

    #[test]
    fn area_decides_either_way() {
        assert!(closed_way_is_area(&[
            ("highway", "pedestrian"),
            ("area", "yes")
        ]));
        assert!(closed_way_is_area(&[
            ("railway", "platform"),
            ("area", "yes")
        ]));
        assert!(!closed_way_is_area(&[("leisure", "track"), ("area", "no")]));
    }
}
