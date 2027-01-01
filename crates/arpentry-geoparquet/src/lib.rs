//! A reader for GeoParquet files.
//!
//! A GeoParquet file is a Parquet table one of whose columns holds geometries, which the
//! `geo` metadata of the file names and says the encoding and the coordinate system of.
//! The [`Reader`] reads that column and the [`Columns`] asked for beside it -- every column
//! of scalars, unless they are named -- and hands them over one row at a time, the geometry
//! of each decoded from well-known binary, the encoding Overture publishes in and DuckDB
//! writes.
//!
//! ```no_run
//! # fn main() -> arpentry_geoparquet::Result<()> {
//! let mut reader = arpentry_geoparquet::Reader::open("land_cover.parquet")?;
//! let columns = reader.columns().to_vec();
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
//! The file is read through the positioned-read capability of [`arpentry_io::ReadAt`], as
//! Parquet is addressed rather than streamed: the footer says where each column's pages
//! are, and only the pages of the columns read are asked for. A column that holds no scalar
//! -- a group, a list, a map, bytes, a date -- is not read at all unless it is named, and a
//! named one is read as the [`Value`] it nests: Overture keeps a feature's names in a group
//! and the tags it was made from in a map. The reader knows nothing of what the features are
//! for.
//!
//! Underneath, the pages are decoded a column at a time into Arrow arrays, a few thousand
//! rows to a batch, which is several times faster than assembling each row from its pages;
//! the rows are an interface, not how the file is read. A file is written in row groups
//! that decode independently, and [`Reader::row_groups`] gives a reader for each, for a
//! caller with several cores.
//!
//! - GeoParquet 1.1: <https://geoparquet.org/releases/v1.1.0/>
//! - Parquet: <https://parquet.apache.org/docs/file-format/>

// GeoParquet, DuckDB and PROJJSON are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod error;
mod metadata;
mod source;
mod wkb;

use std::fmt;
use std::fs::File;
use std::path::Path;

use arpentry_io::ReadAt;
use arrow_array::cast::AsArray;
use arrow_array::types::{
    Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type, UInt8Type, UInt16Type,
    UInt32Type,
};
use arrow_array::{Array, ArrayRef};
use arrow_schema::DataType;
use geo::Geometry;
use parquet::arrow::ProjectionMask;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReader,
    ParquetRecordBatchReaderBuilder,
};
use parquet::basic::{ConvertedType, LogicalType, Repetition, Type as Physical};
use parquet::schema::types::Type;

pub use error::{Error, Result};

use crate::source::Source;

/// The coordinate system of the geometries, as the `geo` metadata states it.
///
/// The reader recognizes the two systems geographic data is commonly published in. The
/// datum of a geographic system is not read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Crs {
    /// Longitude and latitude, in degrees: what a file that states no system is in.
    Geographic,
    /// Web Mercator (EPSG:3857), in metres.
    WebMercator,
    /// Something else, as the metadata spells it.
    Other(String),
}

/// Which columns a [`Reader`] reads beside the geometry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Columns {
    /// Every column of scalars, and no other: what a table of attributes is read with.
    #[default]
    Scalars,
    /// The columns of these names, whatever they hold, in the order the table has them. A
    /// name the table has no column for is no error: files of one family differ in the
    /// columns they carry, and are read with one list.
    Named(Vec<String>),
}

/// The value of a cell: one of the scalars a column of the table can hold, or, in a column
/// read by name, what it nests.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Text: a string, an enumeration, or JSON as its text.
    Text(String),
    /// An integer of any width, but an unsigned one of 64 bits, which a signed one cannot
    /// hold and which no column is read as.
    Integer(i64),
    /// A floating-point number.
    Float(f64),
    /// A boolean.
    Bool(bool),
    /// A list: its elements in order, absent where one is null.
    List(Vec<Option<Value>>),
    /// A group, which DuckDB calls a struct: its fields by name, in the order the table
    /// declares them, absent where one is null.
    Group(Vec<(String, Option<Value>)>),
    /// A map: its entries in the order they were written, each value absent where it is
    /// null. An entry whose key is no value a cell can hold is left out.
    Map(Vec<(Value, Option<Value>)>),
}

