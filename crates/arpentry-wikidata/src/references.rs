//! Which items the map links to, and how often.

use std::collections::HashMap;

/// How many uses make an item shared.
///
/// A feature's own item is used about once -- 1.3 times on the planet, a station's node and
/// its area -- and a brand, an operator or a network is used hundreds or thousands of times.
/// Four sits well between the two, so the shared section holds the vocabulary every city
/// reads and not every item two features happen to share (`docs/wikidata.md` §2).
const SHARED: u32 = 4;

/// The items a map links to, with how many of its features link to each: what the build
/// keeps of the dump, and which of it goes in the shared section.
#[derive(Debug, Clone, Default)]
pub struct References {
    uses: HashMap<u64, u32>,
}

impl References {
    /// Counts one more use of this item.
    pub fn add(&mut self, item: u64) {
        *self.uses.entry(item).or_default() += 1;
    }

    /// How many items are linked to.
    #[must_use]
    pub fn len(&self) -> usize {
        self.uses.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.uses.is_empty()
    }

    pub(crate) fn contains(&self, item: u64) -> bool {
        self.uses.contains_key(&item)
    }

    /// Whether this item is used often enough to be read by many readers in many places,
    /// and so belongs with the others like it.
    pub(crate) fn is_shared(&self, item: u64) -> bool {
        self.uses.get(&item).is_some_and(|&uses| uses >= SHARED)
    }
}

impl Extend<u64> for References {
    fn extend<I: IntoIterator<Item = u64>>(&mut self, items: I) {
        for item in items {
            self.add(item);
        }
    }
}

impl FromIterator<u64> for References {
    fn from_iter<I: IntoIterator<Item = u64>>(items: I) -> Self {
        let mut references = Self::default();
        references.extend(items);
        references
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_used_often_is_shared() {
        let references: References = [7, 7, 7, 7, 42].into_iter().collect();
        assert_eq!(references.len(), 2);
        assert!(references.is_shared(7));
        assert!(!references.is_shared(42));
        assert!(references.contains(42));
        assert!(!references.contains(1));
    }
}
