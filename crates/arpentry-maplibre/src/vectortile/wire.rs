//! The protobuf wire format, read and written directly.
//!
//! A vector tile is four messages deep and every field of them is a varint, a string or a
//! packed array. Generated code would build a tree of owned values on the way in and on
//! the way out; over a tile of a thousand features that is most of the cost of reading it.
//! So the bytes are read where they lie and written as they are produced, and this module
//! is the little of the wire format that takes.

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

    fn code(self) -> u64 {
        match self {
            Wire::Varint => 0,
            Wire::Fixed64 => 1,
            Wire::Bytes => 2,
            Wire::Fixed32 => 5,
        }
    }
}

/// A position in a protobuf message.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes, position: 0 }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.position >= self.bytes.len()
    }

    /// How far into the message the cursor is, in bytes.
    pub(super) fn position(&self) -> usize {
        self.position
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

    pub(super) fn fixed32(&mut self) -> Option<u32> {
        let end = self.position.checked_add(4)?;
        let bytes = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    pub(super) fn fixed64(&mut self) -> Option<u64> {
        let end = self.position.checked_add(8)?;
        let bytes = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    }

    /// Steps over a field this reader does not know.
    pub(super) fn skip(&mut self, wire: Wire) -> Option<()> {
        match wire {
            Wire::Varint => self.varint().map(|_| ()),
            Wire::Bytes => self.bytes().map(|_| ()),
            Wire::Fixed64 => self.fixed64().map(|_| ()),
            Wire::Fixed32 => self.fixed32().map(|_| ()),
        }
    }
}

/// Walks a packed array of varints.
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
}

impl Iterator for Varints<'_> {
    type Item = u64;

    fn next(&mut self) -> Option<Self::Item> {
        self.cursor.varint()
    }
}

/// A varint the schema declares `int64`: a negative one is its two's complement.
#[expect(clippy::cast_possible_wrap, reason = "the wrap is the encoding")]
pub(super) fn as_i64(value: u64) -> i64 {
    value as i64
}

/// Undoes the zigzag encoding of a `sint64`.
#[expect(
    clippy::cast_possible_wrap,
    reason = "a value shifted down fits, and a bit does"
)]
pub(super) fn unzigzag(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

/// Undoes the zigzag encoding of a geometry parameter, which the specification stores
/// widened to 32 bits.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a value the specification keeps to 32 bits"
)]
pub(super) fn unzigzag_i32(value: u64) -> i32 {
    unzigzag(value) as i32
}

/// The zigzag encoding of a geometry parameter.
#[expect(clippy::cast_sign_loss, reason = "the wrap is the encoding")]
pub(super) fn zigzag_i32(value: i32) -> u32 {
    ((value << 1) ^ (value >> 31)) as u32
}

/// A varint the schema declares `int64`, as the wire spells it.
#[expect(clippy::cast_sign_loss, reason = "the wrap is the encoding")]
pub(super) fn from_i64(value: i64) -> u64 {
    value as u64
}

/// The zigzag encoding of a `sint64`.
#[expect(clippy::cast_sign_loss, reason = "the wrap is the encoding")]
pub(super) fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "each byte carries the low seven bits"
)]
pub(super) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_key(out: &mut Vec<u8>, field: u32, wire: Wire) {
    put_varint(out, (u64::from(field) << 3) | wire.code());
}

/// Writes a varint field.
pub(super) fn put_u64(out: &mut Vec<u8>, field: u32, value: u64) {
    put_key(out, field, Wire::Varint);
    put_varint(out, value);
}

/// Writes a length-delimited field: a string, a packed array or a submessage.
pub(super) fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    put_key(out, field, Wire::Bytes);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

pub(super) fn put_f32(out: &mut Vec<u8>, field: u32, value: f32) {
    put_key(out, field, Wire::Fixed32);
    out.extend_from_slice(&value.to_le_bytes());
}

pub(super) fn put_f64(out: &mut Vec<u8>, field: u32, value: f64) {
    put_key(out, field, Wire::Fixed64);
    out.extend_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip() {
        for value in [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX] {
            let mut out = Vec::new();
            put_varint(&mut out, value);
            assert_eq!(Cursor::new(&out).varint(), Some(value));
        }
    }

    #[test]
    fn zigzag_round_trips() {
        for value in [0, 1, -1, 25, -25, i32::MAX, i32::MIN] {
            assert_eq!(unzigzag_i32(u64::from(zigzag_i32(value))), value);
        }
        assert_eq!(zigzag_i32(-1), 1);
        assert_eq!(zigzag_i32(1), 2);
        assert_eq!(unzigzag(zigzag(-5)), -5);
    }

    #[test]
    fn fields_are_read_back() {
        let mut out = Vec::new();
        put_u64(&mut out, 1, 5);
        put_bytes(&mut out, 2, b"ab");
        put_f32(&mut out, 3, 1.5);
        put_f64(&mut out, 4, -2.5);
        let mut cursor = Cursor::new(&out);
        assert_eq!(cursor.tag(), Some((1, Wire::Varint)));
        assert_eq!(cursor.varint(), Some(5));
        assert_eq!(cursor.tag(), Some((2, Wire::Bytes)));
        assert_eq!(cursor.bytes(), Some(&b"ab"[..]));
        assert_eq!(cursor.tag(), Some((3, Wire::Fixed32)));
        assert_eq!(cursor.fixed32().map(f32::from_bits), Some(1.5));
        assert_eq!(cursor.tag(), Some((4, Wire::Fixed64)));
        assert_eq!(cursor.fixed64().map(f64::from_bits), Some(-2.5));
        assert!(cursor.is_empty());
    }
}
