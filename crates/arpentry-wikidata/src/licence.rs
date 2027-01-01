//! The licences a Commons file may be shown under, as a closed list.
//!
//! Commons states a file's licence as a Wikidata item (P275), or, for a file nobody holds
//! a copyright in, its copyright status (P6216). Showing an image means crediting it as its
//! licence asks, and a page can only do that for a licence it knows: so the list is
//! compiled in, a file under any other is not shown, and a later version of the list is a
//! later version of this crate rather than a lookup at build time.
//!
//! The list is what 4,000 random Commons files carry, surveyed on 2026-10-04: the generic
//! Creative Commons licences, the GFDL, the Free Art License, and the ways Commons says a
//! file is in the public domain. Together they cover all but a handful of the files that
//! state a licence at all. To those, the ports a Swiss map meets: the first Swiss build
//! showed 85% of the pictures its items name, and of a sample of those it dropped, three
//! in five were under a French or German port, "copyrighted free use" or "attribution
//! only" -- Romandie's photographers favour the French ones.

/// A licence a file may be shown under: its Wikidata item, what a credit calls it, and
/// where its terms are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Licence {
    item: u64,
    name: &'static str,
    url: Option<&'static str>,
}

const fn licence(item: u64, name: &'static str, url: &'static str) -> Licence {
    Licence {
        item,
        name,
        url: Some(url),
    }
}

/// A licence with no terms to link to, only a name to credit it by.
const fn named(item: u64, name: &'static str) -> Licence {
    Licence {
        item,
        name,
        url: None,
    }
}

/// What every way of saying "in the public domain" is shown as. No terms to link: there
/// are none.
const fn public_domain(item: u64) -> Licence {
    Licence {
        item,
        name: "Public domain",
        url: None,
    }
}

/// Stated as a licence (P275).
const LICENCES: [Licence; 26] = [
    licence(
        20_007_257,
        "CC BY 4.0",
        "https://creativecommons.org/licenses/by/4.0/",
    ),
    licence(
        18_199_165,
        "CC BY-SA 4.0",
        "https://creativecommons.org/licenses/by-sa/4.0/",
    ),
    licence(
        14_947_546,
        "CC BY 3.0",
        "https://creativecommons.org/licenses/by/3.0/",
    ),
    licence(
        14_946_043,
        "CC BY-SA 3.0",
        "https://creativecommons.org/licenses/by-sa/3.0/",
    ),
    licence(
        18_810_333,
        "CC BY 2.5",
        "https://creativecommons.org/licenses/by/2.5/",
    ),
    licence(
        19_113_751,
        "CC BY-SA 2.5",
        "https://creativecommons.org/licenses/by-sa/2.5/",
    ),
    licence(
        19_125_117,
        "CC BY 2.0",
        "https://creativecommons.org/licenses/by/2.0/",
    ),
    licence(
        19_068_220,
        "CC BY-SA 2.0",
        "https://creativecommons.org/licenses/by-sa/2.0/",
    ),
    licence(
        47_001_652,
        "CC BY-SA 1.0",
        "https://creativecommons.org/licenses/by-sa/1.0/",
    ),
    licence(
        42_716_613,
        "CC BY-SA 3.0 DE",
        "https://creativecommons.org/licenses/by-sa/3.0/de/",
    ),
    licence(
        80_837_139,
        "CC BY-SA 3.0 AT",
        "https://creativecommons.org/licenses/by-sa/3.0/at/",
    ),
    licence(
        75_470_422,
        "CC BY 2.0 FR",
        "https://creativecommons.org/licenses/by/2.0/fr/",
    ),
    licence(
        77_355_872,
        "CC BY-SA 2.0 FR",
        "https://creativecommons.org/licenses/by-sa/2.0/fr/",
    ),
    licence(
        86_240_326,
        "CC BY-SA 3.0 FR",
        "https://creativecommons.org/licenses/by-sa/3.0/fr/",
    ),
    licence(
        75_466_259,
        "CC BY 2.0 DE",
        "https://creativecommons.org/licenses/by/2.0/de/",
    ),
    licence(
        77_143_083,
        "CC BY-SA 2.0 DE",
        "https://creativecommons.org/licenses/by-sa/2.0/de/",
    ),
    licence(
        18_810_143,
        "CC BY 3.0 US",
        "https://creativecommons.org/licenses/by/3.0/us/",
    ),
    licence(
        56_292_840,
        "CC BY-SA 3.0 IGO",
        "https://creativecommons.org/licenses/by-sa/3.0/igo/",
    ),
    licence(
        6_938_433,
        "CC0",
        "https://creativecommons.org/publicdomain/zero/1.0/",
    ),
    licence(
        7_257_361,
        "Public Domain Mark",
        "https://creativecommons.org/publicdomain/mark/1.0/",
    ),
    licence(
        50_829_104,
        "GFDL 1.2",
        "https://www.gnu.org/licenses/old-licenses/fdl-1.2.html",
    ),
    licence(
        26_921_686,
        "GFDL 1.2",
        "https://www.gnu.org/licenses/old-licenses/fdl-1.2.html",
    ),
    licence(
        152_332,
        "Free Art License",
        "https://artlibre.org/licence/lal/en/",
    ),
    // Free to use however, with the copyright kept; and free to use with credit.
    named(99_578_078, "Copyrighted free use"),
    named(98_923_445, "Attribution only"),
    // Released into the public domain by whoever held the copyright.
    public_domain(98_592_850),
];

