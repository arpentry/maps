//! Importing what Overture Maps publishes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arpentry_collection::{Batch, CollectionWriter, Encoder, Feature, Tags, Value, Zooms};
use arpentry_geoparquet::{Columns, Crs, Reader, Value as Cell};
use geo::{Coord, Geometry, LineString, MapCoords};

use crate::ordered::ordered;
use crate::table::{FROM_DEGREES, FROM_METRES};
use crate::{ImportError, ImportSummary, stored};

/// The collection of Overture's features that are points.
pub const OVERTURE_POINTS: &str = "overture.points";

/// The collection of Overture's features that are lines.
pub const OVERTURE_LINES: &str = "overture.lines";

/// The collection of Overture's features that are areas.
pub const OVERTURE_AREAS: &str = "overture.areas";

/// The columns whose cells are tags as they are, under the column's name.
const SCALARS: [&str; 28] = [
    "type",
    "subtype",
    "class",
    "subclass",
    "height",
    "min_height",
    "num_floors",
    "roof_shape",
    "is_underground",
    "has_parts",
    "level",
    "elevation",
    "surface",
    "admin_level",
    "population",
    "wikidata",
    "country",
    "is_land",
    "is_territorial",
    "is_disputed",
    "is_salt",
    "is_intermittent",
    "confidence",
    "operating_status",
    "basic_category",
    "division_id",
    "number",
    "street",
];

/// The columns that nest what a tag is made from, each read by [`nested`].
const NESTED: [&str; 17] = [
    "names",
    "cartography",
    "source_tags",
    "road_flags",
    "rail_flags",
    "level_rules",
    "subclass_rules",
    "access_restrictions",
    "road_surface",
    "routes",
    "capital_of_divisions",
    "sources",
    "websites",
    "phones",
    "emails",
    "brand",
    "addresses",
];

/// The fields of a place's address kept as tags, under their own names.
const ADDRESS: [&str; 3] = ["freeform", "postcode", "locality"];

/// The kinds of division a place can be the capital of, the most senior first.
const DIVISIONS: [&str; 8] = [
    "country",
    "dependency",
    "macroregion",
    "region",
    "macrocounty",
    "county",
    "localadmin",
    "locality",
];

