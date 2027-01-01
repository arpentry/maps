//! What an R-tree buys over testing every rectangle.
//!
//! Run it with `cargo run --release -p arpentry-index --example search`. It builds an
//! index over rectangles scattered across a square, then answers small window queries
//! against it and against a scan of the same rectangles, and checks the two agree before
//! reporting what each cost.
//!
//! The scan is the honest baseline, and it is not always the loser: below a few thousand
//! rectangles a linear pass over contiguous memory is hard to beat, and the tree only starts
//! to pay once the count is large enough that most of it can be skipped.

use std::hint::black_box;
use std::time::Instant;

use arpentry_index::{RTree, Rect};

// The same fixture the tests use; see tests/common/mod.rs.
#[path = "../tests/common/mod.rs"]
mod common;

use common::Spread;

fn main() {
    println!(
        "{:>10}  {:>12}  {:>12}  {:>10}",
        "rectangles", "index", "scan", "speed-up"
    );
    for count in [1_000, 10_000, 100_000, 1_000_000] {
        measure(count);
    }
}

fn measure(count: usize) {
    let mut spread = Spread::new(1);
    let held: Vec<Rect> = (0..count).map(|_| spread.rect(0.5)).collect();

    let mut index = RTree::new();
    let started = Instant::now();
    for (value, rect) in held.iter().enumerate() {
        index.insert(*rect, value);
    }
    let built = started.elapsed();

    // Windows of a hundredth of the square, which is the shape of a tile query.
    let mut queries = Spread::new(2);
    let windows: Vec<Rect> = (0..1_000).map(|_| queries.rect(10.0)).collect();

    let started = Instant::now();
    let mut from_index = 0usize;
    for window in &windows {
        from_index += black_box(index.search(*window).count());
    }
    let searched = started.elapsed();

    let started = Instant::now();
    let mut from_scan = 0usize;
    for window in &windows {
        from_scan += black_box(held.iter().filter(|rect| window.intersects(**rect)).count());
    }
    let scanned = started.elapsed();

    assert_eq!(from_index, from_scan, "the index and the scan must agree");

    println!(
        "{count:>10}  {:>9} ns  {:>9} ns  {:>9.0}x    (build {:>4} ns/rect, height {})",
        searched.as_nanos() / windows.len() as u128,
        scanned.as_nanos() / windows.len() as u128,
        scanned.as_secs_f64() / searched.as_secs_f64(),
        built.as_nanos() / count as u128,
        index.height(),
    );
}
