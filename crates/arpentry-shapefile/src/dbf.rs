//! The `.dbf` table: the attributes of the features, decoded in the order the table stores
//! them.
//!
//! Every field is read within the width its column declares, so a value this module reads
//! short of, or does not decode at all, cannot shift the fields that follow it onto the
//! wrong columns.

use std::fmt;

use arpentry_io::ReadAt;

use crate::cursor::Cursor;
use crate::error::{Error, Part, Result};
use crate::shp::Bytes;

/// Marks the end of the column descriptors.
const TERMINATOR: u8 = 0x0D;

/// Marks a record as deleted, in the first byte of the record.
const DELETED: u8 = b'*';

/// The fixed part of the header, which the column descriptors follow.
const HEADER_SIZE: usize = 32;

/// The size of one column descriptor.
const COLUMN_SIZE: usize = 32;

/// The width of the name of a column, padded with spaces or with zeroes.
const NAME_SIZE: usize = 11;

/// The Julian day the Unix epoch falls on.
const JULIAN_DAY_OF_EPOCH: i64 = 2_440_588;

/// What a column of a dBASE table holds, which the table says with a character.
///
/// The first are written as text of a fixed width, and the numbers and times from
/// [`Integer`](Self::Integer) on as little-endian binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    /// Text of at most 254 characters.
    Character,
    /// A number written as text, with a sign and a decimal point.
    Number,
    /// A floating point number written as text.
    Float,
    /// A date written as text, in the YYYYMMDD format.
    Date,
    /// A three-way flag: true, false, or undecided.
    Logical,
    /// A pointer into the memo file that accompanies the table.
    Memo,
    /// A picture, stored like a memo.
    Picture,
    /// A field of varying length, of an undocumented layout.
    Varying,
    /// A variant of an undocumented layout.
    Variant,
    /// A four byte integer.
    Integer,
    /// A four byte integer the table counts up by itself.
    Counter,
    /// An eight byte floating point number.
    Double,
    /// An amount with four implied decimals.
    Currency,
    /// A Julian day followed by milliseconds since midnight.
    DateTime,
    /// A time stamp, laid out like [`DateTime`](Self::DateTime).
    Timestamp,
}

impl ColumnType {
    /// Every type, and the character the table stores for it.
    const CODES: [(ColumnType, char); 15] = [
        (ColumnType::Character, 'C'),
        (ColumnType::Number, 'N'),
        (ColumnType::Float, 'F'),
        (ColumnType::Date, 'D'),
        (ColumnType::Logical, 'L'),
        (ColumnType::Memo, 'M'),
        (ColumnType::Picture, 'P'),
        (ColumnType::Varying, 'V'),
        (ColumnType::Variant, 'X'),
        (ColumnType::Integer, 'I'),
        (ColumnType::Counter, '+'),
        (ColumnType::Double, 'O'),
        (ColumnType::Currency, 'Y'),
        (ColumnType::DateTime, 'T'),
        (ColumnType::Timestamp, '@'),
    ];

    /// The character the table stores for the type.
    #[must_use]
    pub fn code(self) -> char {
        // In the order of the variants, which a test holds them to.
        Self::CODES[self as usize].1
    }

    /// The type a stored character stands for, if any.
    #[must_use]
    pub fn from_code(code: char) -> Option<Self> {
        let (column_type, _) = Self::CODES.iter().find(|(_, stored)| *stored == code)?;
        Some(*column_type)
    }
}

/// A column of the dBASE table that holds the attributes of the features.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// The name of the column.
    pub name: String,
    /// The type the table declares for it.
    pub column_type: ColumnType,
    /// The width in bytes of the column in every record.
    pub length: usize,
    /// The number of decimals of a [`Number`](ColumnType::Number), zero otherwise.
    pub decimals: u8,
}

/// A value of an attribute, as the column's type reads it. Where a column is blank, or
/// holds something its type does not describe, the value is absent rather than an error:
/// tables in the wild pad an unset number with spaces and an overflowed one with
/// asterisks, and neither is a sign of a corrupt file.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// The text of a character, memo, picture or variant column, without the padding the
    /// table adds on the right.
    Text(String),
    /// A number without decimals, or a binary integer. A number without decimals is an
    /// identifier or a count more often than not, and the ten digits that shapefiles
    /// commonly declare for one overflow an `i32`.
    Integer(i64),
    /// A number with decimals, a floating point number, a double, or an amount.
    Float(f64),
    /// A logical that decided.
    Bool(bool),
    /// A date.
    Date(Date),
    /// A date and a time of day.
    DateTime(DateTime),
}