/// Reads GeoParquet files of Overture's themes into [`OVERTURE_POINTS`],
/// [`OVERTURE_LINES`] and [`OVERTURE_AREAS`], each feature in the one its geometry belongs
/// to, as the OpenStreetMap import sorts its own.
///
/// A feature keeps what Overture says of it, flattened into tags, and nothing is
/// translated: what a road or a wood is to a map is the map's business. Its tags are:
///
/// - the scalar columns a map reads, under their own names: `type`, `subtype`, `class`,
///   `height`, `admin_level` and the like, and the `number` and `street` of an address;
///   a file as Overture publishes it has no `type` column, and its features take the type
///   its directory names, `type=<type>`;
/// - `name`, the primary name, and `name:<language>` for each common one;
/// - the OpenStreetMap tags Overture's base theme keeps of the element a feature was made
///   from (`source_tags`), each under its own key, unless a tag above has that key;
/// - a flag of a road or a railway (`is_bridge`, `is_tunnel`, `is_link`, ...) as a tag that
///   is true;
/// - `level` and `subclass`, from the first rule of `level_rules` and `subclass_rules`;
/// - `access_restriction` and `denied_heading`, from the restrictions that hold for everyone
///   at all times: `denied`, or whom the segment is allowed to (`as_private`,
///   `at_destination`, ...), and the heading it is denied in, which makes it one-way;
/// - `road_surface`, from the first rule of `road_surface`;
/// - `ref`, the reference of the first route the segment is part of;
/// - `capital_of`, the most senior kind of division the place is the capital of;
/// - `website`, `phone` and `email`, from a place's `websites`, `phones` and `emails`,
///   several of one separated by `;` as OpenStreetMap separates them, the first first;
/// - `brand` and `brand:wikidata`, the primary name of a place's brand and its item;
/// - `freeform`, `postcode` and `locality`, from the first of a place's `addresses`: the
///   street and number as one line, as Overture writes them, the post code and the town;
/// - `min_zoom` and `max_zoom`, the zooms Overture made a feature's detail for
///   (`cartography`), which is how it tells the bands of its land cover apart;
/// - `dataset`, where the feature first comes from: `OpenStreetMap`, or the name of a set
///   of buildings traced from imagery.
///
/// Overture says each of the first three for a stretch of a segment, which is a road from one
/// junction to the next: a bridge is a few metres of a kilometre of road. A segment is
/// therefore cut where what is said of it changes, and each piece is a feature with the tags
/// that hold along it, so that a tag is true of the whole of the line it is on, as a tag of
/// OpenStreetMap is. The surface is not cut by: no map here draws a road by it.
///
/// The files are read a row group at a time on every core, where their features are
/// encoded too, and written in the order one thread would read them in. Features are stored under their position among
/// those written, files in the order given, so the same files in the same order give the
/// same collections. A feature that is a
/// collection of geometries or several points is left out and counted.
///
/// # Errors
///
/// [`ImportError::UnknownCrs`] and [`ImportError::UnsupportedCrs`] as for any GeoParquet
/// file; [`ImportError::Overture`] for a file that cannot be read, which it names;
/// [`ImportError::UntypedOverture`] for a file that says its features' type nowhere;
/// [`ImportError::Collection`] if a collection cannot be written.
pub fn import_overture(files: &[PathBuf], data: &Path) -> Result<ImportSummary, ImportError> {
    let columns = Columns::Named(
        SCALARS
            .iter()
            .chain(&NESTED)
            .map(|&c| c.to_owned())
            .collect(),
    );
    let mut groups = Vec::new();
    for file in files {
        groups.extend(Group::of(file, &columns)?);
    }
    let mut points = CollectionWriter::create(&data.join(OVERTURE_POINTS))?;
    let mut lines = CollectionWriter::create(&data.join(OVERTURE_LINES))?;
    let mut areas = CollectionWriter::create(&data.join(OVERTURE_AREAS))?;
    let mut summary = ImportSummary::default();
    let encoders = [points.encoder(), lines.encoder(), areas.encoder()];
    let mut id = 0u64;
    ordered(
        groups.into_iter(),
        || encoders.clone(),
        |encoders, group| group.read(encoders).map(Some),
        |read: Read| {
            for (writer, batch) in [&mut points, &mut lines, &mut areas]
                .into_iter()
                .zip(&read.batches)
            {
                writer.append(batch, id)?;
            }
            id += read.features;
            for (reason, count) in read.skipped {
                summary.skip(reason, count);
            }
            Ok(())
        },
    )?;
    // The areas first: they are most of a planet, so what can fail in a finish fails there,
    // and before the others were finished for nothing.
    let areas = areas.finish(None)?.len();
    for (name, count) in [
        (OVERTURE_POINTS, points.finish(None)?.len()),
        (OVERTURE_LINES, lines.finish(None)?.len()),
        (OVERTURE_AREAS, areas),
    ] {
        summary.collections.push((name.to_owned(), count as u64));
    }
    Ok(summary)
}

/// A row group of a file: the unit Parquet decodes independently, and so the unit the
/// files are read by on every core. A file of Overture's has some hundred of them.
struct Group {
    file: Arc<PathBuf>,
    reader: Reader,
    projection: fn(Coord<f64>) -> Coord<f64>,
    measure: Measure,
    /// The type of the file's features, where its directory says it and no column does.
    published: Option<Arc<str>>,
}

