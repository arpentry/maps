//! Turning a name into the key it is found by.
//!
//! The build and the query must agree exactly: a name keyed one way and looked up another
//! is a name nobody finds. So there is one function, and it is the only place that decides
//! what `Genève`, `GENÈVE` and `Geneve` have in common.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Letters that carry their difference in the letter itself rather than in a mark, so
/// decomposition leaves them alone and a reader typing the plain form finds nothing.
///
/// `ß` is the one that matters here: OpenStreetMap spells Swiss and German streets both
/// ways, and `Bahnhofstraße` and `Bahnhofstrasse` have to be one key. The rest are the
/// same case in other alphabets, kept short on purpose -- this is a fold, not a
/// transliteration, and transliteration is a build-time expansion of the key set rather
/// than another arm here.
fn expand(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ł' => "l",
        'þ' => "th",
        'ı' => "i",
        _ => return None,
    })
}

/// The key a name is found by: decomposed, stripped of combining marks, lowercased, with
/// every run of anything else read as one space and none at the ends.
///
/// Compatibility decomposition rather than canonical, so that the ligatures and the
/// full-width forms a gazetteer collects arrive as the letters a reader types.
///
/// Public because whoever builds the entries has to group them by the same key the index
/// will store them under. A pipeline that collapsed `Genève` and `Geneve` into two entries
/// would key both identically here and answer one query with the same place twice, so the
/// two sides cannot each have a normalizer of their own.
#[must_use]
pub fn normalize(text: &str) -> String {
    let mut key = String::with_capacity(text.len());
    // A space is written only once something follows it, which drops the leading and
    // trailing runs without a trim afterwards.
    let mut pending = false;
    for c in text.nfkd() {
        if is_combining_mark(c) {
            continue;
        }
        if !c.is_alphanumeric() {
            pending = true;
            continue;
        }
        if pending && !key.is_empty() {
            key.push(' ');
        }
        pending = false;
        for lower in c.to_lowercase() {
            match expand(lower) {
                Some(expansion) => key.push_str(expansion),
                None => key.push(lower),
            }
        }
    }
    key
}

/// The words of a key, in the order they were written.
///
/// A key holds single spaces and no others, so splitting on one is the whole of it.
pub(crate) fn tokens(key: &str) -> impl Iterator<Item = &str> {
    key.split(' ').filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_and_case_leave_one_key() {
        assert_eq!(normalize("Genève"), "geneve");
        assert_eq!(normalize("GENÈVE"), "geneve");
        assert_eq!(normalize("Geneve"), "geneve");
        assert_eq!(normalize("Zürich"), "zurich");
    }

    #[test]
    fn a_letter_that_is_not_a_marked_letter_is_expanded() {
        // The one that decides whether a German street is found by its Swiss spelling.
        assert_eq!(normalize("Bahnhofstraße"), normalize("Bahnhofstrasse"));
        assert_eq!(normalize("Ærø"), "aero");
    }

    #[test]
    fn punctuation_reads_as_one_space_and_none_at_the_ends() {
        assert_eq!(normalize("  Rue de la Gare, 3 "), "rue de la gare 3");
        assert_eq!(normalize("St.-Anna-Weg"), "st anna weg");
        assert_eq!(normalize("---"), "");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn a_key_splits_into_the_words_it_was_written_with() {
        let key = normalize("Rue de la Gare");
        assert_eq!(
            tokens(&key).collect::<Vec<_>>(),
            ["rue", "de", "la", "gare"]
        );
        assert_eq!(tokens("").count(), 0);
    }
}
