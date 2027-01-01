//! Checks what an import wrote: that every area is a valid polygon, and how many features
//! carry each key, so that two imports of one file can be compared.
//!
//! ```sh
//! cargo run --release -p arpentry-import --example check -- data/osm.areas landuse building
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use arpentry_collection::Collection;
use geo::{Geometry, Validation};
use rayon::prelude::*;

/// Invalid areas by the kind of element they were built from and why, each with how many
/// there are and one of them, so that it can be looked at.
type Reasons = BTreeMap<(&'static str, String), (u64, u64)>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path: PathBuf = args
        .next()
        .ok_or("usage: check <data>/<collection> [key ...]")?
        .into();
    let keys: Vec<String> = args.collect();
    let collection = Collection::open(&path)?;

    let (areas, reasons) = collection
        .par_iter()
        .fold(
            || (0u64, Reasons::new()),
            |(areas, mut reasons), feature| {
                let geometry = feature.geometry();
                if !matches!(geometry, Geometry::Polygon(_) | Geometry::MultiPolygon(_)) {
                    return (areas, reasons);
                }
                if let Err(reason) = geometry.check_validation() {
                    let kind = ["node", "way", "relation", "?"][(feature.id() & 3) as usize];
                    let entry = reasons
                        .entry((kind, reason.to_string()))
                        .or_insert((0, feature.id()));
                    entry.0 += 1;
                }
                (areas + 1, reasons)
            },
        )
        .reduce(
            || (0, Reasons::new()),
            |(a, mut left), (b, right)| {
                for (reason, (count, id)) in right {
                    left.entry(reason).or_insert((0, id)).0 += count;
                }
                (a + b, left)
            },
        );
    let invalid: u64 = reasons.values().map(|(count, _)| count).sum();
    println!(
        "{}: {} features, {areas} areas, {invalid} invalid",
        collection.name(),
        collection.len()
    );
    for ((kind, reason), (count, id)) in &reasons {
        println!("  {count} {kind}s: {reason} (e.g. {id})");
    }
    for key in &keys {
        let count = collection
            .par_iter()
            .filter(|feature| feature.has(key))
            .count();
        println!("  {key}: {count}");
    }
    Ok(())
}
