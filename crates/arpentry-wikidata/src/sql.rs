//! Reading a MediaWiki table dump: the rows of its `INSERT` statements, field by field.
//!
//! A table dump is `mysqldump` output: a `CREATE TABLE`, then `INSERT INTO ... VALUES`
//! statements, Wikimedia's with one row to a line -- `(1,'a'),` -- and the classic form
//! with every row on the statement's own line; both are read. A newline in a string is
//! written `\n`, so a row never spans lines. A field is a number,
//! `NULL`, or a string in single quotes with backslash escapes. A field is handed over as
//! its bytes as written -- a string with its quotes and escapes -- since what this crate
//! asks of these tables is a number, or whether a name is one of a few plain ones, and
//! neither needs a string unescaped.

use std::io::{self, BufRead};

/// Calls `visit` with the fields of every row of every `INSERT` in a dump, and says how
/// many rows there were. A row that does not read -- a statement cut short -- ends its
/// statement, and the next statement is read as usual.
pub(crate) fn rows(mut reader: impl BufRead, mut visit: impl FnMut(&[&[u8]])) -> io::Result<u64> {
    let mut line = Vec::with_capacity(1 << 16);
    let mut count = 0;
    // Rows are read only once a statement has begun, so that nothing in the table's
    // definition is taken for one.
    let mut inserting = false;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(count);
        }
        let mut rest = line.as_slice();
        if let Some(statement) = rest.strip_prefix(b"INSERT INTO ") {
            let Some(at) = find(statement, b" VALUES") else {
                continue;
            };
            inserting = true;
            rest = statement[at + b" VALUES".len()..].trim_ascii_start();
        } else if !inserting {
            continue;
        }
        let mut fields = Vec::with_capacity(16);
        while let Some(after) = row(rest, &mut fields) {
            count += 1;
            visit(&fields);
            rest = after;
        }
    }
}

/// Reads one row, `(a,'b',c)`, into `fields`, and returns what follows it past the comma
/// that separates it from the next; `None` when there is no row left.
fn row<'a>(bytes: &'a [u8], fields: &mut Vec<&'a [u8]>) -> Option<&'a [u8]> {
    fields.clear();
    let mut at = usize::from(bytes.first() == Some(&b','));
    if bytes.get(at) != Some(&b'(') {
        return None;
    }
    at += 1;
    loop {
        let start = at;
        if bytes.get(at) == Some(&b'\'') {
            at += 1;
            loop {
                match bytes.get(at)? {
                    b'\\' => at += 2,
                    b'\'' => break,
                    _ => at += 1,
                }
            }
            at += 1;
        } else {
            while !matches!(bytes.get(at)?, b',' | b')') {
                at += 1;
            }
        }
        fields.push(&bytes[start..at]);
        match bytes.get(at)? {
            b',' => at += 1,
            b')' => return Some(&bytes[at + 1..]),
            _ => return None,
        }
    }
}

/// A field that is a number.
pub(crate) fn number(field: &[u8]) -> Option<u64> {
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// A field that is a string, without its quotes; `None` for one that is not quoted. Its
/// escapes are left as they are, so this compares only with text that has none.
pub(crate) fn quoted(field: &[u8]) -> Option<&[u8]> {
    field.strip_prefix(b"'")?.strip_suffix(b"'")
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_of_every_statement_is_read_field_by_field() {
        let dump = concat!(
            "-- MySQL dump\n",
            "CREATE TABLE `categorylinks` (\n",
            "  `cl_from` int(8) unsigned NOT NULL DEFAULT 0,\n",
            ") ENGINE=InnoDB;\n",
            "INSERT INTO `categorylinks` VALUES (10,'A\\'s, (sort)','2026-01-01 00:00:00','','file',1,7),(11,'B','2026-01-01 00:00:00','','file',1,8);\n",
            "INSERT INTO `categorylinks` VALUES (12,'C','x','','page',1,NULL);\n",
        );
        let mut seen = Vec::new();
        let count = rows(dump.as_bytes(), |fields| {
            seen.push((
                number(fields[0]),
                fields[1].to_vec(),
                number(fields[6]),
                fields.len(),
            ));
        })
        .unwrap();
        assert_eq!(count, 3);
        assert_eq!(seen[0].0, Some(10));
        // A quote and a comma and a bracket inside a string are the string's.
        assert_eq!(seen[0].1, b"'A\\'s, (sort)'");
        assert_eq!(seen[0].2, Some(7));
        assert_eq!(seen[0].3, 7);
        assert_eq!(seen[1].2, Some(8));
        assert_eq!(seen[2].2, None);
        assert_eq!(quoted(b"'PD_textlogo'"), Some(&b"PD_textlogo"[..]));
        assert_eq!(quoted(b"14"), None);
    }

    #[test]
    fn a_row_to_a_line_is_read_as_wikimedia_writes_it() {
        let dump = concat!(
            "CREATE TABLE `linktarget` (\n",
            "  PRIMARY KEY (`lt_id`),\n",
            "(99,0,'not a row: no statement has begun'),\n",
            ") ENGINE=InnoDB;\n",
            "INSERT INTO `linktarget` VALUES\n",
            "(7,14,'PD_textlogo'),\n",
            "(8,0,'A\\nB'),\n",
            "(9,14,'Logos');\n",
            "INSERT INTO `linktarget` VALUES\n",
            "(10,14,'CC-Zero');\n",
        );
        let mut seen = Vec::new();
        rows(dump.as_bytes(), |fields| seen.push(number(fields[0]))).unwrap();
        assert_eq!(seen, [Some(7), Some(8), Some(9), Some(10)]);
    }

    #[test]
    fn a_statement_cut_short_keeps_the_rows_before_the_cut() {
        let dump = "INSERT INTO `t` VALUES (1,'a'),(2,'b\nINSERT INTO `t` VALUES (3,'c');\n";
        let mut seen = Vec::new();
        rows(dump.as_bytes(), |fields| seen.push(number(fields[0]))).unwrap();
        assert_eq!(seen, [Some(1), Some(3)]);
    }
}