/// A calendar date, as a date column writes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    /// From 1 to 12.
    pub month: u8,
    /// From 1 to 31.
    pub day: u8,
}

impl Date {
    /// The date `days` after 1970-01-01, or before it when negative.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a month and a day lie between 1 and 31, and a year of days near the epoch fits an i32"
    )]
    fn from_epoch_days(days: i64) -> Self {
        // The days from the epoch to the first of January: 365 a year, and one for each leap
        // year passed, of which 477 came before 1970.
        let first = |year: i64| {
            let past = year - 1;
            365 * (year - 1970) + past.div_euclid(4) - past.div_euclid(100) + past.div_euclid(400)
                - 477
        };
        // The calendar repeats every 400 years, which puts the guess within a year.
        let mut year = 1970 + (400 * days).div_euclid(146_097);
        while first(year) > days {
            year -= 1;
        }
        while first(year + 1) <= days {
            year += 1;
        }
        let february = first(year + 1) - first(year) - 337;
        let mut day = days - first(year);
        let mut month = 1;
        for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
            if day < length {
                break;
            }
            day -= length;
            month += 1;
        }
        Self {
            year: year as i32,
            month,
            day: day as u8 + 1,
        }
    }

    /// The date a text field of the YYYYMMDD format holds, if it holds one.
    fn parse(text: &str) -> Option<Self> {
        if text.len() != 8 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let date = Self {
            year: text[0..4].parse().ok()?,
            month: text[4..6].parse().ok()?,
            day: text[6..8].parse().ok()?,
        };
        ((1..=12).contains(&date.month) && (1..=31).contains(&date.day)).then_some(date)
    }
}

/// ISO 8601, `YYYY-MM-DD`.
impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// A date and a time of day, as a date-time column writes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DateTime {
    pub date: Date,
    /// The time of day, in milliseconds since midnight.
    pub milliseconds: u32,
}

/// ISO 8601, `YYYY-MM-DDThh:mm:ss.sss`.
impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.milliseconds / 1000;
        write!(
            f,
            "{}T{:02}:{:02}:{:02}.{:03}",
            self.date,
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            self.milliseconds % 1000
        )
    }
}

/// The encoding of the text of a table.
///
/// UTF-8 is what every tool writes now and declares in the `.cpg` sidecar. The two others
/// are what a table declares through its code page when it predates the sidecar: Windows
/// ANSI, and Latin-1 for everything else, which, unlike UTF-8, maps every byte to a
/// character, so an attribute of a code page this reader does not know -- the DOS family,
/// or the Cyrillic and East Asian pages -- is mangled outside the ASCII range rather than
/// lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Charset {
    Utf8,
    /// ISO-8859-1.
    Latin1,
    /// Windows ANSI, code page 1252.
    Windows1252,
}

impl Charset {
    /// The charset a name stands for, as a `.cpg` sidecar spells it, or `None` for a name
    /// this reader does not know.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let name: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        match name.as_str() {
            "UTF8" => Some(Charset::Utf8),
            "ISO88591" | "88591" | "LATIN1" => Some(Charset::Latin1),
            "1252" | "CP1252" | "WINDOWS1252" | "ANSI1252" => Some(Charset::Windows1252),
            _ => None,
        }
    }

    /// The charset the language driver byte of a table stands for, or `None` when it names
    /// none.
    ///
    /// The table this follows is GDAL's, <http://trac.osgeo.org/gdal/ticket/2864>, reduced
    /// to what the reader decodes: the Windows ANSI pages, and Latin-1 for every other page
    /// it names.
    fn from_code_page(code: u8) -> Option<Self> {
        match code {
            0x00 => None,
            0x03 | 0x57 | 0x58 | 0x59 => Some(Charset::Windows1252),
            _ => Some(Charset::Latin1),
        }
    }

    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Charset::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Charset::Latin1 => bytes.iter().map(|&byte| char::from(byte)).collect(),
            Charset::Windows1252 => bytes
                .iter()
                .map(|&byte| match byte {
                    0x80..=0x9F => WINDOWS_1252[usize::from(byte - 0x80)],
                    _ => char::from(byte),
                })
                .collect(),
        }
    }
}

