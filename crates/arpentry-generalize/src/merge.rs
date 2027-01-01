//! Fusing neighbouring areas into the region they read as.

use arpentry_index::{RTree, Rect, hilbert};
use geo::algorithm::buffer::{BufferStyle, LineJoin};
use geo::{BoundingRect, Buffer, MultiPolygon, Polygon, unary_union};
use rayon::prelude::*;

/// How far, as a multiple of the distance, a dilation may reach past a shape at a corner:
/// the default mitre limit of GEOS, which the reference pipeline this follows buffers with.
const MITRE_LIMIT: f64 = 5.0;

/// The sharpest corner, in radians, that a dilation or an erosion keeps as a corner rather
/// than cutting off.
///
/// The areas this merges were drawn by hand along fences and roads, so their corners are
/// mostly right angles, and a round join would turn each one into a fan of vertices that
/// the erosion then has to walk back. A miter keeps a corner one vertex and brings it back
/// square. A corner sharper than this is bevelled, because its miter would reach far past
/// the shape and drag the union with it: the miter of a corner of angle `a` reaches
/// `1 / sin(a / 2)` times the distance, and this is the angle at which that ratio is the
/// [`MITRE_LIMIT`].
const SHARPEST_CORNER: f64 = 0.402_715_842_464_045_5;

/// How a dilation and an erosion turn a corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Corners {
    /// Kept as corners, unless sharper than [`SHARPEST_CORNER`]: for areas drawn by hand
    /// along fences and roads, whose corners are mostly right angles.
    #[default]
    Mitred,
    /// Cut off. For ground traced from a raster, whose outline is steps a pixel wide that
    /// no one drew, and for shapes the mitred offset does not come back from: `i_overlay`
    /// 4.5.2, the version `geo` 0.33 builds on, extracts the contours of some polygons
    /// offset with a miter without ever finishing, and a level of the planet's land cover
    /// met one, of 16 parts and 2,032 rings over the north of Côte d'Ivoire, which it
    /// offsets bevelled in 40 ms.
    Bevelled,
}

/// The areas fused with the neighbours they nearly touch.
///
/// Every polygon is grown by `grow`, the grown shapes are united, and the union is shrunk
/// by `shrink` again. Two areas closer than twice the growth run into each other on the way
/// out and stay joined on the way back; an area with nothing nearby comes back as it went
/// in, give or take what the joins round off. That is the whole of the operation, and what
/// it is for: a patchwork of fields separated by lanes a pixel wide reads, at a small scale,
/// as the one region it is.
///
/// Holes narrower than twice the growth are filled for the same reason. A shrink smaller
/// than the growth leaves every shape swollen by the difference on each side, so that
/// nothing comes back narrower than twice it: neither a ribbon that went in thin, nor the
/// neck where two areas were joined. A shrink equal to the growth is a plain closing, and
/// an area narrower than twice it may come back thinner or in pieces, the erosion taking
/// back from each side what the dilation gave.
///
/// The result is valid -- its rings are disjoint and its holes inside their outlines -- and
/// depends on the input alone, not on anything else in the process. A `grow` of zero or
/// less unites the areas without growing them, and a `shrink` of zero or less leaves them
/// grown.
///
/// Areas that cannot reach one another are merged apart, on every core. Two grown shapes
/// meet only if their envelopes, each widened by the furthest a dilation reaches, overlap;
/// so the areas fall into components under that test, and a component's union is the same
/// whether or not the others are in the overlay with it. What is gained is not only the
/// cores: a region's fields go through the overlay with that region's edges, not a
/// country's, and the components are ordered by their first area, so the answer is the
/// same from one run to the next.
#[must_use]
pub fn merge_areas(polygons: Vec<Polygon<f64>>, grow: f64, shrink: f64) -> MultiPolygon<f64> {
    merge_areas_with(polygons, grow, shrink, Corners::Mitred)
}

/// [`merge_areas`], turning corners as `corners` says rather than keeping them.
#[must_use]
pub fn merge_areas_with(
    polygons: Vec<Polygon<f64>>,
    grow: f64,
    shrink: f64,
    corners: Corners,
) -> MultiPolygon<f64> {
    let reach = grow.max(0.0) * MITRE_LIMIT;
    let components = components(&polygons, reach);
    let mut slots: Vec<Option<Polygon<f64>>> = polygons.into_iter().map(Some).collect();
    let apart: Vec<Vec<Polygon<f64>>> = components
        .into_iter()
        .map(|members| {
            members
                .into_iter()
                .filter_map(|member| slots[member].take())
                .collect()
        })
        .collect();
    let merged: Vec<MultiPolygon<f64>> = apart
        .into_par_iter()
        .map(|component| merge_component(component, grow, shrink, corners))
        .collect();
    MultiPolygon::new(merged.into_iter().flat_map(|multi| multi.0).collect())
}

