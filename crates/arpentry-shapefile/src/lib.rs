//! A reader for ESRI shapefiles.
//!
//! A shapefile is a set of files that share a name: the `.shp` file holds the geometries,
//! the `.dbf` table holds the attributes, and one record of each makes one feature. The
//! [`Reader`] takes the path of the `.shp` file and finds its companions itself, since the
//! specification is what relates them and no caller has a say in it: the `.cpg` sidecar
//! names the charset of the attributes, and the `.prj` sidecar the coordinate system of
//! the geometries.
//!
//! ```no_run
//! # fn main() -> arpentry_shapefile::Result<()> {
//! let mut reader = arpentry_shapefile::Reader::open("water_polygons.shp")?;
//! let columns: Vec<String> = reader.columns().iter().map(|c| c.name.clone()).collect();
//! while let Some(record) = reader.next_record()? {
//!     for (column, value) in columns.iter().zip(record.values) {
//!         let _ = (column, value);
//!     }
//!     let _ = record.geometry;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Both files are read from front to back, through the positioned-read capability of
//! [`arpentry_io::ReadAt`], so a file, a byte slice in a test and anything else that
//! answers a read at an offset serve alike. The reader knows nothing of what the features
//! are for: it mirrors the specification and the dBASE III table that carries the
//! attributes, without exposing either encoding.
//!
//! - ESRI Shapefile Technical Description:
//!   <https://www.esri.com/content/dam/esrisites/sitecore-archive/Files/Pdfs/library/whitepapers/pdfs/shapefile.pdf>
//! - Xbase data types: <http://www.clicketyclick.dk/databases/xbase/format/data_types.html>

// dBASE and ESRI are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod cursor;
mod dbf;
mod error;
mod shp;

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use arpentry_io::ReadAt;
use geo::Geometry;

pub use dbf::{Charset, Column, ColumnType, Date, DateTime, Value};
pub use error::{Error, Part, Result};
pub use shp::{Header, ShapeType};

use crate::dbf::Attributes;
use crate::shp::Geometries;

/// The coordinate system of the geometries, as the `.prj` sidecar states it.
///
/// The sidecar holds well-known text, of which the reader recognizes the two systems
/// geographic data is commonly published in. The datum of a geographic system is not read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Crs {
    /// Longitude and latitude, in degrees.
    Geographic,
    /// Web Mercator (EPSG:3857), in metres.
    WebMercator,
    /// Something else, as the sidecar spells it.
    Other(String),
}

impl Crs {
    /// The coordinate system some well-known text describes.
    #[must_use]
    pub fn parse(wkt: &str) -> Self {
        let wkt = wkt.trim();
        let upper = wkt.to_ascii_uppercase();
        if upper.starts_with("GEOGCS") || upper.starts_with("GEOGCRS") {
            return Crs::Geographic;
        }
        let projected = upper.starts_with("PROJCS") || upper.starts_with("PROJCRS");
        let mercator = [
            "3857",
            "900913",
            "PSEUDO-MERCATOR",
            "PSEUDO_MERCATOR",
            "PSEUDO MERCATOR",
            "WEB_MERCATOR",
            "WEB MERCATOR",
            "MERCATOR_AUXILIARY_SPHERE",
        ];
        if projected && mercator.iter().any(|name| upper.contains(name)) {
            return Crs::WebMercator;
        }
        Crs::Other(wkt.to_owned())
    }
}

/// A feature of the shapefile: the values of its attributes, in column order, and its
/// geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The number the `.shp` file gives the record, counted from one.
    pub number: u32,
    /// One value per [column](Reader::columns), absent where the record leaves the field
    /// blank.
    pub values: Vec<Option<Value>>,
    /// The geometry, absent where the file records the feature as having none.
    pub geometry: Option<Geometry<f64>>,
}

/// Reads the features of a shapefile, one after the other.
///
/// A reader holds the position it has read up to, and is therefore driven by one thread:
/// it is an iterator of records, or [`next_record`](Self::next_record) for a caller that
/// would rather ask.
#[derive(Debug)]
pub struct Reader<S> {
    geometries: Geometries<S>,
    attributes: Attributes<S>,
    crs: Option<Crs>,
}

impl Reader<File> {
    /// Opens the shapefile whose `.shp` file is at `path`, and its companions beside it.
    ///
    /// The charset of the attributes is the one the `.cpg` sidecar names when there is one
    /// the reader knows, and the one the code page of the table stands for otherwise. The
    /// coordinate system is what the `.prj` sidecar states, when there is one.
    ///
    /// # Errors
    ///
    /// [`Error::Open`] when the `.shp` or the `.dbf` file cannot be opened, and what
    /// [`new`](Self::new) fails with otherwise.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let open = |path: PathBuf| File::open(&path).map_err(|source| Error::Open { path, source });
        let mut reader = Reader::new(open(path.to_path_buf())?, open(sibling(path, "dbf"))?)?;
        if let Some(charset) = declared_charset(path) {
            reader = reader.with_charset(charset);
        }
        if let Ok(wkt) = fs::read_to_string(sibling(path, "prj")) {
            reader = reader.with_crs(Crs::parse(&wkt));
        }
        Ok(reader)
    }
}

