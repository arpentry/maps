//! The few ways a record writes a value: a number in as few bytes as it needs, and text
//! with its length before it.
//!
//! One place for them because a shard's entries, an entry's details and a schedule's rules
//! are read back by the same reader, and two spellings of a varint are two formats.

/// A number in seven-bit groups, least significant first, the high bit saying another
/// follows: a small number is one byte.
pub(crate) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        #[expect(clippy::cast_possible_truncation, reason = "masked to seven bits")]
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    #[expect(clippy::cast_possible_truncation, reason = "below 0x80")]
    out.push(value as u8);
}

pub(crate) fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

pub(crate) fn put_text(out: &mut Vec<u8>, text: &str) {
    put_varint(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

pub(crate) fn take_text<'a>(bytes: &mut &'a [u8]) -> Option<&'a str> {
    let length = usize::try_from(varint(bytes)?).ok()?;
    let (text, rest) = bytes.split_at_checked(length)?;
    *bytes = rest;
    std::str::from_utf8(text).ok()
}

/// A signed number as [`put_varint`] writes an unsigned one, folded so that a small
/// magnitude of either sign is small: 0, -1, 1, -2 as 0, 1, 2, 3.
pub(crate) fn put_signed(out: &mut Vec<u8>, value: i64) {
    #[expect(clippy::cast_sign_loss, reason = "the fold is over the bits")]
    put_varint(out, ((value << 1) ^ (value >> 63)) as u64);
}

pub(crate) fn signed(bytes: &mut &[u8]) -> Option<i64> {
    let folded = varint(bytes)?;
    #[expect(clippy::cast_possible_wrap, reason = "the fold is over the bits")]
    Some((folded >> 1) as i64 ^ -((folded & 1) as i64))
}

/// One byte.
pub(crate) fn byte(bytes: &mut &[u8]) -> Option<u8> {
    let (&first, rest) = bytes.split_first()?;
    *bytes = rest;
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_varint_survives_its_bytes() {
        for value in [0, 1, 127, 128, 300, u64::MAX] {
            let mut out = Vec::new();
            put_varint(&mut out, value);
            let mut read = out.as_slice();
            assert_eq!(varint(&mut read), Some(value));
            assert!(read.is_empty());
        }
        // Truncated bytes read as nothing rather than as a panic.
        assert_eq!(varint(&mut &[0x80u8][..]), None);
    }

    #[test]
    fn a_signed_number_survives_its_bytes() {
        for value in [0, -1, 1, -430, 4_478, 8_849, i64::MIN, i64::MAX] {
            let mut out = Vec::new();
            put_signed(&mut out, value);
            assert_eq!(signed(&mut out.as_slice()), Some(value));
        }
        let mut small = Vec::new();
        put_signed(&mut small, -1);
        assert_eq!(small.len(), 1);
    }
}