/// The areas grouped into those that can reach one another when each is widened by
/// `reach` on every side: the transitive closure of overlapping widened envelopes. Each
/// group is in the order the areas were given, and the groups are in the order of their
/// first area. An area with no envelope, being empty, is in no group.
fn components(polygons: &[Polygon<f64>], reach: f64) -> Vec<Vec<usize>> {
    let envelopes: Vec<Option<Rect>> = polygons
        .iter()
        .map(|polygon| {
            let bounds = polygon.bounding_rect()?;
            Some(Rect::new(
                [bounds.min().x - reach, bounds.min().y - reach],
                [bounds.max().x + reach, bounds.max().y + reach],
            ))
        })
        .collect();
    let mut index = RTree::new();
    for (position, envelope) in envelopes.iter().enumerate() {
        if let Some(envelope) = envelope {
            index.insert(*envelope, position);
        }
    }
    let mut union = UnionFind::new(polygons.len());
    for (position, envelope) in envelopes.iter().enumerate() {
        if let Some(envelope) = envelope {
            for (_, &other) in index.search(*envelope) {
                union.unite(position, other);
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut group_of: Vec<Option<usize>> = vec![None; polygons.len()];
    for (position, envelope) in envelopes.iter().enumerate() {
        if envelope.is_none() {
            continue;
        }
        let root = union.find(position);
        let group = *group_of[root].get_or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(position);
    }
    groups
}

/// Disjoint sets over `0..n`, joined as overlaps are found.
struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut item: usize) -> usize {
        while self.parent[item] != item {
            self.parent[item] = self.parent[self.parent[item]];
            item = self.parent[item];
        }
        item
    }

    fn unite(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // The smaller root wins, so a set's root is its first member and the groups
            // come out in the order of their first area.
            let (low, high) = if a < b { (a, b) } else { (b, a) };
            self.parent[high] = low;
        }
    }
}

/// How many areas a component is dilated and united in one overlay. Past this, the work
/// is split: a patchwork that reaches across a country is one component, and one overlay
/// over it is one core at work while the others wait.
const CHUNK: usize = 512;

/// One component, merged as the whole would be.
///
/// A small component goes through one overlay. A large one is sorted along a Hilbert
/// curve, so that a chunk of it is a neighbourhood, and each chunk is dilated and united on
/// its own core; the chunks are then united pairwise, level by level, until one is left.
/// Dilation is per ring and union is associative, so this is the same union in a different
/// order, and the order is fixed by the sort and the pairing, not by which core was free.
/// The erosion then runs on each polygon of the union on its own: the polygons of a valid
/// union are apart, and an erosion only takes away, so eroding them apart is eroding them
/// together.
fn merge_component(
    polygons: Vec<Polygon<f64>>,
    grow: f64,
    shrink: f64,
    corners: Corners,
) -> MultiPolygon<f64> {
    let grown = if polygons.len() <= CHUNK {
        dilate(polygons, grow, corners)
    } else {
        let mut parts: Vec<MultiPolygon<f64>> = along_curve(polygons)
            .par_chunks(CHUNK)
            .map(|chunk| dilate(chunk.to_vec(), grow, corners))
            .collect();
        while parts.len() > 1 {
            parts = parts
                .par_chunks(2)
                .map(|pair| match pair {
                    [one] => one.clone(),
                    both => unary_union(both),
                })
                .collect();
        }
        parts.pop().unwrap_or_else(|| MultiPolygon::new(Vec::new()))
    };
    if shrink <= 0.0 {
        return grown;
    }
    let eroded: Vec<Polygon<f64>> = grown
        .0
        .into_par_iter()
        .flat_map_iter(|polygon| polygon.buffer_with_style(style(-shrink, corners)).0)
        .collect();
    MultiPolygon::new(eroded)
}

/// The areas grown by `grow` and united, or only united when there is no growth.
/// Outlining a multipolygon offsets every ring and resolves the result in one overlay, so
/// the union comes with the dilation: one sweep over every edge, not one per pair of
/// neighbours.
fn dilate(polygons: Vec<Polygon<f64>>, grow: f64, corners: Corners) -> MultiPolygon<f64> {
    let areas = MultiPolygon::new(polygons);
    if grow <= 0.0 {
        unary_union(&areas.0)
    } else {
        areas.buffer_with_style(style(grow, corners))
    }
}

