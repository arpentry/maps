//! What can stop an import.

use std::io;
use std::path::PathBuf;

use arpentry_collection::CollectionError;
use arpentry_collection::text::TextError;

/// Why an import stopped. Every variant is a failure to read or to write: what the input
/// holds but cannot be assembled is counted in the summary instead.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ImportError {
    /// The OpenStreetMap file cannot be read.
    #[error("cannot read the OpenStreetMap file: {0}")]
    Osm(#[from] arpentry_osm::Error),

    /// The OpenStreetMap file is not sorted by type and identifier, which a single pass
    /// over it relies on.
    #[error("the file is not sorted by identifier ({0}); sort it with `osmium sort`")]
    Unsorted(String),

    /// A line of a text file is not a feature.
    #[error("line {line}: {error}")]
    Text {
        line: usize,
        #[source]
        error: TextError,
    },

    /// The shapefile cannot be read.
    #[error("cannot read the shapefile: {0}")]
    Shapefile(#[from] arpentry_shapefile::Error),

    /// The GeoParquet file cannot be read.
    #[error("cannot read the GeoParquet file: {0}")]
    GeoParquet(#[from] arpentry_geoparquet::Error),

    /// A file of Overture's themes says nowhere which type its features are of, and a
    /// feature of no type is one no recipe reads.
    #[error(
        "{} says no type: it has no `type` column and lies in no `type=<type>` directory",
        .0.display()
    )]
    UntypedOverture(std::path::PathBuf),

    /// One of the files of Overture's themes cannot be read, which among several is worth
    /// naming.
    #[error("cannot read {}: {source}", path.display())]
    Overture {
        path: PathBuf,
        #[source]
        source: arpentry_geoparquet::Error,
    },
    /// The file declares no coordinate system, so its coordinates cannot be told apart from
    /// metres or degrees: a shapefile without its `.prj` sidecar, or a GeoParquet file
    /// whose geometry column says its system is unknown.
    #[error(
        "the file declares no coordinate system: a shapefile declares it in its .prj \
         sidecar, and a GeoParquet file in its `geo` metadata"
    )]
    UnknownCrs,

    /// The file lies in a coordinate system the import cannot project. It holds the system
    /// as the file spells it: the well-known text of a shapefile's `.prj` sidecar, or the
    /// PROJJSON of a GeoParquet file's `geo` metadata.
    #[error("the file's coordinate system is neither geographic nor Web Mercator: {0}")]
    UnsupportedCrs(String),

    /// A raster cannot be read, or lies in a coordinate system the reader does not know.
    #[error("cannot read the raster: {0}")]
    GeoTiff(#[from] arpentry_dem::geotiff::Error),

    /// A raster's pixels are not on the grid of the first one read with it: another size of
    /// pixel, another coordinate system, or a shift by a part of a pixel. Rasters read
    /// together are the pieces of one.
    #[error("{} is not on the grid of the rasters read with it", .0.display())]
    Misaligned(PathBuf),

    /// A collection cannot be written.
    #[error(transparent)]
    Collection(#[from] CollectionError),

    #[error(transparent)]
    Io(#[from] io::Error),
}
