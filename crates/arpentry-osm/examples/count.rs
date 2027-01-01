//! Counts the entities of a PBF file, timing each stage of the read.
//!
//! Run it against a real extract to see where the time goes, which is the only way to decide
//! what is worth optimising next:
//!
//! ```sh
//! cargo run --release --features rayon --example count -- planet.osm.pbf
//! ```
//!
//! The stages are cumulative, each adding one layer of work to the one before:
//!
//! - **index** walks the file, reading block headers and skipping over payloads.
//! - **decode** adds the positioned read, the decompression and the protobuf parse.
//! - **walk** adds iterating every entity through the borrowed views.
//! - **owned** adds copying every entity into the owned model, which is what a caller pays
//!   for using `to_entities` instead of the views.

use std::fs::File;
use std::time::Instant;

use arpentry_osm::pbf::{Decoder, Reader};
use rayon::iter::{IntoParallelIterator, ParallelIterator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: count <file.osm.pbf>");
        std::process::exit(2);
    };
    let bytes = File::open(&path)?.metadata()?.len();
    println!(
        "{path}: {:.1} MiB, {} threads",
        mib(bytes),
        rayon::current_num_threads()
    );

    let start = Instant::now();
    let reader = Reader::open(&path)?;
    report("index", start, bytes, &format!("{} blocks", reader.len()));

    let start = Instant::now();
    let blocks: usize = (0..reader.len())
        .into_par_iter()
        .map_init(Decoder::new, |decoder, index| {
            decoder.block(&reader, index).map(|_| 1)
        })
        .sum::<arpentry_osm::Result<usize>>()?;
    report("decode", start, bytes, &format!("{blocks} blocks"));

    let start = Instant::now();
    let counts = reader
        .par_blocks()
        .map(|block| -> arpentry_osm::Result<Counts> {
            let block = block?;
            let Some(data) = block.data() else {
                return Ok(Counts::default());
            };
            let mut counts = Counts::default();
            for node in data.nodes() {
                counts.nodes += 1;
                counts.tags += node.tags().len();
            }
            for way in data.ways() {
                counts.ways += 1;
                counts.refs += way.refs().count();
                counts.tags += way.tags().len();
            }
            for relation in data.relations() {
                counts.relations += 1;
                counts.members += relation.members().count();
                counts.tags += relation.tags().len();
            }
            Ok(counts)
        })
        .try_reduce(Counts::default, |a, b| Ok(a.merge(b)))?;
    report("walk", start, bytes, &counts.to_string());

    let start = Instant::now();
    let owned: usize = reader
        .par_blocks()
        .map(|block| Ok(block?.to_entities().len()))
        .sum::<arpentry_osm::Result<usize>>()?;
    report("owned", start, bytes, &format!("{owned} entities copied"));

    Ok(())
}

#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    nodes: usize,
    ways: usize,
    relations: usize,
    tags: usize,
    refs: usize,
    members: usize,
}

impl Counts {
    fn merge(self, other: Self) -> Self {
        Counts {
            nodes: self.nodes + other.nodes,
            ways: self.ways + other.ways,
            relations: self.relations + other.relations,
            tags: self.tags + other.tags,
            refs: self.refs + other.refs,
            members: self.members + other.members,
        }
    }
}

impl std::fmt::Display for Counts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} nodes, {} ways, {} relations, {} tags, {} refs, {} members",
            self.nodes, self.ways, self.relations, self.tags, self.refs, self.members
        )
    }
}

/// A file size in MiB. The cast is inexact past 8 PiB, which no extract reaches.
#[allow(clippy::cast_precision_loss)]
fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn report(stage: &str, start: Instant, bytes: u64, detail: &str) {
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "{stage:>7}  {:>8.3} s  {:>8.1} MiB/s   {detail}",
        seconds,
        mib(bytes) / seconds
    );
}