/// What a row group gives: its features, encoded for the collection of points, of lines
/// or of areas, each under its position among them in the order of the rows, how many
/// they are, and how many rows gave none, by the reason.
struct Read {
    batches: [Batch; 3],
    features: u64,
    skipped: Vec<(&'static str, u64)>,
}

impl Group {
    /// The row groups of a file, in its order.
    fn of(file: &Path, columns: &Columns) -> Result<Vec<Group>, ImportError> {
        let reader = Reader::open_with(file, columns).map_err(|source| ImportError::Overture {
            path: file.to_path_buf(),
            source,
        })?;
        let (projection, measure): (_, Measure) = match reader.crs() {
            Some(Crs::WebMercator) => (FROM_METRES, planar),
            Some(Crs::Geographic) => (FROM_DEGREES, on_the_ground),
            Some(Crs::Other(crs)) => return Err(ImportError::UnsupportedCrs(crs.clone())),
            Some(_) | None => return Err(ImportError::UnknownCrs),
        };
        // A file as Overture publishes it has no `type` column: its directory says it.
        let published = if reader.columns().iter().any(|name| name == "type") {
            None
        } else {
            let kind = partition(file, "type")
                .ok_or_else(|| ImportError::UntypedOverture(file.to_path_buf()))?;
            Some(Arc::from(kind))
        };
        let file = Arc::new(file.to_path_buf());
        Ok(reader
            .row_groups()
            .into_iter()
            .map(|reader| Group {
                file: Arc::clone(&file),
                reader,
                projection,
                measure,
                published: published.clone(),
            })
            .collect())
    }

    /// Reads the group and encodes its features, which is most of what importing one
    /// costs, with the encoders of the three collections.
    fn read(self, encoders: &mut [Encoder; 3]) -> Result<Read, ImportError> {
        let names = self.reader.columns().to_vec();
        let mut batches = [
            encoders[0].batch(),
            encoders[1].batch(),
            encoders[2].batch(),
        ];
        let mut features = 0u64;
        let mut skipped = [
            ("records without a geometry", 0),
            ("collections of geometries and of points", 0),
            ("areas that enclose nothing", 0),
        ];
        for record in self.reader {
            let record = record.map_err(|source| ImportError::Overture {
                path: PathBuf::clone(&self.file),
                source,
            })?;
            let Some(geometry) = record.geometry else {
                skipped[0].1 += 1;
                continue;
            };
            if !matches!(
                geometry,
                Geometry::Point(_)
                    | Geometry::LineString(_)
                    | Geometry::MultiLineString(_)
                    | Geometry::Polygon(_)
                    | Geometry::MultiPolygon(_)
            ) {
                skipped[1].1 += 1;
                continue;
            }
            let published = self
                .published
                .as_deref()
                .map(|kind| ("type", Some(Cell::Text(kind.to_owned()))));
            let (tags, stretches) = tags(
                names
                    .iter()
                    .map(String::as_str)
                    .zip(record.values)
                    .chain(published),
            );
            let pieces = match geometry {
                Geometry::LineString(line) if !stretches.is_empty() => {
                    cut(&line, &tags, &stretches, self.measure)
                }
                whole => vec![(whole, tags)],
            };
            for (geometry, tags) in pieces {
                let Some(geometry) = stored(geometry.map_coords(self.projection)) else {
                    skipped[2].1 += 1;
                    continue;
                };
                let collection = match geometry {
                    Geometry::Point(_) => 0,
                    Geometry::LineString(_) | Geometry::MultiLineString(_) => 1,
                    _ => 2,
                };
                let feature = Feature {
                    zooms: Zooms::ALL,
                    tags,
                    geometry,
                };
                encoders[collection].encode(features, &feature, &mut batches[collection])?;
                features += 1;
            }
        }
        let skipped = skipped.into_iter().filter(|&(_, n)| n > 0).collect();
        Ok(Read {
            batches,
            features,
            skipped,
        })
    }
}

/// The value of a partition a file is published under. Overture lays its files out in
/// directories named `theme=<theme>/type=<type>`, and says neither in a column.
fn partition<'a>(file: &'a Path, key: &str) -> Option<&'a str> {
    file.ancestors()
        .skip(1)
        .filter_map(|directory| directory.file_name()?.to_str())
        .find_map(|name| name.strip_prefix(key)?.strip_prefix('='))
}

