//! Laying a graph's edges on the ground.
//!
//! Given a [`Terrain`], every edge is sampled every [`SPACING`] metres, smoothed along its
//! length, and drawn straight from end to end where it is a bridge or a tunnel, whose
//! ground is a valley floor or a mountain. The samples give the edge its stretches, which
//! its travel times climb over, and its shape points their heights. Whatever the edges were
//! imported from, they are laid the same way.

use arpentry_dem::terrain::Terrain;
use rayon::prelude::*;

use crate::graph::{Stretch, Way};
use crate::point::{self, Point};
use crate::{Error, Result};

/// The longest an edge goes between two samples of the ground, in metres: a little more
/// than a pixel of Mapterhorn's zoom 12 at Swiss latitudes.
const SPACING: f64 = 20.0;
/// How far either side of a sample the ground is averaged over, in metres. A road is cut
/// into the slope it climbs, and the model's pixels straddle the cut: averaging along the
/// road keeps its grade and drops the noise of the slope across it.
const SMOOTHING: f64 = 100.0;

/// A point the ground is sampled at: where along its edge, in metres, and which point of
/// the shape it is, if it is one.
struct Sample {
    point: Point,
    along: f64,
    vertex: Option<usize>,
}

/// The samples of a shape: each of its points, and as many between as keep them
/// [`SPACING`] apart at most.
fn samples(shape: &[Point]) -> Vec<Sample> {
    let mut samples = Vec::with_capacity(shape.len());
    let mut along = 0.0;
    for (index, pair) in shape.windows(2).enumerate() {
        let length = pair[0].distance(pair[1]);
        samples.push(Sample {
            point: pair[0],
            along,
            vertex: Some(index),
        });
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a count of samples along a segment"
        )]
        let between = (length / SPACING).ceil() as usize;
        for step in 1..between {
            #[expect(clippy::cast_precision_loss, reason = "a small count")]
            let fraction = step as f64 / between as f64;
            samples.push(Sample {
                point: point::between(pair[0], pair[1], fraction),
                along: along + length * fraction,
                vertex: None,
            });
        }
        along += length;
    }
    if let Some(&last) = shape.last() {
        samples.push(Sample {
            point: last,
            along,
            vertex: Some(shape.len() - 1),
        });
    }
    samples
}

/// How many edges are laid on the ground at once. Each holds some eighty bytes per sample
/// while it is, a sample every [`SPACING`] metres: all the planet's roads at once would be
/// several hundred GB.
const BATCH: usize = 1 << 22;

/// Lays every edge on the ground: the heights of its shape points, and its stretches.
/// `structures` says of each edge whether it is a bridge or a tunnel.
pub(crate) fn elevate(edges: &mut [Way], structures: &[bool], terrain: &Terrain) -> Result<()> {
    edges
        .chunks_mut(BATCH)
        .zip(structures.chunks(BATCH))
        .try_for_each(|(edges, structures)| elevate_batch(edges, structures, terrain))
}

/// Lays some edges on the ground, each tile under them decoded once.
fn elevate_batch(edges: &mut [Way], structures: &[bool], terrain: &Terrain) -> Result<()> {
    let samples: Vec<Vec<Sample>> = edges.par_iter().map(|way| samples(&way.shape)).collect();

    // Every sample, by the tile it falls on, so that each tile is decoded once.
    let mut keyed: Vec<(arpentry_pmtiles::TileCoord, u32, u32)> = samples
        .iter()
        .enumerate()
        .flat_map(|(edge, samples)| {
            samples.iter().enumerate().map(move |(index, sample)| {
                (
                    terrain.coord(sample.point.lon(), sample.point.lat()),
                    u32::try_from(edge).expect("fewer than 2^32 edges"),
                    u32::try_from(index).expect("fewer than 2^32 samples on an edge"),
                )
            })
        })
        .collect();
    keyed.par_sort_unstable_by_key(|&(coord, _, _)| coord);
    let groups: Vec<&[(arpentry_pmtiles::TileCoord, u32, u32)]> =
        keyed.chunk_by(|a, b| a.0 == b.0).collect();
    let heights: Vec<Vec<(u32, u32, f64)>> = groups
        .into_par_iter()
        .map(|group| {
            let tile = terrain
                .tile(group[0].0)
                .map_err(|error| Error::Terrain(error.to_string()))?;
            Ok(group
                .iter()
                .map(|&(_, edge, index)| {
                    let sample = &samples[edge as usize][index as usize];
                    let height = tile.as_ref().map_or(f64::NAN, |tile| {
                        tile.elevation(sample.point.lon(), sample.point.lat())
                    });
                    (edge, index, height)
                })
                .collect())
        })
        .collect::<Result<_>>()?;
    let mut ground: Vec<Vec<f64>> = samples.iter().map(|s| vec![f64::NAN; s.len()]).collect();
    for (edge, index, height) in heights.into_iter().flatten() {
        ground[edge as usize][index as usize] = height;
    }

    edges
        .par_iter_mut()
        .zip(samples)
        .zip(ground)
        .zip(structures)
        .for_each(|(((way, samples), ground), &structure)| {
            let heights = profile(&samples, &ground, structure);
            if heights.iter().any(|height| height.is_nan()) {
                return;
            }
            way.stretches = samples
                .windows(2)
                .zip(heights.windows(2))
                .map(|(pair, rise)| Stretch {
                    length: pair[1].along - pair[0].along,
                    rise: rise[1] - rise[0],
                })
                .collect();
            #[expect(clippy::cast_possible_truncation, reason = "a height in metres")]
            let shape_heights = samples
                .iter()
                .zip(&heights)
                .filter(|(sample, _)| sample.vertex.is_some())
                .map(|(_, &height)| height as f32)
                .collect();
            way.heights = shape_heights;
        });
    Ok(())
}

/// The heights of an edge's samples: straight from end to end over a structure, and
/// otherwise the ground averaged over [`SMOOTHING`] either side, the ends kept as they are
/// so that edges meet at a junction at one height.
fn profile(samples: &[Sample], ground: &[f64], structure: bool) -> Vec<f64> {
    let (first, last) = (ground[0], ground[ground.len() - 1]);
    let length = samples[samples.len() - 1].along;
    if structure {
        return samples
            .iter()
            .map(|sample| {
                if length > 0.0 {
                    first + (last - first) * sample.along / length
                } else {
                    first
                }
            })
            .collect();
    }
    let mut heights = Vec::with_capacity(ground.len());
    let mut window = 0..0;
    for (index, sample) in samples.iter().enumerate() {
        if index == 0 || index == samples.len() - 1 {
            heights.push(ground[index]);
            continue;
        }
        while samples[window.start].along < sample.along - SMOOTHING {
            window.start += 1;
        }
        while window.end < samples.len() && samples[window.end].along <= sample.along + SMOOTHING {
            window.end += 1;
        }
        #[expect(clippy::cast_precision_loss, reason = "a small count")]
        let mean = ground[window.clone()].iter().sum::<f64>() / window.len() as f64;
        heights.push(mean);
    }
    heights
}