impl<S: ReadAt> Reader<S> {
    /// Opens a shapefile from its two files, reading the text of the attributes in the
    /// charset the table's code page stands for, and knowing nothing of its coordinate
    /// system.
    ///
    /// # Errors
    ///
    /// [`Error::NotAShapefile`] when `shp` does not start with the file code of the
    /// specification; [`Error::Malformed`] when either file describes no readable content;
    /// [`Error::UnsupportedColumn`] for a column of a type the reader does not decode.
    pub fn new(shp: S, dbf: S) -> Result<Self> {
        Ok(Self {
            geometries: Geometries::new(shp)?,
            attributes: Attributes::new(dbf)?,
            crs: None,
        })
    }

    /// The reader with the text of the attributes read in `charset`, whatever the table
    /// declares.
    #[must_use]
    pub fn with_charset(mut self, charset: Charset) -> Self {
        self.attributes.set_charset(charset);
        self
    }

    /// The reader with its geometries known to lie in `crs`.
    #[must_use]
    pub fn with_crs(mut self, crs: Crs) -> Self {
        self.crs = Some(crs);
        self
    }

    /// The header of the `.shp` file, which describes the whole of its content.
    #[must_use]
    pub fn header(&self) -> &Header {
        self.geometries.header()
    }

    /// The columns of the attributes, in the order a record's values come.
    #[must_use]
    pub fn columns(&self) -> &[Column] {
        self.attributes.columns()
    }

    /// The coordinate system of the geometries, when it is known.
    #[must_use]
    pub fn crs(&self) -> Option<&Crs> {
        self.crs.as_ref()
    }

    /// Decodes the next feature, or returns `None` once the file holds no further one.
    ///
    /// # Errors
    ///
    /// Fails when either file cannot be read, or holds a record it does not describe.
    pub fn next_record(&mut self) -> Result<Option<Record>> {
        loop {
            let Some(row) = self.attributes.next()? else {
                return Ok(None);
            };
            // Both files hold one record per feature, so the geometry of a deleted record
            // is read and dropped rather than skipped, which is what keeps the two files in
            // step.
            let (number, geometry) = self.geometries.next()?.unwrap_or((0, None));
            if !row.deleted {
                return Ok(Some(Record {
                    number,
                    values: row.values,
                    geometry,
                }));
            }
        }
    }
}

impl<S: ReadAt> Iterator for Reader<S> {
    type Item = Result<Record>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record().transpose()
    }
}

/// The companion of the shapefile that carries the given extension. Both cases are tried,
/// because a file named `POINT.SHP` sits next to `POINT.DBF` rather than next to
/// `POINT.dbf`. The lower case one is returned when neither exists, so that the failure
/// names the file a reader would ordinarily expect.
fn sibling(shapefile: &Path, extension: &str) -> PathBuf {
    let lower = shapefile.with_extension(extension);
    let upper = shapefile.with_extension(extension.to_ascii_uppercase());
    if !lower.is_file() && upper.is_file() {
        upper
    } else {
        lower
    }
}

/// The charset the `.cpg` sidecar names, or `None` when there is no intelligible one to
/// read. The sidecar is how the tools that write a shapefile record an encoding the code
/// page of the table cannot express, UTF-8 above all, and it therefore has the last word
/// over the code page. A sidecar that is missing, or names something other than a charset
/// the reader knows, leaves the decision to the table.
fn declared_charset(shapefile: &Path) -> Option<Charset> {
    fs::read_to_string(sibling(shapefile, "cpg"))
        .ok()
        .and_then(|name| Charset::from_name(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_the_systems_data_is_published_in() {
        let geographic = r#"GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;
        assert_eq!(Crs::parse(geographic), Crs::Geographic);
        let esri = r#"PROJCS["WGS_1984_Web_Mercator_Auxiliary_Sphere",GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Mercator_Auxiliary_Sphere"],UNIT["Meter",1.0]]"#;
        assert_eq!(Crs::parse(esri), Crs::WebMercator);
        let wkt2 = r#"PROJCRS["WGS 84 / Pseudo-Mercator",BASEGEOGCRS["WGS 84"],CONVERSION["Popular Visualisation Pseudo-Mercator"],ID["EPSG",3857]]"#;
        assert_eq!(Crs::parse(wkt2), Crs::WebMercator);
        let lv95 = r#"PROJCS["CH1903+ / LV95",GEOGCS["CH1903+"],PROJECTION["Hotine_Oblique_Mercator_Azimuth_Center"]]"#;
        assert!(matches!(Crs::parse(lv95), Crs::Other(_)));
    }
}