/// A tag that holds for a stretch of a segment.
#[derive(Debug, Clone, PartialEq)]
struct Stretch {
    key: String,
    value: Value,
    /// Where it holds, as fractions of the segment's length from its start; `None` for the
    /// whole of it.
    between: Option<(f64, f64)>,
}

/// The tags of a row, from its cells by column: those that hold for the whole feature, and
/// those of a segment that hold for a stretch of it, which is empty unless some do.
///
/// Of the tags said by stretch, the first said of a place is the one that holds there, as
/// the first rule of a column was the one read before segments were cut.
fn tags<'a>(cells: impl Iterator<Item = (&'a str, Option<Cell>)>) -> (Tags, Vec<Stretch>) {
    let mut tags = Tags::new();
    let mut stretches = Vec::new();
    // The tags of the element a feature was made from, kept for after the others: a tag
    // Overture states itself is the one to read.
    let mut source = None;
    for (column, cell) in cells {
        let Some(cell) = cell else { continue };
        if column == "source_tags" {
            source = Some(cell);
        } else if STRETCHED.contains(&column) {
            stretched(column, &cell, &mut stretches);
        } else if NESTED.contains(&column) {
            nested(column, &cell, &mut tags);
        } else if let Some(value) = scalar(&cell) {
            tags.insert(column, value);
        }
    }
    if let Some(Cell::Map(entries)) = source {
        for (key, value) in entries {
            if let (Cell::Text(key), Some(value)) = (key, value.as_ref().and_then(scalar))
                && tags.get(&key).is_none()
            {
                tags.insert(key, value);
            }
        }
    }
    if stretches.iter().all(|stretch| stretch.between.is_none()) {
        // Nothing to cut by: each tag holds for the whole, the first said of a key.
        for stretch in stretches.drain(..).rev() {
            tags.insert(stretch.key, stretch.value);
        }
    } else {
        // A key said by stretch is said by the stretches alone.
        for stretch in &stretches {
            tags.remove(&stretch.key);
        }
    }
    (tags, stretches)
}

/// The columns that say something of a stretch of a segment, each read by [`stretched`].
const STRETCHED: [&str; 5] = [
    "road_flags",
    "rail_flags",
    "level_rules",
    "subclass_rules",
    "access_restrictions",
];

/// Adds what a column says by stretch.
fn stretched(column: &str, cell: &Cell, stretches: &mut Vec<Stretch>) {
    for rule in cell.elements() {
        let between = between(rule);
        let mut say = |key: &str, value: Value| {
            stretches.push(Stretch {
                key: key.to_owned(),
                value,
                between,
            });
        };
        match column {
            "road_flags" | "rail_flags" => {
                let flags = rule.field("values").into_iter().flat_map(Cell::elements);
                for flag in flags.filter_map(Cell::as_text) {
                    say(flag, Value::Bool(true));
                }
            }
            "level_rules" | "subclass_rules" => {
                if let Some(value) = rule.field("value").and_then(scalar) {
                    say(column.strip_suffix("_rules").unwrap_or(column), value);
                }
            }
            "access_restrictions" => {
                if let Some((key, value)) = restriction(rule) {
                    say(key, Value::from(value));
                }
            }
            _ => {}
        }
    }
}

/// What a restriction says of a segment for everyone at all times, `None` for one that
/// holds for a kind of traveller, a kind of vehicle or a time of day: a street closed to
/// lorries, or at night, is open on a map.
///
/// - `denied_heading`: the heading no one may travel in, so the segment is one-way.
/// - `access_restriction`: `denied`, or for a segment allowed to some, to whom or for what,
///   in Overture's words: `as_private`, `at_destination`, `as_customer`, ...
fn restriction(rule: &Cell) -> Option<(&'static str, &str)> {
    let when = rule.field("when");
    let said = |name: &str| when.and_then(|when| when.field(name));
    if ["mode", "vehicle", "during"]
        .iter()
        .any(|name| said(name).is_some())
    {
        return None;
    }
    let first = |name: &str| said(name)?.elements().find_map(Cell::as_text);
    let to_whom = first("recognized").or_else(|| first("using"));
    match (rule.field("access_type")?.as_text()?, to_whom) {
        ("denied", None) => Some(match said("heading").and_then(Cell::as_text) {
            Some(heading) => ("denied_heading", heading),
            None => ("access_restriction", "denied"),
        }),
        ("allowed" | "designated", Some(to_whom)) => Some(("access_restriction", to_whom)),
        _ => None,
    }
}