impl Value {
    /// The text, when the value is text.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The field `name` of a group, when the value is a group that has it and it is not
    /// null.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Group(fields) => fields
                .iter()
                .find(|(field, _)| field == name)
                .and_then(|(_, value)| value.as_ref()),
            _ => None,
        }
    }

    /// The elements of a list that are not null; none when the value is no list.
    pub fn elements(&self) -> impl Iterator<Item = &Value> {
        let elements = match self {
            Value::List(elements) => elements.as_slice(),
            _ => &[],
        };
        elements.iter().flatten()
    }
}

/// A feature of the file: the values of the columns read, in column order, and its
/// geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The row's position in the file, counted from zero.
    pub number: u64,
    /// One value per [column](Reader::columns), absent where the cell is null.
    pub values: Vec<Option<Value>>,
    /// The geometry, absent where the cell is null or holds an empty point.
    pub geometry: Option<Geometry<f64>>,
}

/// How many rows are decoded at once: enough for a column's values to be decoded in a run,
/// and few enough that a batch of the largest geometries stays some megabytes.
const BATCH: usize = 4096;

/// Reads the features of a GeoParquet file, one after the other.
///
/// A reader holds the position it has read up to, and is therefore driven by one thread:
/// it is an iterator of records, or [`next_record`](Self::next_record) for a caller that
/// would rather ask. Several threads read one file with a reader each, of its
/// [row groups](Self::row_groups).
pub struct Reader {
    source: Source,
    metadata: ArrowReaderMetadata,
    /// The columns decoded: the geometry and those read beside it.
    read: ProjectionMask,
    /// The row groups not yet begun, which the first record asked for opens together.
    groups: Vec<usize>,
    batches: Option<ParquetRecordBatchReader>,
    /// The columns of the batch being handed over, and the next of its rows.
    batch: Vec<ArrayRef>,
    row: usize,
    /// The names of the columns read, in the order a record's values come.
    columns: Vec<String>,
    /// Where the geometry is among the columns decoded.
    geometry: usize,
    crs: Option<Crs>,
    /// The number of the next row.
    next: u64,
}

