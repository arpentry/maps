//! Importers: files in some format, written as collections.
//!
//! Data enters the pipeline one way. An importer reads a file in its format and writes
//! collections through a [`CollectionWriter`](arpentry_collection::CollectionWriter), and
//! importers share nothing but that writer, so adding a format changes nothing else.
//!
//! - [`import_osm`] reads an OpenStreetMap PBF file into three collections: `osm.points`,
//!   `osm.lines` and `osm.areas`.
//! - [`import_shapefile`] reads a shapefile into one collection: the coastline's water
//!   polygons, above all, which are distributed in that format.
//! - [`import_geoparquet`] reads a GeoParquet file into one collection: what Overture Maps
//!   publishes, its land cover among it.
//! - [`import_geotiff`] reads rasters into one collection: the ground where they reach a
//!   level, traced as areas. A canopy height map becomes the ground under the trees this way.
//! - [`import_overture`] reads the GeoParquet files of Overture's themes into
//!   `overture.points`, `overture.lines` and `overture.areas`, their nested columns flattened
//!   into tags.
//! - [`import_text`] reads the text form of a collection -- GeoJSON features, one per line --
//!   into one collection, for data no binary reader handles yet.
//!
//! A binary format is read natively, never converted to text on the way in: a reader for it
//! lives in a crate of its own that knows nothing about collections, and a short importer
//! here connects the two.
//!
//! Elements that cannot be assembled -- a way that references a node the file lacks, a
//! multipolygon whose rings do not close -- are left out and counted in the
//! [`ImportSummary`]. They are not errors: an import fails only when it cannot read or
//! write.

// OpenStreetMap, GeoJSON, GeoParquet and GeoTIFF are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod error;
mod geoparquet;
mod geotiff;
mod ordered;
mod osm;
mod overture;
mod shapefile;
mod summary;
mod table;
mod text;

pub use error::ImportError;
pub use geoparquet::import_geoparquet;
pub use geotiff::import_geotiff;
pub use osm::{AREAS, BOUNDARY_LEVEL, LINES, POINTS, SUBJECTS, import_osm};
pub use overture::{OVERTURE_AREAS, OVERTURE_LINES, OVERTURE_POINTS, import_overture};
pub use shapefile::import_shapefile;
pub use summary::ImportSummary;
pub use text::import_text;

use arpentry_collection::snap;
use arpentry_generalize::repair;
use geo::{Geometry, MultiPolygon};

/// The geometry as it is stored: an area is snapped to the grid and made valid there,
/// since rounding its vertices can make a ring cross itself, or `None` when nothing of it
/// remains. A point or a line is stored as it is.
pub(crate) fn stored(geometry: Geometry<f64>) -> Option<Geometry<f64>> {
    let polygons = match geometry {
        Geometry::Polygon(polygon) => MultiPolygon::new(vec![polygon]),
        Geometry::MultiPolygon(polygons) => polygons,
        other => return Some(other),
    };
    let mut repaired = repair(&snap(&polygons)).0;
    match repaired.len() {
        0 => None,
        1 => repaired.pop().map(Geometry::Polygon),
        _ => Some(MultiPolygon::new(repaired).into()),
    }
}