/// The stretch a rule holds for, `None` for the whole segment, which a rule says by saying
/// nothing or by naming both its ends.
fn between(rule: &Cell) -> Option<(f64, f64)> {
    let mut ends = rule
        .field("between")?
        .elements()
        .filter_map(|end| match end {
            Cell::Float(end) => Some(*end),
            _ => None,
        });
    let (from, to) = (ends.next()?, ends.next()?);
    (from > NEGLIGIBLE || to < 1.0 - NEGLIGIBLE).then_some((from, to))
}

/// The fraction of a segment below which a stretch is no stretch: a rule that stops a
/// hair short of an end holds to the end, and a piece that short is not written.
const NEGLIGIBLE: f64 = 1e-6;

/// How far apart two positions of a file are, in any unit: lengths are only compared.
type Measure = fn(Coord<f64>, Coord<f64>) -> f64;

fn planar(a: Coord<f64>, b: Coord<f64>) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

/// Between two positions in degrees, a degree of longitude being as much shorter than one
/// of latitude as the cosine of the latitude says. Overture measures a stretch along the
/// ground, and a segment is short enough for this to be that.
fn on_the_ground(a: Coord<f64>, b: Coord<f64>) -> f64 {
    let narrowing = f64::midpoint(a.y, b.y).to_radians().cos();
    ((b.x - a.x) * narrowing).hypot(b.y - a.y)
}

/// A segment cut where what is said of it changes: each piece with the tags of the whole
/// and those of the stretches it lies in, the first said of a key being the one that holds.
fn cut(
    line: &LineString<f64>,
    tags: &Tags,
    stretches: &[Stretch],
    measure: Measure,
) -> Vec<(Geometry<f64>, Tags)> {
    let mut ends: Vec<f64> = stretches
        .iter()
        .filter_map(|stretch| stretch.between)
        .flat_map(|(from, to)| [from, to])
        .chain([0.0, 1.0])
        .map(|end| end.clamp(0.0, 1.0))
        .collect();
    ends.sort_by(f64::total_cmp);
    ends.dedup_by(|a, b| (*a - *b).abs() <= NEGLIGIBLE);
    ends.windows(2)
        .filter_map(|ends| {
            let (from, to) = (ends[0], ends[1]);
            let piece = stretch_of(line, from, to, measure)?;
            let middle = f64::midpoint(from, to);
            let mut tags = tags.clone();
            // Last to first, so that the first said of a key is the one left.
            for stretch in stretches.iter().rev() {
                let holds = stretch
                    .between
                    .is_none_or(|(from, to)| from <= middle && middle <= to);
                if holds {
                    tags.insert(stretch.key.clone(), stretch.value.clone());
                }
            }
            Some((piece.into(), tags))
        })
        .collect()
}

/// The part of a line between two fractions of its length, `None` if it is no line.
fn stretch_of(
    line: &LineString<f64>,
    from: f64,
    to: f64,
    measure: Measure,
) -> Option<LineString<f64>> {
    let total: f64 = line.lines().map(|l| measure(l.start, l.end)).sum();
    let (from, to) = (from * total, to * total);
    let mut piece: Vec<Coord<f64>> = Vec::new();
    let mut walked = 0.0;
    for step in line.lines() {
        let length = measure(step.start, step.end);
        let (start, end) = (walked, walked + length);
        walked = end;
        if end < from || start > to || length == 0.0 {
            continue;
        }
        let at = |distance: f64| {
            let along = ((distance - start) / length).clamp(0.0, 1.0);
            step.start + (step.end - step.start) * along
        };
        for position in [at(from.max(start)), at(to.min(end))] {
            if piece.last() != Some(&position) {
                piece.push(position);
            }
        }
    }
    (piece.len() >= 2).then(|| LineString::new(piece))
}