/// The characters Windows ANSI puts where Latin-1 has control codes, from 0x80 to 0x9F.
/// Five of them are unassigned and read as the replacement character.
const WINDOWS_1252: [char; 32] = [
    '€', '\u{FFFD}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{FFFD}', 'Ž',
    '\u{FFFD}', '\u{FFFD}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{FFFD}',
    'ž', 'Ÿ',
];

/// A record of the table.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    /// Whether the record is marked as deleted, in which case it carries no values. A
    /// deleted record stays in the file, and the `.shp` file keeps a geometry for it, so a
    /// caller pairing the two has to account for it rather than skip past it unaware.
    pub(crate) deleted: bool,
    /// One value per column, in column order.
    pub(crate) values: Vec<Option<Value>>,
}

/// The attributes of a `.dbf` table, one record after another.
#[derive(Debug)]
pub(crate) struct Attributes<S> {
    cursor: Cursor<S>,
    charset: Charset,
    columns: Vec<Column>,
    record_length: usize,
    /// How many records the table holds: what its header states, capped by its length.
    rows: u64,
    rows_read: u64,
}

impl<S: ReadAt> Attributes<S> {
    /// Opens the table, reading its text in the charset it declares through its code page,
    /// or in Latin-1 when it declares none.
    pub(crate) fn new(source: S) -> Result<Self> {
        let len = source.len()?;
        if len < HEADER_SIZE as u64 {
            return Err(Error::malformed(
                Part::Table,
                "the table is shorter than its own header",
            ));
        }
        let mut cursor = Cursor::new(source, 0);
        let head = cursor.take(HEADER_SIZE)?;
        let declared_rows = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        let first_record = usize::from(u16::from_le_bytes([head[8], head[9]]));
        let record_length = usize::from(u16::from_le_bytes([head[10], head[11]]));
        let charset = Charset::from_code_page(head[29]).unwrap_or(Charset::Latin1);
        if record_length == 0 || first_record < HEADER_SIZE || first_record as u64 > len {
            return Err(Error::malformed(
                Part::Table,
                format!(
                    "the table declares a header of {first_record} bytes and records of \
                     {record_length} bytes, which describe no readable table"
                ),
            ));
        }

        let columns = read_columns(cursor.take(first_record - HEADER_SIZE)?, charset)?;
        let width: usize = 1 + columns.iter().map(|column| column.length).sum::<usize>();
        if width > record_length {
            return Err(Error::malformed(
                Part::Table,
                format!("the columns span {width} bytes, more than a record of {record_length}"),
            ));
        }

        // The header states how many records the table holds, but a writer that interrupted
        // itself leaves behind a count larger than the file, so the file itself caps it.
        let storable = (len - first_record as u64) / record_length as u64;
        Ok(Self {
            cursor,
            charset,
            columns,
            record_length,
            rows: declared_rows.min(storable),
            rows_read: 0,
        })
    }

    pub(crate) fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub(crate) fn set_charset(&mut self, charset: Charset) {
        self.charset = charset;
    }

    /// Decodes the next record, or returns `None` once the table holds no further one.
    pub(crate) fn next(&mut self) -> Result<Option<Row>> {
        if self.rows_read >= self.rows {
            return Ok(None);
        }
        let record = self.cursor.take(self.record_length)?;
        self.rows_read += 1;

        if record[0] == DELETED {
            return Ok(Some(Row {
                deleted: true,
                values: Vec::new(),
            }));
        }
        let mut fields = Bytes(&record[1..]);
        let values = self
            .columns
            .iter()
            .map(|column| {
                let field = fields
                    .slice(column.length)
                    .expect("the columns fit the record");
                value(column, field, self.charset)
            })
            .collect();
        Ok(Some(Row {
            deleted: false,
            values,
        }))
    }
}