/// The areas in the order of a Hilbert curve over their envelopes' centres, so that any
/// run of them is a neighbourhood. Ties keep the order they were given in.
fn along_curve(polygons: Vec<Polygon<f64>>) -> Vec<Polygon<f64>> {
    let centres: Vec<[f64; 2]> = polygons
        .iter()
        .map(|polygon| {
            polygon.bounding_rect().map_or([0.0, 0.0], |bounds| {
                [
                    f64::midpoint(bounds.min().x, bounds.max().x),
                    f64::midpoint(bounds.min().y, bounds.max().y),
                ]
            })
        })
        .collect();
    let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
    for centre in &centres {
        for axis in 0..2 {
            low[axis] = low[axis].min(centre[axis]);
            high[axis] = high[axis].max(centre[axis]);
        }
    }
    // Each centre on a grid of 2^32 cells across the component, which puts the coarse
    // structure of the curve well above the resolution of any area.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a fraction of the span, in [0, 1], scaled to the grid"
    )]
    let cell = |axis: usize, value: f64| {
        let span = high[axis] - low[axis];
        if span <= 0.0 {
            0
        } else {
            ((value - low[axis]) / span * 4_294_967_295.0) as u32
        }
    };
    let mut keyed: Vec<(u64, Polygon<f64>)> = centres
        .into_iter()
        .zip(polygons)
        .map(|(centre, polygon)| (hilbert(cell(0, centre[0]), cell(1, centre[1])), polygon))
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, polygon)| polygon).collect()
}

