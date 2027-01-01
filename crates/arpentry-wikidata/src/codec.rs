//! The few ways a record writes a value: a number in as few bytes as it needs, and text
//! with its length before it.
//!
//! The same spelling as the gazetteer's, kept apart because the two archives are two
//! formats that agree by choice rather than by contract: neither reads the other's bytes.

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
    fn numbers_and_text_survive_their_bytes() {
        for value in [0, 1, 127, 128, 300, u64::MAX] {
            let mut out = Vec::new();
            put_varint(&mut out, value);
            assert_eq!(varint(&mut out.as_slice()), Some(value));
        }
        for value in [0, -1, 1, -500, 2_026, i64::MIN, i64::MAX] {
            let mut out = Vec::new();
            put_signed(&mut out, value);
            assert_eq!(signed(&mut out.as_slice()), Some(value));
        }
        let mut out = Vec::new();
        put_text(&mut out, "Château de Chillon");
        assert_eq!(take_text(&mut out.as_slice()), Some("Château de Chillon"));
        // Truncated bytes read as nothing rather than as a panic.
        assert_eq!(varint(&mut &[0x80u8][..]), None);
        assert_eq!(take_text(&mut &[5u8, b'a'][..]), None);
    }
}
