//! Values whose size is not known from their type.

/// A value that can be written to a log and read back.
///
/// Fixed-size values need none of this: [`bytemuck::Pod`] already says a type is its bytes,
/// which is what [`crate::DenseMap`] and [`crate::List`] ask for. This trait is for the
/// rest -- a list of node references, a set of tags -- where the size is a property of the
/// value rather than of the type.
///
/// Framing is not the implementer's business. A log records how long each record is and
/// hands [`Record::decode`] exactly those bytes, so an implementation never reads a length
/// prefix, never guards against a short slice, and never has an error to report.
///
/// Decoding is infallible by construction: the bytes came from [`Record::encode`]. An
/// implementation reading bytes that did not is free to return whatever it can make of them,
/// but must not panic -- a file truncated by a crash would otherwise take the reader with
/// it. Both implementations below hold to that by ignoring a ragged tail.
pub trait Record: Sized {
    /// Appends the bytes of this value to `out`.
    fn encode(&self, out: &mut Vec<u8>);

    /// Reads back a value from the bytes [`Record::encode`] wrote.
    fn decode(bytes: &[u8]) -> Self;
}

/// A list of identifiers, delta-encoded and then written as varints.
///
/// This is the encoding for identifiers, not the obvious encoding for a `Vec<u64>`, and the
/// distinction is worth stating because the impl covers every `Vec<u64>` this crate stores.
/// The lists it exists for are the node references of a way and the members of a relation.
/// Their identifiers ascend, mostly by small steps, because the file that holds them was
/// written in identifier order. Storing the differences turns a planet's worth of
/// eight-byte identifiers into one or two bytes each; on the ways of an OpenStreetMap
/// extract the encoded list is around a quarter of the flat one.
///
/// The steps are signed -- a way may refer backwards -- so a difference is zigzagged before
/// it is written, which keeps a small step short whichever way it goes. Values that do not
/// ascend still round-trip; they cost up to ten bytes each rather than eight, so a list of
/// hashes or of unrelated numbers is stored here at a loss.
impl Record for Vec<u64> {
    #[expect(
        clippy::cast_possible_wrap,
        reason = "identifiers are read as bits so that the step between two is signed; \
                  decode reverses it, so a value above i64::MAX round-trips"
    )]
    fn encode(&self, out: &mut Vec<u8>) {
        let mut previous = 0i64;
        for &value in self {
            let current = value as i64;
            put_varint(out, zigzag(current.wrapping_sub(previous)));
            previous = current;
        }
    }

    #[expect(
        clippy::cast_sign_loss,
        reason = "the inverse of encode, over the same bits"
    )]
    fn decode(bytes: &[u8]) -> Self {
        // Every varint is at least one byte, so the encoded length bounds the count. One
        // allocation instead of the handful a list of a hundred references would grow
        // through, and delta-encoded identifiers keep the over-allocation within a factor
        // of two.
        let mut values = Vec::with_capacity(bytes.len());
        let mut previous = 0i64;
        let mut rest = bytes;
        while let Some((encoded, tail)) = take_varint(rest) {
            previous = previous.wrapping_add(unzigzag(encoded));
            values.push(previous as u64);
            rest = tail;
        }
        values
    }
}

/// Bytes, stored as they are.
impl Record for Vec<u8> {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }

    fn decode(bytes: &[u8]) -> Self {
        bytes.to_vec()
    }
}

/// Text, stored as UTF-8. Bytes that are not UTF-8 decode to the replacement character
/// rather than to an error, so a damaged file yields a damaged string and not a panic.
impl Record for String {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.as_bytes());
    }

    fn decode(bytes: &[u8]) -> Self {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Maps a signed step onto an unsigned one that is small when the step is small.
///
/// The casts below reinterpret the bits rather than the number, which is the whole point of
/// the encoding: a step of -1 has to become the one-byte 1, not an error.
#[expect(
    clippy::cast_sign_loss,
    reason = "zigzag reinterprets the bits; the pair with unzigzag round-trips every i64"
)]
fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

#[expect(
    clippy::cast_possible_wrap,
    reason = "the inverse of zigzag, over the same bits"
)]
fn unzigzag(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

/// Writes seven bits per byte, low group first, with the high bit set while more follow.
#[expect(
    clippy::cast_possible_truncation,
    reason = "seven bits at a time, and the loop shifts away what it has written"
)]
fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Reads one varint and returns it with the bytes that follow, or `None` at the end of the
/// slice and on a varint the slice cuts short.
fn take_varint(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0u64;
    for (index, &byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (index * 7);
        if byte < 0x80 {
            return Some((value, &bytes[index + 1..]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<R: Record + PartialEq + std::fmt::Debug>(value: &R) -> R {
        let mut bytes = Vec::new();
        value.encode(&mut bytes);
        R::decode(&bytes)
    }

    #[test]
    fn identifier_lists_round_trip() {
        for list in [
            vec![],
            vec![0],
            vec![1, 2, 3],
            vec![u64::MAX / 2, 1, u64::MAX / 2],
            (1_000_000_000..1_000_000_100).collect(),
        ] {
            assert_eq!(round_trip(&list), list);
        }
    }

    #[test]
    fn ascending_identifiers_cost_about_a_byte_each() {
        let way: Vec<u64> = (8_000_000_000..8_000_000_100).collect();
        let mut bytes = Vec::new();
        way.encode(&mut bytes);
        // The first identifier costs its full width, the ninety-nine steps of one cost a
        // byte each. Flat, the same list would be eight hundred bytes.
        assert!(bytes.len() < 120, "{} bytes", bytes.len());
    }

    #[test]
    fn text_and_bytes_round_trip() {
        assert_eq!(round_trip(&"Grand-Rue".to_string()), "Grand-Rue");
        assert_eq!(round_trip(&vec![0u8, 1, 2]), vec![0u8, 1, 2]);
    }

    #[test]
    fn a_truncated_record_decodes_to_what_it_holds() {
        let mut bytes = Vec::new();
        vec![1u64, 2, 3].encode(&mut bytes);
        bytes.pop();
        assert_eq!(Vec::<u64>::decode(&bytes), vec![1, 2]);
    }
}
