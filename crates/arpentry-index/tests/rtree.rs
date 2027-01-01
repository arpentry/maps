//! The index is checked against the answer a scan would give.
//!
//! A spatial index has one contract -- every rectangle that meets the query comes back, and
//! nothing else does -- and one way to be sure of it that does not restate the
//! implementation: compare it with testing every rectangle. These tests build both and
//! demand the same answer, over enough shapes and queries to reach the paths that only a
//! full node takes.

use arpentry_index::{RTree, Rect};

mod common;

use common::Spread;

/// Everything the index returns, and everything a scan would return, both sorted.
fn compare(index: &RTree<usize>, held: &[Rect], query: Rect) {
    let mut found: Vec<usize> = index.search(query).map(|(_, value)| *value).collect();
    found.sort_unstable();

    let mut expected: Vec<usize> = held
        .iter()
        .enumerate()
        .filter(|(_, rect)| query.intersects(**rect))
        .map(|(value, _)| value)
        .collect();
    expected.sort_unstable();

    assert_eq!(found, expected, "query {query:?}");
}

#[test]
fn finds_exactly_what_a_scan_finds() {
    let mut spread = Spread::new(1);
    let held: Vec<Rect> = (0..5_000).map(|_| spread.rect(4.0)).collect();

    let mut index = RTree::new();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }
    assert_eq!(index.len(), held.len());

    let mut queries = Spread::new(2);
    for _ in 0..200 {
        compare(&index, &held, queries.rect(10.0));
    }
    // The extremes: everything, nothing, and a single point.
    compare(&index, &held, Rect::new([-1.0, -1.0], [200.0, 200.0]));
    compare(&index, &held, Rect::new([500.0, 500.0], [501.0, 501.0]));
    compare(&index, &held, Rect::point([50.0, 50.0]));
}

#[test]
fn finds_points_among_points() {
    let mut spread = Spread::new(3);
    let held: Vec<Rect> = (0..2_000)
        .map(|_| Rect::point([spread.next() * 100.0, spread.next() * 100.0]))
        .collect();

    let mut index = RTree::new();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }

    let mut queries = Spread::new(4);
    for _ in 0..100 {
        compare(&index, &held, queries.rect(20.0));
    }
}

#[test]
fn an_empty_index_holds_nothing() {
    let index: RTree<usize> = RTree::new();
    assert!(index.is_empty());
    assert_eq!(index.bounds(), None);
    assert_eq!(index.height(), 0);
    assert_eq!(index.search(Rect::point([0.0, 0.0])).count(), 0);
}

#[test]
fn one_value_is_a_tree_of_one_leaf() {
    let mut index = RTree::new();
    let rect = Rect::new([0.0, 0.0], [1.0, 1.0]);
    index.insert(rect, "only");

    assert_eq!(index.len(), 1);
    assert_eq!(index.height(), 1);
    assert_eq!(index.bounds(), Some(rect));
    assert_eq!(index.search(rect).count(), 1);
    assert_eq!(index.search(Rect::point([2.0, 2.0])).count(), 0);
}

#[test]
fn the_tree_grows_a_level_when_a_node_fills() {
    let mut index = RTree::new();
    for value in 0..64 {
        index.insert(Rect::point([f64::from(value), 0.0]), value);
    }
    assert_eq!(index.height(), 1, "sixty-four entries fill one leaf");

    index.insert(Rect::point([64.0, 0.0]), 64);
    assert_eq!(
        index.height(),
        2,
        "the sixty-fifth splits it under a new root"
    );
    assert_eq!(index.len(), 65);

    // Everything is still there and still findable.
    for value in 0..=64 {
        let found: Vec<i32> = index
            .search(Rect::point([f64::from(value), 0.0]))
            .map(|(_, held)| *held)
            .collect();
        assert_eq!(found, [value]);
    }
}

#[test]
fn holds_duplicates_of_a_rectangle() {
    let mut index = RTree::new();
    let rect = Rect::new([0.0, 0.0], [1.0, 1.0]);
    for value in 0..100 {
        index.insert(rect, value);
    }
    assert_eq!(index.len(), 100);
    assert_eq!(index.search(rect).count(), 100);
}