/// The column descriptors, up to the terminator that ends them.
fn read_columns(descriptors: &[u8], charset: Charset) -> Result<Vec<Column>> {
    let mut columns = Vec::new();
    let mut offset = 0;
    while offset < descriptors.len() {
        if descriptors[offset] == TERMINATOR {
            return Ok(columns);
        }
        if offset + COLUMN_SIZE > descriptors.len() {
            break;
        }
        columns.push(read_column(
            &descriptors[offset..offset + COLUMN_SIZE],
            charset,
        )?);
        offset += COLUMN_SIZE;
    }
    // Without the terminator there is no telling where the descriptors end and the records
    // begin.
    Err(Error::malformed(
        Part::Table,
        "the columns of the table are not terminated by 0x0D",
    ))
}

fn read_column(descriptor: &[u8], charset: Charset) -> Result<Column> {
    let name = text(&descriptor[..NAME_SIZE], charset);
    let code = char::from(descriptor[11]);
    let column_type = ColumnType::from_code(code).ok_or_else(|| Error::UnsupportedColumn {
        name: name.clone(),
        code,
    })?;
    Ok(Column {
        name,
        column_type,
        length: usize::from(descriptor[16]),
        decimals: descriptor[17],
    })
}

/// The value of a field, or `None` where the field is blank or holds something its type
/// does not describe.
fn value(column: &Column, field: &[u8], charset: Charset) -> Option<Value> {
    let parsed = |parse: fn(&str) -> Option<Value>| {
        let text = text(field, charset);
        let text = text.trim();
        if text.is_empty() { None } else { parse(text) }
    };
    match column.column_type {
        ColumnType::Character
        | ColumnType::Memo
        | ColumnType::Picture
        | ColumnType::Varying
        | ColumnType::Variant => {
            let text = text(field, charset);
            (!text.is_empty()).then_some(Value::Text(text))
        }
        ColumnType::Number if column.decimals == 0 => {
            parsed(|text| text.parse().ok().map(Value::Integer))
        }
        ColumnType::Number | ColumnType::Float => {
            parsed(|text| text.parse().ok().map(Value::Float))
        }
        ColumnType::Logical => parsed(|text| match text.as_bytes()[0] {
            b'Y' | b'y' | b'T' | b't' => Some(Value::Bool(true)),
            b'N' | b'n' | b'F' | b'f' => Some(Value::Bool(false)),
            // A question mark, like a blank, stands for a record that does not decide.
            _ => None,
        }),
        ColumnType::Date => parsed(|text| Date::parse(text).map(Value::Date)),
        // The types below are written as little-endian binary rather than as text.
        ColumnType::Integer | ColumnType::Counter => Bytes(field)
            .i32_le()
            .ok()
            .map(|n| Value::Integer(i64::from(n))),
        ColumnType::Double => Bytes(field).f64_le().ok().map(Value::Float),
        // An amount is stored as an integer of four implied decimals.
        #[expect(
            clippy::cast_precision_loss,
            reason = "an amount of four decimals is read as the number it stands for"
        )]
        ColumnType::Currency => Bytes(field)
            .i64_le()
            .ok()
            .map(|amount| Value::Float(amount as f64 / 10_000.0)),
        ColumnType::DateTime | ColumnType::Timestamp => timestamp(field).map(Value::DateTime),
    }
}

/// The first `length` bytes decoded as text, without the padding the table adds on the
/// right. Spaces and zeroes both serve as padding, and neither carries a meaning of its own.
fn text(field: &[u8], charset: Charset) -> String {
    let mut end = field.len();
    while end > 0 && field[end - 1] <= b' ' {
        end -= 1;
    }
    charset.decode(&field[..end])
}

/// Reads the eight bytes of a time stamp: the Julian day of the date, then the milliseconds
/// elapsed since midnight. Day zero stands for an unset value rather than for a date.
fn timestamp(field: &[u8]) -> Option<DateTime> {
    let mut bytes = Bytes(field);
    let (day, milliseconds) = (bytes.i32_le().ok()?, bytes.i32_le().ok()?);
    if day == 0 {
        return None;
    }
    Some(DateTime {
        date: Date::from_epoch_days(i64::from(day) - JULIAN_DAY_OF_EPOCH),
        milliseconds: u32::try_from(milliseconds).unwrap_or(0),
    })
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the fixtures are built from counts that fit their fields"
)]
pub(crate) mod tests {
    use super::*;