fn style(distance: f64, corners: Corners) -> BufferStyle<f64> {
    BufferStyle::new(distance).line_join(match corners {
        Corners::Mitred => LineJoin::Miter(SHARPEST_CORNER),
        Corners::Bevelled => LineJoin::Bevel,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use geo::{Area, BoundingRect, Validation, polygon};

    use super::*;

    fn square(x: f64, y: f64, side: f64) -> Polygon<f64> {
        polygon![
            (x: x, y: y),
            (x: x + side, y: y),
            (x: x + side, y: y + side),
            (x: x, y: y + side),
        ]
    }

    #[test]
    fn fuses_neighbours_closer_than_twice_the_growth() {
        let merged = merge_areas(
            vec![square(0.0, 0.0, 10.0), square(11.0, 0.0, 10.0)],
            1.0,
            1.0,
        );
        assert_eq!(merged.0.len(), 1);
        assert!(merged.is_valid());
        let bounds = merged.bounding_rect().unwrap();
        assert!((bounds.min().x - 0.0).abs() < 1e-9 && (bounds.max().x - 21.0).abs() < 1e-9);
        assert!(
            (merged.unsigned_area() - 210.0).abs() < 1e-6,
            "the lane is filled"
        );
    }

    #[test]
    fn leaves_distant_areas_as_they_were() {
        let merged = merge_areas(
            vec![square(0.0, 0.0, 10.0), square(15.0, 0.0, 10.0)],
            1.0,
            1.0,
        );
        assert_eq!(merged.0.len(), 2);
        for polygon in &merged {
            assert!(
                (polygon.unsigned_area() - 100.0).abs() < 1e-6,
                "the corners come back"
            );
            assert_eq!(polygon.exterior().0.len(), 5, "and come back square");
        }
    }

    #[test]
    fn unites_touching_and_overlapping_areas() {
        let merged = merge_areas(
            vec![
                square(0.0, 0.0, 10.0),
                square(10.0, 0.0, 10.0),
                square(5.0, 5.0, 10.0),
            ],
            0.0,
            0.0,
        );
        assert_eq!(merged.0.len(), 1);
        assert!(merged.is_valid());
        assert!((merged.unsigned_area() - 250.0).abs() < 1e-6);
    }

    #[test]
    fn a_dilation_unites_what_overlaps() {
        let merged = merge_areas(
            vec![square(0.0, 0.0, 10.0), square(5.0, 5.0, 10.0)],
            1.0,
            1.0,
        );
        assert_eq!(merged.0.len(), 1);
        assert!(merged.is_valid());
        assert!(
            merged.0[0].interiors().is_empty(),
            "no hole where they overlap"
        );
        assert!((merged.unsigned_area() - 175.0).abs() < 1e-6);
    }

    #[test]
    fn fills_a_hole_narrower_than_twice_the_growth() {
        let ring = polygon!(
            exterior: [(x: 0.0, y: 0.0), (x: 20.0, y: 0.0), (x: 20.0, y: 20.0), (x: 0.0, y: 20.0)],
            interiors: [[(x: 9.5, y: 5.0), (x: 10.5, y: 5.0), (x: 10.5, y: 15.0), (x: 9.5, y: 15.0)]],
        );
        let merged = merge_areas(vec![ring], 1.0, 1.0);
        assert_eq!(merged.0.len(), 1);
        assert!(merged.0[0].interiors().is_empty());
    }

    #[test]
    fn a_shrink_short_of_the_growth_leaves_the_difference_on_every_side() {
        let ribbon =
            polygon![(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 100.0, y: 0.5), (x: 0.0, y: 0.5)];
        let merged = merge_areas(vec![ribbon], 1.1, 1.0);
        assert_eq!(merged.0.len(), 1);
        let bounds = merged.bounding_rect().unwrap();
        let (min, max) = (bounds.min(), bounds.max());
        assert!(
            (min.y + 0.1).abs() < 1e-6 && (max.y - 0.6).abs() < 1e-6,
            "{min:?} {max:?}"
        );
        assert!(
            (min.x + 0.1).abs() < 1e-6 && (max.x - 100.1).abs() < 1e-6,
            "{min:?} {max:?}"
        );
    }

    /// A corner of fifteen degrees has a miter 7.7 times the distance long; under a limit of
    /// five it is bevelled instead, and reaches no further than the limit allows.
    #[test]
    fn a_needle_is_bevelled_at_the_mitre_limit() {
        let needle = polygon![(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 100.0, y: 26.8)];
        let grown = merge_areas(vec![needle], 1.0, 0.0);
        let tip = grown.bounding_rect().unwrap().min().x;
        assert!(tip > -5.0, "the tip reached {tip}");
        let square = merge_areas(vec![square(0.0, 0.0, 10.0)], 1.0, 0.0);
        assert_eq!(
            square.0[0].exterior().0.len(),
            5,
            "a right angle keeps its miter"
        );
    }

    /// Two patches far apart go through the overlay apart, and come out in the order of
    /// their first field, whichever order the fields were given in.
    #[test]
    fn areas_that_cannot_reach_one_another_are_merged_apart_and_in_order() {
        let near = [square(0.0, 0.0, 10.0), square(11.0, 0.0, 10.0)];
        let far = [square(1000.0, 0.0, 10.0), square(1011.0, 0.0, 10.0)];
        let merged = merge_areas(
            vec![
                far[0].clone(),
                near[0].clone(),
                far[1].clone(),
                near[1].clone(),
            ],
            1.0,
            1.0,
        );
        assert_eq!(merged.0.len(), 2);
        assert!(merged.is_valid());
        let first = merged.0[0].bounding_rect().unwrap();
        assert!(
            (first.min().x - 1000.0).abs() < 1e-9,
            "the far patch was given first"
        );
        assert!((merged.0[1].unsigned_area() - 210.0).abs() < 1e-6);
        assert_eq!(
            components(&[square(0.0, 0.0, 10.0), square(20.0, 0.0, 10.0)], 5.0),
            [[0, 1]],
            "a reach that closes the gap joins the components"
        );
        assert_eq!(
            components(&[square(0.0, 0.0, 10.0), square(20.0, 0.0, 10.0)], 4.9),
            [[0], [1]]
        );
    }

    #[test]
    fn is_deterministic() {
        let fields: Vec<Polygon<f64>> = (0..50)
            .map(|i| square(f64::from(i) * 10.5, f64::from(i % 7), 10.0))
            .collect();
        assert_eq!(
            merge_areas(fields.clone(), 1.0, 1.0),
            merge_areas(fields, 1.0, 1.0)
        );
    }

    /// A patchwork of fields a lane apart, the shape an area chain merges on every tile.
    /// Run with `--nocapture` to see how long it takes.
    #[test]
    fn merges_a_patchwork_of_fields() {
        let side = 60;
        let fields: Vec<Polygon<f64>> = (0..side * side)
            .map(|i| square(f64::from(i % side) * 10.5, f64::from(i / side) * 10.5, 10.0))
            .collect();
        let start = Instant::now();
        let merged = merge_areas(fields, 1.0, 1.0);
        let elapsed = start.elapsed();
        eprintln!(
            "merged {} fields into {} in {elapsed:?}",
            side * side,
            merged.0.len()
        );
        assert_eq!(merged.0.len(), 1);
        assert!(merged.is_valid());
        let width = f64::from(side) * 10.5 - 0.5;
        assert!((merged.unsigned_area() - width * width).abs() < 1e-3);
    }
}
