//! What Wikidata places at the items a map links to, without the map linking to it: the
//! festival held in a town, the company headquartered in it, the novel set in it.
//!
//! Such an item says so itself, by a statement whose value is the place (`P276 location =
//! Montreux`), so it is found in the same pass as the places: which places there are is
//! known before the pass begins. A town is the location of many items, most of them read by
//! nobody, so only the most widely written about are kept for each, as they come, and an
//! item no place keeps any longer is let go (`docs/wikidata.md` §12).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::item::{Item, Related, Relation, Role};

/// How many related items a place keeps. A card shows a few, and a brief reads the articles
/// of fewer; twelve is room for a town's festivals, institutions and stories without its
/// every building.
pub(crate) const MOST: usize = 12;

/// An item that says it is at some of the places, as the build will write it.
pub(crate) struct Candidate {
    /// Its record, pictures excepted.
    pub(crate) item: Item,
    pub(crate) files: Vec<(Role, String)>,
    /// How many places keep it still.
    kept_by: usize,
}

/// How an item ranks among those related to one place: the one more wikis write about
/// first, and of two written about as widely, the older item, so that the choice does not
/// depend on the order of the dump.
type Rank = (usize, Reverse<u64>);

/// The items related to each place, the best [`MOST`] of each, as the dump is read.
#[derive(Default)]
pub(crate) struct Kept {
    candidates: HashMap<u64, Candidate>,
    /// By place: the items kept, the worst on top, so that a better one replaces it.
    places: HashMap<u64, BinaryHeap<Reverse<(Rank, Relation)>>>,
}

impl Kept {
    /// Offers `item`, written about by `sitelinks` wikis, to each place it relates to.
    /// Its record is kept while one of them keeps it.
    pub(crate) fn offer(
        &mut self,
        item: u64,
        sitelinks: usize,
        relations: &[(Relation, u64)],
        candidate: impl FnOnce() -> (Item, Vec<(Role, String)>),
    ) {
        let rank = (sitelinks, Reverse(item));
        let mut kept_by = 0;
        let mut dropped = Vec::new();
        for &(relation, place) in relations {
            let heap = self.places.entry(place).or_default();
            if heap.len() == MOST && heap.peek().is_some_and(|worst| worst.0.0 >= rank) {
                continue;
            }
            heap.push(Reverse((rank, relation)));
            kept_by += 1;
            if heap.len() > MOST {
                let Reverse(((_, Reverse(worst)), _)) = heap.pop().expect("more than MOST");
                dropped.push(worst);
            }
        }
        if kept_by == 0 {
            return;
        }
        let (record, files) = candidate();
        self.candidates.insert(
            item,
            Candidate {
                item: record,
                files,
                kept_by,
            },
        );
        for worst in dropped {
            if let Some(candidate) = self.candidates.get_mut(&worst) {
                candidate.kept_by -= 1;
                if candidate.kept_by == 0 {
                    self.candidates.remove(&worst);
                }
            }
        }
    }

    /// The items kept for each place, the best first, and the record of every item kept.
    pub(crate) fn finish(self) -> (HashMap<u64, Vec<Related>>, HashMap<u64, Candidate>) {
        let candidates = self.candidates;
        let places = self
            .places
            .into_iter()
            .map(|(place, heap)| {
                let related = heap
                    .into_sorted_vec()
                    .into_iter()
                    .map(|Reverse(((_, Reverse(item)), relation))| {
                        // Every item a place keeps is a candidate: one is let go only once
                        // no place keeps it.
                        let record = &candidates[&item].item;
                        Related {
                            relation,
                            item,
                            labels: record.labels.clone(),
                            descriptions: record.descriptions.clone(),
                        }
                    })
                    .collect();
                (place, related)
            })
            .collect();
        (places, candidates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(kept: &mut Kept, item: u64, sitelinks: usize, places: &[u64]) {
        let relations: Vec<_> = places
            .iter()
            .map(|&place| (Relation::Location, place))
            .collect();
        kept.offer(item, sitelinks, &relations, || {
            (Item::default(), Vec::new())
        });
    }

    #[test]
    fn a_place_keeps_the_most_written_about() {
        let mut kept = Kept::default();
        for sitelinks in 1..=20 {
            offer(&mut kept, sitelinks as u64, sitelinks, &[69_354]);
        }
        // Written about as widely as the worst kept, but newer: not kept.
        offer(&mut kept, 100, 9, &[69_354]);
        let (places, candidates) = kept.finish();
        let montreux: Vec<u64> = places[&69_354].iter().map(|r| r.item).collect();
        assert_eq!(montreux, (9..=20).rev().collect::<Vec<_>>());
        assert_eq!(candidates.len(), MOST);
        assert!(!candidates.contains_key(&8));
    }

    #[test]
    fn an_item_is_let_go_once_no_place_keeps_it() {
        let mut kept = Kept::default();
        offer(&mut kept, 1, 1, &[10, 20]);
        for item in 2..=13 {
            offer(&mut kept, item, 5, &[10]);
        }
        // Pushed out of 10, still kept by 20.
        assert!(kept.candidates.contains_key(&1));
        for item in 14..=25 {
            offer(&mut kept, item, 5, &[20]);
        }
        assert!(!kept.candidates.contains_key(&1));
        let (places, candidates) = kept.finish();
        assert_eq!(places[&10].len(), MOST);
        assert_eq!(candidates.len(), 2 * MOST);
    }
}