    /// The bytes of a `.dbf` table holding the given columns and records.
    pub(crate) fn table(code_page: u8, columns: &[Column], records: &[Vec<u8>]) -> Vec<u8> {
        let first_record = 32 + 32 * columns.len() + 1;
        let record_length: usize = 1 + columns.iter().map(|column| column.length).sum::<usize>();
        let mut buffer = vec![0u8; first_record];
        buffer[0] = 0x03;
        buffer[4..8].copy_from_slice(&(records.len() as u32).to_le_bytes());
        buffer[8..10].copy_from_slice(&(first_record as u16).to_le_bytes());
        buffer[10..12].copy_from_slice(&(record_length as u16).to_le_bytes());
        buffer[29] = code_page;
        for (index, column) in columns.iter().enumerate() {
            let offset = 32 + 32 * index;
            buffer[offset..offset + column.name.len()].copy_from_slice(column.name.as_bytes());
            buffer[offset + 11] = column.column_type.code() as u8;
            buffer[offset + 16] = column.length as u8;
            buffer[offset + 17] = column.decimals;
        }
        buffer[first_record - 1] = TERMINATOR;
        for record in records {
            buffer.extend_from_slice(record);
        }
        buffer
    }

    pub(crate) fn column(
        name: &str,
        column_type: ColumnType,
        length: usize,
        decimals: u8,
    ) -> Column {
        Column {
            name: name.to_owned(),
            column_type,
            length,
            decimals,
        }
    }

    /// The bytes of a field of the given width, padded with spaces on the right.
    pub(crate) fn text(value: &str, length: usize) -> Vec<u8> {
        let mut field = value.as_bytes().to_vec();
        field.resize(length, b' ');
        field
    }

    pub(crate) fn row(fields: &[Vec<u8>]) -> Vec<u8> {
        record(b' ', fields)
    }

    fn deleted_row(fields: &[Vec<u8>]) -> Vec<u8> {
        record(DELETED, fields)
    }

    fn record(flag: u8, fields: &[Vec<u8>]) -> Vec<u8> {
        let mut record = vec![flag];
        for field in fields {
            record.extend_from_slice(field);
        }
        record
    }

    fn decoder(columns: &[Column], records: &[Vec<u8>]) -> Attributes<Vec<u8>> {
        Attributes::new(table(0x03, columns, records)).unwrap()
    }

    fn first(decoder: &mut Attributes<Vec<u8>>) -> Option<Value> {
        decoder.next().unwrap().expect("a row").values.remove(0)
    }

    #[test]
    fn a_type_and_its_code_name_one_another() {
        for (column_type, code) in ColumnType::CODES {
            assert_eq!(column_type.code(), code);
            assert_eq!(ColumnType::from_code(code), Some(column_type));
        }
        assert_eq!(ColumnType::from_code('?'), None);
    }