impl Reader {
    /// Opens the GeoParquet file at `path`.
    ///
    /// # Errors
    ///
    /// [`Error::Open`] when the file cannot be opened, and what [`new`](Self::new) fails
    /// with otherwise.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Reader::open_with(path, &Columns::Scalars)
    }

    /// Opens the GeoParquet file at `path` to read the `columns` asked for.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open).
    pub fn open_with(path: impl AsRef<Path>, columns: &Columns) -> Result<Self> {
        let path = path.as_ref();
        let file = File::open(path).map_err(|source| Error::Open {
            path: path.to_path_buf(),
            source,
        })?;
        Reader::with_columns(file, columns)
    }

    /// Opens a GeoParquet file from its bytes, reading its footer and its `geo` metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the source cannot tell its length; [`Error::Parquet`] when it is not
    /// a Parquet file; [`Error::NotGeoParquet`]
    /// when it carries no `geo` metadata; [`Error::Metadata`] when that metadata does not
    /// describe a column of binary values the table has; [`Error::UnsupportedEncoding`]
    /// when the column is not well-known binary.
    pub fn new<S: ReadAt + 'static>(source: S) -> Result<Self> {
        Reader::with_columns(source, &Columns::Scalars)
    }

    /// Opens a GeoParquet file from its bytes to read the `columns` asked for.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn with_columns<S: ReadAt + 'static>(source: S, asked: &Columns) -> Result<Self> {
        let source = Source::new(source)?;
        // The types are read from the Parquet schema alone: an Arrow schema a writer left in
        // the file could name the same columns as types this does not match on.
        let options = ArrowReaderOptions::new().with_skip_arrow_metadata(true);
        let metadata = ArrowReaderMetadata::load(&source, options)?;
        let file = metadata.metadata().file_metadata();
        let geo = file
            .key_value_metadata()
            .and_then(|pairs| pairs.iter().find(|pair| pair.key == "geo"))
            .and_then(|pair| pair.value.as_deref())
            .ok_or(Error::NotGeoParquet)?;
        let geo = metadata::parse(geo)?;

        let mut columns = Vec::new();
        let mut read = Vec::new();
        let mut geometry = None;
        for (index, field) in file.schema().get_fields().iter().enumerate() {
            if field.name() == geo.column {
                if !binary(field) {
                    return Err(Error::Metadata(format!(
                        "its primary column, {}, is not a column of binary values",
                        geo.column
                    )));
                }
                geometry = Some(read.len());
                read.push(index);
            } else if match asked {
                Columns::Scalars => scalar(field),
                Columns::Named(names) => names.iter().any(|name| name == field.name()),
            } {
                columns.push(field.name().to_owned());
                read.push(index);
            }
        }
        let geometry = geometry
            .ok_or_else(|| Error::Metadata(format!("the table has no column {}", geo.column)))?;
        let read = ProjectionMask::roots(metadata.parquet_schema(), read);
        let groups = (0..metadata.metadata().num_row_groups()).collect();
        Ok(Self {
            source,
            metadata,
            read,
            groups,
            batches: None,
            batch: Vec::new(),
            row: 0,
            columns,
            geometry,
            crs: geo.crs,
            next: 0,
        })
    }

    /// A reader for each row group the file was written in, in the file's order.
    ///
    /// Row groups decode independently, so their readers can be driven by a thread each.
    /// Each numbers its records as the file does, and read one after the other they give
    /// the records this reader would have. A reader that has begun reading has no row group
    /// left to give.
    #[must_use]
    pub fn row_groups(self) -> Vec<Reader> {
        let mut next = self.next;
        self.groups
            .iter()
            .map(|&group| {
                let first = next;
                let rows = self.metadata.metadata().row_group(group).num_rows();
                next += u64::try_from(rows).unwrap_or(0);
                Reader {
                    source: self.source.clone(),
                    metadata: self.metadata.clone(),
                    read: self.read.clone(),
                    groups: vec![group],
                    batches: None,
                    batch: Vec::new(),
                    row: 0,
                    columns: self.columns.clone(),
                    geometry: self.geometry,
                    crs: self.crs.clone(),
                    next: first,
                }
            })
            .collect()
    }

    /// The names of the columns read, in the order a record's values come.
    #[must_use]
    pub fn columns(&self) -> &[String] {
        &self.columns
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
    /// [`Error::Parquet`] when the pages of the row cannot be read, and [`Error::Wkb`] when
    /// its geometry is not well-known binary.
    pub fn next_record(&mut self) -> Result<Option<Record>> {
        while self
            .batch
            .first()
            .is_none_or(|column| self.row == column.len())
        {
            let batches = match &mut self.batches {
                Some(batches) => batches,
                none => none.insert(
                    ParquetRecordBatchReaderBuilder::new_with_metadata(
                        self.source.clone(),
                        self.metadata.clone(),
                    )
                    .with_projection(self.read.clone())
                    .with_row_groups(std::mem::take(&mut self.groups))
                    .with_batch_size(BATCH)
                    .build()?,
                ),
            };
            let Some(batch) = batches.next() else {
                return Ok(None);
            };
            let batch = batch.map_err(parquet::errors::ParquetError::from)?;
            self.batch = batch.columns().to_vec();
            self.row = 0;
        }
        let (row, number) = (self.row, self.next);
        self.row += 1;
        self.next += 1;
        let mut values = Vec::with_capacity(self.columns.len());
        let mut geometry = None;
        for (index, column) in self.batch.iter().enumerate() {
            if index != self.geometry {
                values.push(value(column, row));
            } else if let Some(bytes) = bytes(column, row) {
                geometry = wkb::decode(bytes).map_err(|reason| Error::Wkb {
                    row: number,
                    reason,
                })?;
            }
        }
        Ok(Some(Record {
            number,
            values,
            geometry,
        }))
    }
}

impl Iterator for Reader {
    type Item = Result<Record>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record().transpose()
    }
}

impl fmt::Debug for Reader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Reader")
            .field("columns", &self.columns)
            .field("crs", &self.crs)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

/// Whether a column is one value of bytes per row, which a geometry column must be.
fn binary(field: &Type) -> bool {
    field.is_primitive()
        && field.get_basic_info().repetition() != Repetition::REPEATED
        && field.get_physical_type() == Physical::BYTE_ARRAY
}

