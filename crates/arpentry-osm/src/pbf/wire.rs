//! The protobuf wire format, read directly.
//!
//! A generated decoder builds a tree of owned values: every packed array of a block becomes a
//! `Vec`, filled once so that the views can walk it once and throw it away. Over a country
//! extract that parse costs more than the decompression it follows, so the block is read from
//! its bytes instead, and the arrays stay where they are until something asks for them.
//!
//! Only what a PBF file uses is here: varints, zigzag, length-delimited fields, and enough
//! field skipping that a file written against a later schema still reads.

/// A position in a protobuf message.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

/// How a field's value is encoded, which is what lets an unknown field be skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wire {
    Varint,
    Fixed64,
    Bytes,
    Fixed32,
}

impl Wire {
    fn parse(tag: u64) -> Option<Self> {
        match tag & 0b111 {
            0 => Some(Wire::Varint),
            1 => Some(Wire::Fixed64),
            2 => Some(Wire::Bytes),
            5 => Some(Wire::Fixed32),
            _ => None,
        }
    }
}

/// The fields of a message, each its number and its value, in the order they are written.
///
/// For a message met once per file or per blob, where what is read of it matters more than
/// how fast: a block's own fields are walked on a [`Cursor`]. Ends with `None` in place of a
/// field where the bytes are not a message.
pub(super) fn fields(bytes: &[u8]) -> impl Iterator<Item = Option<(u32, Field<'_>)>> {
    let mut cursor = Cursor::new(bytes);
    let mut broken = false;
    std::iter::from_fn(move || {
        if broken || cursor.is_empty() {
            return None;
        }
        let field = cursor.field();
        broken = field.is_none();
        Some(field)
    })
}

/// The value of a field, as the wire tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// Of a width no field this reader knows is written in.
    Fixed,
}

impl<'a> Cursor<'a> {
    fn field(&mut self) -> Option<(u32, Field<'a>)> {
        let (number, wire) = self.tag()?;
        let value = match wire {
            Wire::Varint => Field::Varint(self.varint()?),
            Wire::Bytes => Field::Bytes(self.bytes()?),
            Wire::Fixed64 | Wire::Fixed32 => {
                self.skip(wire)?;
                Field::Fixed
            }
        };
        Some((number, value))
    }

    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes, position: 0 }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.position >= self.bytes.len()
    }

    /// Reads the number and encoding of the next field.
    pub(super) fn tag(&mut self) -> Option<(u32, Wire)> {
        let tag = self.varint()?;
        Some((u32::try_from(tag >> 3).ok()?, Wire::parse(tag)?))
    }

    /// Reads a base-128 varint.
    pub(super) fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.bytes.get(self.position)?;
            self.position += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// Reads a length-delimited field: a string, a packed array, or a submessage.
    pub(super) fn bytes(&mut self) -> Option<&'a [u8]> {
        let length = usize::try_from(self.varint()?).ok()?;
        let end = self.position.checked_add(length)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    /// Steps over a field this reader does not know.
    pub(super) fn skip(&mut self, wire: Wire) -> Option<()> {
        match wire {
            Wire::Varint => self.varint().map(|_| ()),
            Wire::Bytes => self.bytes().map(|_| ()),
            Wire::Fixed64 => self.advance(8),
            Wire::Fixed32 => self.advance(4),
        }
    }

    /// Where the cursor sits, so that a submessage can be recorded rather than copied.
    pub(super) fn offset(&self) -> usize {
        self.position
    }

    /// Steps over the rest of a varint that went on past its ten bytes, which reads as zero.
    /// `None` when there was no such varint, but the end of the bytes.
    #[cold]
    fn pass_endless(&mut self) -> Option<u64> {
        let rest = self.bytes.get(self.position..)?;
        self.position += rest.iter().position(|byte| byte & 0x80 == 0)? + 1;
        Some(0)
    }

    fn advance(&mut self, length: usize) -> Option<()> {
        let end = self.position.checked_add(length)?;
        if end > self.bytes.len() {
            return None;
        }
        self.position = end;
        Some(())
    }
}

/// Reads a varint the schema declares `int64`. The format spells a negative one as its
/// two's complement, so the wrap is the encoding rather than a loss.
#[expect(clippy::cast_possible_wrap, reason = "the wrap is the encoding")]
pub(super) fn as_i64(value: u64) -> i64 {
    value as i64
}

/// The same for an `int32`, whose two's complement the format writes widened to 64 bits.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "the upper half only repeats the sign"
)]
pub(super) fn as_i32(value: u64) -> i32 {
    value as u32 as i32
}

/// Undoes the zigzag encoding a `sint64` is written in, which is how the format spells the
/// negative deltas of a delta-coded array.
#[expect(
    clippy::cast_possible_wrap,
    reason = "a value shifted down fits, and a bit does"
)]
pub(super) fn zigzag(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

/// Reads a `sint32`: zigzag-coded like a `sint64`, but narrowed to 32 bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a value the schema declares 32 bits wide"
)]
pub(super) fn zigzag_i32(value: u64) -> i32 {
    zigzag(value) as i32
}

/// Walks a packed array of varints.
///
/// An array that ends where a varint does is walked to its end, whatever is in it: a value
/// of more than the ten bytes a varint has is stepped over and reads as zero, where stopping
/// would lose the values after it. So a walk gives as many values as [`count`](Self::count)
/// counts, and an array is checked by its last byte alone.
#[derive(Debug, Clone)]
pub(super) struct Varints<'a> {
    cursor: Cursor<'a>,
}

impl<'a> Varints<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Varints {
            cursor: Cursor::new(bytes),
        }
    }

    /// The number of values, counted without decoding them: a varint ends at the first byte
    /// with its high bit clear.
    pub(super) fn count(bytes: &[u8]) -> usize {
        bytes.iter().filter(|byte| **byte & 0x80 == 0).count()
    }

    /// The next value, or zero once the array runs out.
    ///
    /// A short array is what a writer produces when a field is constant, and the format's own
    /// defaults are zero, so running off the end is a value rather than an error.
    pub(super) fn next_or_zero(&mut self) -> u64 {
        self.next().unwrap_or(0)
    }

    /// The next delta of a zigzag-coded array.
    pub(super) fn next_delta(&mut self) -> i64 {
        zigzag(self.next_or_zero())
    }
}

impl Iterator for Varints<'_> {
    type Item = u64;

    fn next(&mut self) -> Option<Self::Item> {
        self.cursor.varint().or_else(|| self.cursor.pass_endless())
    }
}