    /// Every day of eight centuries is the one after the day before it.
    #[test]
    fn days_follow_one_another() {
        let mut held = Date::from_epoch_days(-150_000);
        for days in -149_999..150_000 {
            let Date { year, month, day } = Date::from_epoch_days(days);
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let long = match held.month {
                2 => 28 + u8::from(leap),
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            let expected = match (held.month, held.day) {
                (12, 31) => (held.year + 1, 1, 1),
                (month, last) if last == long => (held.year, month + 1, 1),
                (month, last) => (held.year, month, last + 1),
            };
            assert_eq!((year, month, day), expected);
            held = Date { year, month, day };
        }
    }

    #[test]
    fn reads_the_columns() {
        let decoder = decoder(
            &[
                column("id", ColumnType::Number, 10, 0),
                column("name", ColumnType::Character, 5, 0),
            ],
            &[row(&[text("1", 10), text("abc", 5)])],
        );
        let names: Vec<&str> = decoder.columns().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name"]);
        assert_eq!(decoder.columns()[0].column_type, ColumnType::Number);
        assert_eq!(decoder.columns()[0].length, 10);
    }

    #[test]
    fn reads_a_number_without_decimals_as_an_integer() {
        let mut decoder = decoder(
            &[column("n", ColumnType::Number, 10, 0)],
            &[row(&[text("  42", 10)])],
        );
        assert_eq!(first(&mut decoder), Some(Value::Integer(42)));
    }

    #[test]
    fn reads_a_number_with_decimals_as_a_float() {
        let mut decoder = decoder(
            &[column("n", ColumnType::Number, 10, 2)],
            &[row(&[text("3.50", 10)])],
        );
        assert_eq!(first(&mut decoder), Some(Value::Float(3.5)));
    }

    #[test]
    fn reads_an_unset_number_as_no_value() {
        // A blank field and the asterisks of an overflowed one are both ordinary in the
        // wild, and neither is a reason to fail the whole read.
        let mut decoder = decoder(
            &[column("n", ColumnType::Number, 10, 0)],
            &[row(&[text("", 10)]), row(&[text("**********", 10)])],
        );
        assert_eq!(first(&mut decoder), None);
        assert_eq!(first(&mut decoder), None);
    }

    #[test]
    fn reads_a_date() {
        let mut decoder = decoder(
            &[column("d", ColumnType::Date, 8, 0)],
            &[
                row(&[text("20231027", 8)]),
                row(&[text("", 8)]),
                row(&[text("notadate", 8)]),
            ],
        );
        let date = Date {
            year: 2023,
            month: 10,
            day: 27,
        };
        assert_eq!(first(&mut decoder), Some(Value::Date(date)));
        assert_eq!(date.to_string(), "2023-10-27");
        assert_eq!(first(&mut decoder), None);
        assert_eq!(first(&mut decoder), None);
    }

    #[test]
    fn reads_a_logical_as_a_bool() {
        let mut decoder = decoder(
            &[column("l", ColumnType::Logical, 1, 0)],
            &[
                row(&[text("T", 1)]),
                row(&[text("f", 1)]),
                row(&[text("?", 1)]),
            ],
        );
        assert_eq!(first(&mut decoder), Some(Value::Bool(true)));
        assert_eq!(first(&mut decoder), Some(Value::Bool(false)));
        assert_eq!(first(&mut decoder), None);
    }

    #[test]
    fn trims_the_text_of_a_character_on_the_right_only() {
        let mut decoder = decoder(
            &[column("c", ColumnType::Character, 10, 0)],
            &[row(&[text("a b  ", 10)]), row(&[text("", 10)])],
        );
        assert_eq!(first(&mut decoder), Some(Value::Text("a b".to_owned())));
        assert_eq!(first(&mut decoder), None, "a blank field holds no value");
    }

    #[test]
    fn reads_the_binary_column_types() {
        let columns = [
            column("i", ColumnType::Integer, 4, 0),
            column("o", ColumnType::Double, 8, 0),
            column("y", ColumnType::Currency, 8, 0),
            column("t", ColumnType::DateTime, 8, 0),
        ];
        // 2023-10-27 is 19657 days after the epoch.
        let julian_day = 19657 + JULIAN_DAY_OF_EPOCH;
        let mut timestamp = (julian_day as i32).to_le_bytes().to_vec();
        timestamp.extend_from_slice(&(3600 * 1000i32).to_le_bytes());

        let mut decoder = decoder(
            &columns,
            &[row(&[
                7i32.to_le_bytes().to_vec(),
                2.5f64.to_le_bytes().to_vec(),
                1_234_567i64.to_le_bytes().to_vec(),
                timestamp,
            ])],
        );
        let values = decoder.next().unwrap().unwrap().values;
        assert_eq!(values[0], Some(Value::Integer(7)));
        assert_eq!(values[1], Some(Value::Float(2.5)));
        // An amount carries four implied decimals.
        assert_eq!(values[2], Some(Value::Float(123.4567)));
        let Some(Value::DateTime(at)) = values[3] else {
            panic!("a date time")
        };
        assert_eq!(at.to_string(), "2023-10-27T01:00:00.000");
    }

    #[test]
    fn counts_days_into_dates_across_eras() {
        let date = |days| Date::from_epoch_days(days).to_string();
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(-1), "1969-12-31");
        assert_eq!(date(11016), "2000-02-29");
        assert_eq!(date(-719_162), "0001-01-01");
    }