#[test]
fn bounds_cover_everything_inserted() {
    let mut spread = Spread::new(5);
    let held: Vec<Rect> = (0..1_000).map(|_| spread.rect(3.0)).collect();

    let mut index = RTree::new();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }

    let bounds = index.bounds().unwrap();
    for rect in &held {
        assert!(bounds.contains(*rect), "{rect:?} is outside {bounds:?}");
    }
}

#[test]
fn iterating_visits_every_value_once() {
    let mut spread = Spread::new(6);
    let held: Vec<Rect> = (0..1_000).map(|_| spread.rect(2.0)).collect();

    let mut index = RTree::new();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }

    let mut seen: Vec<usize> = index.iter().map(|(_, value)| *value).collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..held.len()).collect::<Vec<_>>());
}

#[test]
fn removing_takes_one_value_and_leaves_the_rest() {
    let mut spread = Spread::new(7);
    let held: Vec<Rect> = (0..2_000).map(|_| spread.rect(3.0)).collect();

    let mut index = RTree::new();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }

    // Take out every third value, then check the index against what is left.
    let mut left: Vec<(Rect, usize)> = held.iter().copied().zip(0..).collect();
    for value in (0..held.len()).step_by(3) {
        assert!(index.remove(held[value], &value), "value {value}");
        left.retain(|(_, held)| *held != value);
    }
    assert_eq!(index.len(), left.len());

    let mut queries = Spread::new(8);
    for _ in 0..100 {
        let query = queries.rect(10.0);
        let mut found: Vec<usize> = index.search(query).map(|(_, value)| *value).collect();
        found.sort_unstable();
        let mut expected: Vec<usize> = left
            .iter()
            .filter(|(rect, _)| query.intersects(*rect))
            .map(|(_, value)| *value)
            .collect();
        expected.sort_unstable();
        assert_eq!(found, expected);
    }
}

#[test]
fn removing_reports_what_it_did_not_find() {
    let mut index = RTree::new();
    let rect = Rect::new([0.0, 0.0], [1.0, 1.0]);
    index.insert(rect, "held");

    assert!(!index.remove(rect, &"never held"), "the value must match");
    assert!(
        !index.remove(Rect::new([0.0, 0.0], [2.0, 2.0]), &"held"),
        "the rectangle must be the one it was inserted with, not one covering it"
    );
    assert_eq!(index.len(), 1);

    assert!(index.remove(rect, &"held"));
    assert!(index.is_empty());
    assert_eq!(index.bounds(), None);
}

#[test]
fn emptying_and_refilling_reuses_the_tree() {
    let mut spread = Spread::new(9);
    let held: Vec<Rect> = (0..500).map(|_| spread.rect(3.0)).collect();

    let mut index = RTree::new();
    for round in 0..3 {
        for (value, rect) in held.iter().enumerate() {
            index.insert(*rect, value);
        }
        assert_eq!(index.len(), held.len(), "round {round}");
        for (value, rect) in held.iter().enumerate() {
            assert!(index.remove(*rect, &value), "round {round}, value {value}");
        }
        assert!(index.is_empty(), "round {round}");
    }
}

#[test]
fn a_clone_is_independent() {
    let mut index = RTree::new();
    for value in 0..200 {
        index.insert(Rect::point([f64::from(value), 0.0]), value);
    }

    let mut copy = index.clone();
    copy.insert(Rect::point([-1.0, 0.0]), -1);
    assert!(copy.remove(Rect::point([0.0, 0.0]), &0));

    assert_eq!(index.len(), 200);
    assert_eq!(copy.len(), 200);
    assert_eq!(index.search(Rect::point([0.0, 0.0])).count(), 1);
    assert_eq!(copy.search(Rect::point([0.0, 0.0])).count(), 0);
    assert_eq!(copy.search(Rect::point([-1.0, 0.0])).count(), 1);
}

#[test]
fn rectangles_stacked_on_one_spot_still_split() {
    // Every rectangle covers every other, so choosing a subtree always finds a container
    // and splitting has no axis to separate them on. The tree must still hold them all.
    let mut index = RTree::new();
    for value in 0..500 {
        index.insert(Rect::new([0.0, 0.0], [100.0, 100.0]), value);
    }
    assert_eq!(index.len(), 500);
    assert_eq!(index.search(Rect::point([50.0, 50.0])).count(), 500);

    for value in 0..500 {
        assert!(index.remove(Rect::new([0.0, 0.0], [100.0, 100.0]), &value));
    }
    assert!(index.is_empty());
}