/// Stated as a copyright status (P6216): public domain, dedicated to it by whoever held the
/// copyright, and no known restrictions, which is how the Flickr Commons institutions say it.
const STATUSES: [Licence; 3] = [
    public_domain(19_652),
    public_domain(88_088_423),
    Licence {
        item: 99_263_261,
        name: "No known copyright restrictions",
        url: None,
    },
];

/// The categories a licence template files a page in, as the database writes a title, and
/// the licence each amounts to: what a file whose structured data states nothing is shown
/// under.
///
/// Commons states most licences twice, once as structured data and once as a template in
/// the file page's text; the template files the page in a category. A logo states its
/// licence only the second way: `{{PD-textlogo}}`, lettering too plain to hold a copyright,
/// on every one of the forty-three logos the sixty brands Swiss features use most name.
/// The categories of the licences above come along, for the photographs whose structured
/// data is as empty. In order of preference, for a file filed under several.
const CATEGORIES: [(&str, u64); 15] = [
    ("PD_textlogo", 19_652),
    ("CC-Zero", 6_938_433),
    ("CC-PD-Mark", 7_257_361),
    ("PD-self", 98_592_850),
    ("CC-BY-4.0", 20_007_257),
    ("CC-BY-SA-4.0", 18_199_165),
    ("CC-BY-3.0", 14_947_546),
    ("CC-BY-SA-3.0", 14_946_043),
    ("CC-BY-SA-3.0-DE", 42_716_613),
    ("CC-BY-2.5", 18_810_333),
    ("CC-BY-SA-2.5", 19_113_751),
    ("CC-BY-2.0", 19_125_117),
    ("CC-BY-SA-2.0", 19_068_220),
    ("CC-BY-SA-2.0-FR", 77_355_872),
    ("GFDL", 50_829_104),
];

impl Licence {
    /// The licence a page filed in this category is under, with the category's rank among
    /// those that say so -- lower is preferred -- or `None` for a category that says
    /// nothing of a licence. `title` is as the database writes it: `PD_textlogo`.
    pub(crate) fn categorized(title: &[u8]) -> Option<(usize, Self)> {
        let rank = CATEGORIES
            .iter()
            .position(|(category, _)| category.as_bytes() == title)?;
        Some((rank, Self::of(CATEGORIES[rank].1)?))
    }

    /// The licence a file states as this item, if it is one this crate knows.
    #[must_use]
    pub fn stated(item: u64) -> Option<Self> {
        LICENCES.into_iter().find(|licence| licence.item == item)
    }

    /// The licence a file's copyright status amounts to, if it says there is no copyright
    /// to license.
    #[must_use]
    pub fn status(item: u64) -> Option<Self> {
        STATUSES.into_iter().find(|licence| licence.item == item)
    }

    /// The licence an archive names by this item, from either list. For reading back what
    /// a build chose, which is always one of them.
    pub(crate) fn of(item: u64) -> Option<Self> {
        Self::stated(item).or_else(|| Self::status(item))
    }

    /// The Wikidata item of the licence, which is how an archive stores it.
    #[must_use]
    pub fn item(self) -> u64 {
        self.item
    }

    /// What a credit calls it: `CC BY-SA 4.0`.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.name
    }

    /// Where its terms are, for a licence that has terms.
    #[must_use]
    pub fn url(self) -> Option<&'static str> {
        self.url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_licence_is_known_by_its_item_and_only_from_its_own_list() {
        let licence = Licence::stated(18_199_165).unwrap();
        assert_eq!(licence.name(), "CC BY-SA 4.0");
        assert_eq!(Licence::of(licence.item()), Some(licence));
        // Public domain is a status, not a licence a file states.
        assert_eq!(Licence::stated(19_652), None);
        assert_eq!(Licence::status(19_652).unwrap().url(), None);
        // "Copyrighted" is a status that licenses nothing.
        assert_eq!(Licence::status(50_423_863), None);
        assert_eq!(Licence::of(1), None);
    }

    #[test]
    fn a_category_amounts_to_a_licence_the_crate_knows() {
        let (rank, licence) = Licence::categorized(b"PD_textlogo").unwrap();
        assert_eq!(rank, 0);
        assert_eq!(licence.name(), "Public domain");
        assert_eq!(
            Licence::categorized(b"CC-BY-SA-4.0").unwrap().1.name(),
            "CC BY-SA 4.0"
        );
        assert!(Licence::categorized(b"Migros_logos").is_none());
        // Every category names a licence on one of the two lists.
        for (category, item) in CATEGORIES {
            assert!(Licence::of(item).is_some(), "{category}");
        }
    }

    #[test]
    fn no_item_is_listed_twice() {
        let mut items: Vec<u64> = LICENCES.iter().chain(&STATUSES).map(|l| l.item).collect();
        items.sort_unstable();
        let count = items.len();
        items.dedup();
        assert_eq!(items.len(), count);
    }
}