    #[test]
    fn reports_a_deleted_record_rather_than_skipping_it() {
        // The .shp file keeps a geometry for a deleted record, so the reader above has to
        // be told.
        let mut decoder = decoder(
            &[column("c", ColumnType::Character, 3, 0)],
            &[
                row(&[text("aaa", 3)]),
                deleted_row(&[text("bbb", 3)]),
                row(&[text("ccc", 3)]),
            ],
        );
        assert!(!decoder.next().unwrap().unwrap().deleted);
        assert!(decoder.next().unwrap().unwrap().deleted);
        assert_eq!(first(&mut decoder), Some(Value::Text("ccc".to_owned())));
        assert!(decoder.next().unwrap().is_none());
    }

    #[test]
    fn takes_the_charset_from_the_code_page_of_the_table() {
        // 0x03 stands for Windows ANSI, where 0x80 is the sign of the euro.
        let mut decoder = Attributes::new(table(
            0x03,
            &[column("c", ColumnType::Character, 1, 0)],
            &[row(&[vec![0x80]])],
        ))
        .unwrap();
        assert_eq!(first(&mut decoder), Some(Value::Text("€".to_owned())));
    }

    #[test]
    fn falls_back_on_latin1_when_the_table_declares_no_code_page() {
        let mut decoder = Attributes::new(table(
            0x00,
            &[column("c", ColumnType::Character, 1, 0)],
            &[row(&[vec![0xE9]])],
        ))
        .unwrap();
        assert_eq!(first(&mut decoder), Some(Value::Text("é".to_owned())));
    }

    #[test]
    fn prefers_the_charset_it_is_given_over_the_code_page_of_the_table() {
        let mut decoder = Attributes::new(table(
            0x03,
            &[column("c", ColumnType::Character, 2, 0)],
            &[row(&["é".as_bytes().to_vec()])],
        ))
        .unwrap();
        decoder.set_charset(Charset::Utf8);
        assert_eq!(first(&mut decoder), Some(Value::Text("é".to_owned())));
    }

    #[test]
    fn names_charsets_as_sidecars_spell_them() {
        assert_eq!(Charset::from_name("UTF-8\n"), Some(Charset::Utf8));
        assert_eq!(Charset::from_name("utf8"), Some(Charset::Utf8));
        assert_eq!(Charset::from_name("ISO-8859-1"), Some(Charset::Latin1));
        assert_eq!(Charset::from_name("ANSI 1252"), Some(Charset::Windows1252));
        assert_eq!(Charset::from_name("IBM500"), None);
    }

    #[test]
    fn reads_no_more_records_than_the_file_holds() {
        // A writer that interrupted itself leaves a count larger than the records it wrote.
        let mut buffer = table(
            0x03,
            &[column("c", ColumnType::Character, 3, 0)],
            &[row(&[text("aaa", 3)])],
        );
        buffer[4..8].copy_from_slice(&1000u32.to_le_bytes());
        let mut decoder = Attributes::new(buffer).unwrap();
        assert_eq!(first(&mut decoder), Some(Value::Text("aaa".to_owned())));
        assert!(decoder.next().unwrap().is_none());
    }

    #[test]
    fn rejects_columns_that_are_not_terminated() {
        let mut buffer = table(
            0x03,
            &[column("c", ColumnType::Character, 3, 0)],
            &[row(&[text("aaa", 3)])],
        );
        buffer[64] = b'x';
        assert!(matches!(
            Attributes::new(buffer).unwrap_err(),
            Error::Malformed {
                part: Part::Table,
                ..
            }
        ));
    }

    #[test]
    fn rejects_an_unknown_column_type() {
        let mut buffer = table(
            0x03,
            &[column("c", ColumnType::Character, 3, 0)],
            &[row(&[text("aaa", 3)])],
        );
        buffer[32 + 11] = b'!';
        assert!(matches!(
            Attributes::new(buffer).unwrap_err(),
            Error::UnsupportedColumn { code: '!', .. }
        ));
    }

    #[test]
    fn rejects_columns_wider_than_the_record() {
        let mut buffer = table(
            0x03,
            &[column("c", ColumnType::Character, 3, 0)],
            &[row(&[text("aaa", 3)])],
        );
        buffer[10..12].copy_from_slice(&2u16.to_le_bytes());
        assert!(matches!(
            Attributes::new(buffer).unwrap_err(),
            Error::Malformed {
                part: Part::Table,
                ..
            }
        ));
    }
}