/// Whether a column holds one scalar per row that a [`Value`] carries as it is: text, an
/// integer, a floating-point number or a boolean. Dates, times, decimals and bytes are
/// numbers or bytes only once their annotation is applied, so they are not.
fn scalar(field: &Type) -> bool {
    if !field.is_primitive() || field.get_basic_info().repetition() == Repetition::REPEATED {
        return false;
    }
    let info = field.get_basic_info();
    let logical = info.logical_type_ref();
    let converted = info.converted_type();
    match field.get_physical_type() {
        Physical::BOOLEAN | Physical::FLOAT | Physical::DOUBLE => true,
        Physical::INT32 | Physical::INT64 => match logical {
            Some(LogicalType::Integer(integer)) => integer.is_signed || integer.bit_width < 64,
            Some(_) => false,
            None => matches!(
                converted,
                ConvertedType::NONE
                    | ConvertedType::INT_8
                    | ConvertedType::INT_16
                    | ConvertedType::INT_32
                    | ConvertedType::INT_64
                    | ConvertedType::UINT_8
                    | ConvertedType::UINT_16
                    | ConvertedType::UINT_32
            ),
        },
        Physical::BYTE_ARRAY => {
            matches!(
                logical,
                Some(LogicalType::String | LogicalType::Enum | LogicalType::Json)
            ) || matches!(
                converted,
                ConvertedType::UTF8 | ConvertedType::ENUM | ConvertedType::JSON
            )
        }
        _ => false,
    }
}

/// The bytes of a cell of the geometry column, `None` when it is null.
fn bytes(column: &ArrayRef, row: usize) -> Option<&[u8]> {
    if column.is_null(row) {
        return None;
    }
    match column.data_type() {
        DataType::Binary => Some(column.as_binary::<i32>().value(row)),
        DataType::LargeBinary => Some(column.as_binary::<i64>().value(row)),
        _ => None,
    }
}

/// The value of a cell, `None` when it is null or holds what no [`Value`] carries: bytes, a
/// date, a decimal.
fn value(column: &dyn Array, row: usize) -> Option<Value> {
    if column.is_null(row) {
        return None;
    }
    let integer = |n: i64| Some(Value::Integer(n));
    match column.data_type() {
        DataType::Boolean => Some(Value::Bool(column.as_boolean().value(row))),
        DataType::Int8 => integer(column.as_primitive::<Int8Type>().value(row).into()),
        DataType::Int16 => integer(column.as_primitive::<Int16Type>().value(row).into()),
        DataType::Int32 => integer(column.as_primitive::<Int32Type>().value(row).into()),
        DataType::Int64 => integer(column.as_primitive::<Int64Type>().value(row)),
        DataType::UInt8 => integer(column.as_primitive::<UInt8Type>().value(row).into()),
        DataType::UInt16 => integer(column.as_primitive::<UInt16Type>().value(row).into()),
        DataType::UInt32 => integer(column.as_primitive::<UInt32Type>().value(row).into()),
        DataType::Float32 => Some(Value::Float(
            column.as_primitive::<Float32Type>().value(row).into(),
        )),
        DataType::Float64 => Some(Value::Float(
            column.as_primitive::<Float64Type>().value(row),
        )),
        DataType::Utf8 => Some(Value::Text(column.as_string::<i32>().value(row).to_owned())),
        DataType::LargeUtf8 => Some(Value::Text(column.as_string::<i64>().value(row).to_owned())),
        DataType::Struct(_) => {
            let group = column.as_struct();
            Some(Value::Group(
                group
                    .fields()
                    .iter()
                    .zip(group.columns())
                    .map(|(field, column)| (field.name().clone(), value(column, row)))
                    .collect(),
            ))
        }
        DataType::List(_) => {
            let list = column.as_list::<i32>();
            let elements = within(list.value_offsets(), row);
            Some(Value::List(
                elements
                    .map(|element| value(list.values(), element))
                    .collect(),
            ))
        }
        DataType::Map(..) => {
            let map = column.as_map();
            let entries = within(map.value_offsets(), row);
            Some(Value::Map(
                entries
                    .filter_map(|entry| {
                        Some((value(map.keys(), entry)?, value(map.values(), entry)))
                    })
                    .collect(),
            ))
        }
        _ => None,
    }
}

/// The positions, among the elements of every row, of those of one row of a list or a map.
fn within(offsets: &[i32], row: usize) -> std::ops::Range<usize> {
    let at = |offset: i32| usize::try_from(offset).unwrap_or(0);
    at(offsets[row])..at(offsets[row + 1])
}
