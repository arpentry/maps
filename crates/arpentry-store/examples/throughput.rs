//! What the indexes of an OpenStreetMap import cost, measured rather than assumed.
//!
//! Run it with `cargo run --release -p arpentry-store --example throughput`. It fills each
//! map with coordinates keyed the way node identifiers are keyed, then reads them back in an
//! order the map cannot anticipate, which is the access an import actually makes.
//!
//! The stride is what the run varies: one key every `stride` identifiers, so a stride of one
//! is a planet's identifiers and a larger stride is the same count drawn from a wider range,
//! as an extract's are. It is the axis the two maps disagree on. A dense map answers in a
//! handful of nanoseconds while the keys crowd together and degrades as they spread, because
//! it holds a page for every key that stands alone; a sparse map costs a binary search
//! whatever the stride, and holds nothing for the keys it was not given.

use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

use arpentry_store::{DenseMap, Map, SparseMap};

/// Keys per run. Large enough to leave the caches, small enough that the widest stride below
/// still fits in memory -- a dense map over keys that stand alone is mostly empty pages.
const KEYS: u64 = 2_000_000;

fn main() {
    for stride in [1, 8, 64] {
        println!(
            "\n{KEYS} keys, one every {stride}: a range of {} identifiers",
            KEYS * stride
        );
        measure("DenseMap", stride, DenseMap::anonymous());
        measure("SparseMap", stride, SparseMap::anonymous());
        measure("HashMap", stride, HashMap::new());
    }
}

fn measure(name: &str, stride: u64, mut map: impl Map<[f64; 2]>) {
    let keys: Vec<u64> = (0..KEYS).map(|index| index * stride + 1).collect();
    let coordinate = [6.6327, 46.5218];

    let started = Instant::now();
    for &key in &keys {
        map.insert(key, coordinate).unwrap();
    }
    let filled = started.elapsed();

    // Read in an order the layout does not help with, as an import does: the ways of a file
    // refer to nodes written anywhere in it.
    let probes: Vec<u64> = keys.iter().rev().step_by(7).copied().collect();
    let started = Instant::now();
    let mut found = 0usize;
    for &key in &probes {
        if black_box(map.get(key)).is_some() {
            found += 1;
        }
    }
    let read = started.elapsed();
    assert_eq!(found, probes.len(), "every key was written");

    println!(
        "  {name:<10} fill {:>6} ns/key   lookup {:>6} ns/key",
        filled.as_nanos() / u128::from(KEYS),
        read.as_nanos() / probes.len() as u128,
    );
}
