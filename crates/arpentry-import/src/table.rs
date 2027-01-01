//! What the importers of a table share.
//!
//! A shapefile and a GeoParquet file are each a table of features: a record is one geometry
//! and the attributes beside it, and the whole file is read into one collection. Their
//! importers differ in how they read a record and what they know of its coordinates; the
//! rest, from a record to a stored feature, is here.

use std::path::Path;

use arpentry_collection::{CollectionWriter, Feature, Tags, Zooms, mercator};
use geo::{Coord, Geometry, MapCoords};

use crate::{ImportError, ImportSummary, stored};

/// Carries a coordinate as the file states it into the Web Mercator metres a collection
/// stores.
pub(crate) type Projection = fn(Coord<f64>) -> Coord<f64>;

/// For a file in Web Mercator metres, which are stored as they are.
pub(crate) const FROM_METRES: Projection = |coord| coord;

/// For a file in longitude and latitude.
pub(crate) const FROM_DEGREES: Projection =
    |coord| Coord::from(mercator::from_degrees(coord.x, coord.y));

/// A record of a table, as its importer read it.
pub(crate) struct Row {
    /// The identifier the feature is stored under.
    pub(crate) id: u64,
    pub(crate) geometry: Option<Geometry<f64>>,
    pub(crate) tags: Tags,
}

/// Writes the rows into the collection `name` in `data`, each geometry projected and, if
/// it is an area, made valid on the grid it is stored on.
///
/// A row without a geometry, an area that encloses nothing once it is made valid, and a
/// collection of geometries, which a feature cannot be, are left out and counted.
///
/// # Errors
///
/// What reading a row fails with, and [`ImportError::Collection`] if the collection cannot
/// be written, which includes two rows with the same identifier.
pub(crate) fn import_rows(
    rows: impl Iterator<Item = Result<Row, ImportError>>,
    projection: Projection,
    name: &str,
    data: &Path,
) -> Result<ImportSummary, ImportError> {
    let mut writer = CollectionWriter::create(&data.join(name))?;
    let mut summary = ImportSummary::default();
    for row in rows {
        let Row { id, geometry, tags } = row?;
        let Some(geometry) = geometry else {
            summary.skip("records without a geometry", 1);
            continue;
        };
        if let Geometry::GeometryCollection(_) = geometry {
            summary.skip("collections of geometries", 1);
            continue;
        }
        let Some(geometry) = stored(geometry.map_coords(projection)) else {
            summary.skip("areas that enclose nothing", 1);
            continue;
        };
        let feature = Feature {
            zooms: Zooms::ALL,
            tags,
            geometry,
        };
        writer.add(id, &feature)?;
    }
    let collection = writer.finish(None)?;
    summary
        .collections
        .push((name.to_owned(), collection.len() as u64));
    Ok(summary)
}