/// Adds the tags a nested column gives.
fn nested(column: &str, cell: &Cell, tags: &mut Tags) {
    let text = |value: Option<&Cell>| value.and_then(Cell::as_text).map(Value::from);
    match column {
        "names" => {
            if let Some(name) = text(cell.field("primary")) {
                tags.insert("name", name);
            }
            if let Some(Cell::Map(common)) = cell.field("common") {
                for (language, name) in common {
                    if let (Cell::Text(language), Some(Cell::Text(name))) = (language, name) {
                        tags.insert(format!("name:{language}"), name.as_str());
                    }
                }
            }
        }
        "cartography" => {
            for zoom in ["min_zoom", "max_zoom"] {
                if let Some(value) = cell.field(zoom).and_then(scalar) {
                    tags.insert(zoom, value);
                }
            }
        }
        "road_surface" => {
            let first = cell.elements().find_map(|rule| rule.field("value"));
            if let Some(value) = first.and_then(scalar) {
                tags.insert(column, value);
            }
        }
        "routes" => {
            if let Some(reference) = cell.elements().find_map(|route| text(route.field("ref"))) {
                tags.insert("ref", reference);
            }
        }
        "capital_of_divisions" => {
            let kinds: Vec<&str> = cell
                .elements()
                .filter_map(|division| division.field("subtype")?.as_text())
                .collect();
            if let Some(senior) = DIVISIONS.iter().find(|kind| kinds.contains(kind)) {
                tags.insert("capital_of", *senior);
            }
        }
        "sources" => {
            if let Some(dataset) = cell.elements().find_map(|s| text(s.field("dataset"))) {
                tags.insert("dataset", dataset);
            }
        }
        "websites" | "phones" | "emails" => {
            let values: Vec<&str> = cell
                .elements()
                .filter_map(Cell::as_text)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .collect();
            let key = match column {
                "websites" => "website",
                "phones" => "phone",
                _ => "email",
            };
            if !values.is_empty() {
                tags.insert(key, values.join(";"));
            }
        }
        "brand" => {
            if let Some(name) = cell
                .field("names")
                .and_then(|names| text(names.field("primary")))
            {
                tags.insert("brand", name);
            }
            if let Some(item) = text(cell.field("wikidata")) {
                tags.insert("brand:wikidata", item);
            }
        }
        "addresses" => {
            if let Some(address) = cell.elements().next() {
                for field in ADDRESS {
                    if let Some(value) = text(address.field(field)) {
                        tags.insert(field, value);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The value of a cell as a tag carries it, `None` for a cell that nests others.
fn scalar(cell: &Cell) -> Option<Value> {
    Some(match cell {
        Cell::Text(text) => Value::String(text.clone()),
        Cell::Integer(number) => Value::Integer(*number),
        Cell::Float(number) => Value::Float(*number),
        Cell::Bool(flag) => Value::Bool(*flag),
        Cell::List(_) | Cell::Group(_) | Cell::Map(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Cell {
        Cell::Text(text.to_owned())
    }

    fn group(fields: &[(&str, Cell)]) -> Cell {
        Cell::Group(
            fields
                .iter()
                .map(|(name, value)| ((*name).to_owned(), Some(value.clone())))
                .collect(),
        )
    }

    fn list(elements: &[Cell]) -> Cell {
        Cell::List(elements.iter().cloned().map(Some).collect())
    }

    #[test]
    fn the_zooms_a_feature_is_made_for_are_tags() {
        let cartography = group(&[
            ("prominence", Cell::Integer(3)),
            ("min_zoom", Cell::Integer(0)),
            ("max_zoom", Cell::Integer(7)),
        ]);
        let (tags, _) = tags([("cartography", Some(cartography))].into_iter());
        assert_eq!(tags.get("min_zoom"), Some(&Value::Integer(0)));
        assert_eq!(tags.get("max_zoom"), Some(&Value::Integer(7)));
        assert_eq!(tags.get("prominence"), None);
    }

    #[test]
    fn a_file_takes_its_type_from_the_directory_it_is_published_in() {
        let file = Path::new("themes/theme=buildings/type=building_part/part-0.parquet");
        assert_eq!(partition(file, "type"), Some("building_part"));
        assert_eq!(partition(file, "theme"), Some("buildings"));
        assert_eq!(partition(Path::new("box/type=x.parquet"), "type"), None);
    }

    #[test]
    fn flattens_a_segment_into_tags() {
        let (tags, stretches) = tags(
            [
                ("type", Some(text("segment"))),
                ("class", Some(text("primary"))),
                ("subclass", None),
                (
                    "names",
                    Some(group(&[
                        ("primary", text("Rue du Lac")),
                        (
                            "common",
                            Cell::Map(vec![(text("de"), Some(text("Seestrasse")))]),
                        ),
                    ])),
                ),
                (
                    "road_flags",
                    Some(list(&[group(&[(
                        "values",
                        list(&[text("is_bridge"), text("is_link")]),
                    )])])),
                ),
                (
                    "level_rules",
                    Some(list(&[group(&[("value", Cell::Integer(1))])])),
                ),
                ("routes", Some(list(&[group(&[("ref", text("A9"))])]))),
                (
                    "sources",
                    Some(list(&[group(&[("dataset", text("OpenStreetMap"))])])),
                ),
            ]
            .into_iter(),
        );
        let expected: Tags = [
            ("type", Value::from("segment")),
            ("class", Value::from("primary")),
            ("name", Value::from("Rue du Lac")),
            ("name:de", Value::from("Seestrasse")),
            ("is_bridge", Value::from(true)),
            ("is_link", Value::from(true)),
            ("level", Value::from(1i64)),
            ("ref", Value::from("A9")),
            ("dataset", Value::from("OpenStreetMap")),
        ]
        .into_iter()
        .collect();
        assert_eq!(tags, expected);
        assert!(stretches.is_empty());
    }

    /// A rule of a column that says something of a stretch.
    fn rule(fields: &[(&str, Cell)], between: Option<(f64, f64)>) -> Cell {
        let mut fields = fields.to_vec();
        if let Some((from, to)) = between {
            fields.push(("between", list(&[Cell::Float(from), Cell::Float(to)])));
        }
        group(&fields)
    }

    #[test]
    fn cuts_a_segment_where_what_is_said_of_it_changes() {
        let bridge = |between| rule(&[("values", list(&[text("is_bridge")]))], between);
        let level = |between| rule(&[("value", Cell::Integer(1))], between);
        let (tags, stretches) = tags(
            [
                ("class", Some(text("primary"))),
                ("road_flags", Some(list(&[bridge(Some((0.25, 0.5)))]))),
                ("level_rules", Some(list(&[level(Some((0.25, 0.5)))]))),
            ]
            .into_iter(),
        );
        let line = LineString::from(vec![(0.0, 0.0), (40.0, 0.0), (100.0, 0.0)]);
        let pieces = cut(&line, &tags, &stretches, planar);
        let ends: Vec<(f64, f64, bool, bool)> = pieces
            .iter()
            .map(|(geometry, tags)| {
                let Geometry::LineString(piece) = geometry else {
                    panic!("a piece is a line");
                };
                assert_eq!(tags.get("class"), Some(&Value::from("primary")));
                (
                    piece.0[0].x,
                    piece.0[piece.0.len() - 1].x,
                    tags.get("is_bridge").is_some(),
                    tags.get("level").is_some(),
                )
            })
            .collect();
        assert_eq!(
            ends,
            [
                (0.0, 25.0, false, false),
                (25.0, 50.0, true, true),
                (50.0, 100.0, false, false),
            ]
        );
    }

    #[test]
    fn a_rule_over_the_whole_segment_cuts_nothing() {
        let (tags, stretches) = tags(
            [(
                "road_flags",
                Some(list(&[rule(
                    &[("values", list(&[text("is_tunnel")]))],
                    Some((0.0, 1.0)),
                )])),
            )]
            .into_iter(),
        );
        assert!(stretches.is_empty());
        assert_eq!(tags, [("is_tunnel", true)].into_iter().collect());
    }

    #[test]
    fn reads_the_restrictions_that_hold_for_everyone() {
        let restricted = |fields: &[(&str, Cell)]| {
            tags([("access_restrictions", Some(list(&[group(fields)])))].into_iter()).0
        };
        let when = |fields: &[(&str, Cell)]| ("when", group(fields));
        let one_way = restricted(&[
            ("access_type", text("denied")),
            when(&[("heading", text("backward"))]),
        ]);
        assert_eq!(
            one_way,
            [("denied_heading", "backward")].into_iter().collect()
        );
        let private = restricted(&[
            ("access_type", text("allowed")),
            when(&[("recognized", list(&[text("as_private")]))]),
        ]);
        assert_eq!(
            private,
            [("access_restriction", "as_private")].into_iter().collect()
        );
        // Closed to lorries is open on a map.
        let lorries = restricted(&[
            ("access_type", text("denied")),
            when(&[("mode", list(&[text("hgv")]))]),
        ]);
        assert_eq!(lorries, Tags::new());
    }

    #[test]
    fn keeps_the_source_tags_overture_does_not_state_itself() {
        let source = Cell::Map(vec![
            (text("landuse"), Some(text("forest"))),
            (text("type"), Some(text("multipolygon"))),
            (text("name"), Some(text("Bois"))),
        ]);
        // Before the columns it yields to, as a file may order them.
        let (tags, _) = tags(
            [
                ("source_tags", Some(source)),
                ("type", Some(text("land_use"))),
                (
                    "names",
                    Some(group(&[("primary", text("Bois de Sauvabelin"))])),
                ),
            ]
            .into_iter(),
        );
        let expected: Tags = [
            ("type", "land_use"),
            ("name", "Bois de Sauvabelin"),
            ("landuse", "forest"),
        ]
        .into_iter()
        .collect();
        assert_eq!(tags, expected);
    }

    #[test]
    fn keeps_how_a_place_is_reached() {
        let (tags, _) = tags(
            [
                ("type", Some(text("place"))),
                (
                    "websites",
                    Some(list(&[
                        text("https://dieci.ch"),
                        text("https://dieci.ch/menu"),
                    ])),
                ),
                ("phones", Some(list(&[text("+41 21 320 76 64")]))),
                ("emails", Some(list(&[]))),
                (
                    "brand",
                    Some(group(&[
                        ("wikidata", text("Q123")),
                        ("names", group(&[("primary", text("Dieci"))])),
                    ])),
                ),
                (
                    "addresses",
                    Some(list(&[
                        group(&[
                            ("freeform", text("Rue Centrale 10")),
                            ("postcode", text("1003")),
                            ("locality", text("Lausanne")),
                            ("country", text("CH")),
                        ]),
                        group(&[("freeform", text("Rue de Bourg 1"))]),
                    ])),
                ),
            ]
            .into_iter(),
        );
        let expected: Tags = [
            ("type", "place"),
            ("website", "https://dieci.ch;https://dieci.ch/menu"),
            ("phone", "+41 21 320 76 64"),
            ("brand", "Dieci"),
            ("brand:wikidata", "Q123"),
            ("freeform", "Rue Centrale 10"),
            ("postcode", "1003"),
            ("locality", "Lausanne"),
        ]
        .into_iter()
        .collect();
        assert_eq!(tags, expected);
    }

    #[test]
    fn names_the_most_senior_division_a_place_is_the_capital_of() {
        let of = |kind: &str| group(&[("subtype", text(kind))]);
        let (tags, _) = tags(
            [(
                "capital_of_divisions",
                Some(list(&[of("county"), of("country"), of("region")])),
            )]
            .into_iter(),
        );
        assert_eq!(tags, [("capital_of", "country")].into_iter().collect());
    }
}
