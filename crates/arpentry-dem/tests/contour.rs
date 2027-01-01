//! The marching squares cases, and the grids that once broke the tracer, from the Java
//! module this one is ported from. Geometries are compared topologically, as the Java tests
//! did, so a ring may start anywhere and run either way.

#![allow(clippy::cast_precision_loss)]

use arpentry_dem::{Grid, contour_lines, contour_polygons};
use geo::{LineString, Polygon, Relate};
use wkt::TryFromWkt;

/// The sixteen configurations of a cell, indexed by the bits of its corners.
const CASES: [[f64; 4]; 16] = [
    [0.0, 0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [1.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
    [1.0, 0.0, 0.0, 1.0],
    [0.0, 1.0, 0.0, 1.0],
    [1.0, 1.0, 0.0, 1.0],
    [0.0, 0.0, 1.0, 0.0],
    [1.0, 0.0, 1.0, 0.0],
    [0.0, 1.0, 1.0, 0.0],
    [1.0, 1.0, 1.0, 0.0],
    [0.0, 0.0, 1.0, 1.0],
    [1.0, 0.0, 1.0, 1.0],
    [0.0, 1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0, 1.0],
];

fn cell(case: usize) -> Grid {
    Grid::from_vec(2, 2, CASES[case].to_vec())
}

fn lines(case: usize) -> Vec<LineString<f64>> {
    contour_lines(&cell(case), &[0.5]).remove(0)
}

fn polygons(case: usize) -> Vec<Polygon<f64>> {
    contour_polygons(&cell(case), &[0.5]).remove(0)
}

fn line(wkt: &str) -> LineString<f64> {
    LineString::try_from_wkt_str(wkt).expect("valid wkt")
}

fn polygon(wkt: &str) -> Polygon<f64> {
    Polygon::try_from_wkt_str(wkt).expect("valid wkt")
}

/// Asserts that every expected geometry has a topological equal among the actual ones.
#[track_caller]
fn assert_same<G>(expected: &[G], actual: &[G])
where
    G: Relate<f64> + std::fmt::Debug,
{
    assert_eq!(
        expected.len(),
        actual.len(),
        "expected {expected:?}, got {actual:?}"
    );
    for e in expected {
        assert!(
            actual.iter().any(|a| e.relate(a).is_equal_topo()),
            "expected {e:?} among {actual:?}"
        );
    }
}

#[test]
fn lines_of_every_case() {
    assert!(lines(0).is_empty());
    assert_same(&[line("LINESTRING (0 0.5, 0.5 0)")], &lines(1));
    assert_same(&[line("LINESTRING (0.5 0, 1 0.5)")], &lines(2));
    assert_same(&[line("LINESTRING (0 0.5, 1 0.5)")], &lines(3));
    assert_same(&[line("LINESTRING (1 0.5, 0.5 1)")], &lines(4));
    assert_same(
        &[
            line("LINESTRING (0 0.5, 0.5 1)"),
            line("LINESTRING (1 0.5, 0.5 0)"),
        ],
        &lines(5),
    );
    assert_same(&[line("LINESTRING (0.5 0, 0.5 1)")], &lines(6));
    assert_same(&[line("LINESTRING (0 0.5, 0.5 1)")], &lines(7));
    assert_same(&[line("LINESTRING (0.5 1, 0 0.5)")], &lines(8));
    assert_same(&[line("LINESTRING (0.5 1, 0.5 0)")], &lines(9));
    assert_same(
        &[
            line("LINESTRING (0.5 0, 0 0.5)"),
            line("LINESTRING (0.5 1, 1 0.5)"),
        ],
        &lines(10),
    );
    assert_same(&[line("LINESTRING (0.5 1, 1 0.5)")], &lines(11));
    assert_same(&[line("LINESTRING (1 0.5, 0 0.5)")], &lines(12));
    assert_same(&[line("LINESTRING (1 0.5, 0.5 0)")], &lines(13));
    assert_same(&[line("LINESTRING (0.5 0, 0 0.5)")], &lines(14));
    assert!(lines(15).is_empty());
}

#[test]
fn polygons_of_every_case() {
    assert!(polygons(0).is_empty());
    assert_same(
        &[polygon("POLYGON ((0.5 0, 0 0, 0 0.5, 0.5 0))")],
        &polygons(1),
    );
    assert_same(
        &[polygon("POLYGON ((1 0.5, 1 0, 0.5 0, 1 0.5))")],
        &polygons(2),
    );
    assert_same(
        &[polygon("POLYGON ((0 0, 0 0.5, 1 0.5, 1 0, 0 0))")],
        &polygons(3),
    );
    assert_same(
        &[polygon("POLYGON ((1 1, 1 0.5, 0.5 1, 1 1))")],
        &polygons(4),
    );
    assert_same(
        &[polygon(
            "POLYGON ((1 1, 1 0.5, 0.5 0, 0 0, 0 0.5, 0.5 1, 1 1))",
        )],
        &polygons(5),
    );
    assert_same(
        &[polygon("POLYGON ((0.5 1, 1 1, 1 0, 0.5 0, 0.5 1))")],
        &polygons(6),
    );
    assert_same(
        &[polygon("POLYGON ((1 1, 1 0, 0 0, 0 0.5, 0.5 1, 1 1))")],
        &polygons(7),
    );
    assert_same(
        &[polygon("POLYGON ((0.5 1, 0 0.5, 0 1, 0.5 1))")],
        &polygons(8),
    );
    assert_same(
        &[polygon("POLYGON ((0.5 1, 0.5 0, 0 0, 0 1, 0.5 1))")],
        &polygons(9),
    );
    assert_same(
        &[polygon(
            "POLYGON ((0.5 1, 1 0.5, 1 0, 0.5 0, 0 0.5, 0 1, 0.5 1))",
        )],
        &polygons(10),
    );
    assert_same(
        &[polygon("POLYGON ((1 0, 0 0, 0 1, 0.5 1, 1 0.5, 1 0))")],
        &polygons(11),
    );
    assert_same(
        &[polygon("POLYGON ((1 0.5, 0 0.5, 0 1, 1 1, 1 0.5))")],
        &polygons(12),
    );
    assert_same(
        &[polygon("POLYGON ((0.5 0, 0 0, 0 1, 1 1, 1 0.5, 0.5 0))")],
        &polygons(13),
    );
    assert_same(
        &[polygon("POLYGON ((0 0.5, 0 1, 1 1, 1 0, 0.5 0, 0 0.5))")],
        &polygons(14),
    );
    assert_same(
        &[polygon("POLYGON ((0 0, 0 1, 1 1, 1 0, 0 0))")],
        &polygons(15),
    );
}

#[test]
fn a_contour_is_closed_along_the_edges_of_the_grid() {
    let grid = Grid::from_vec(3, 3, vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
    let polygons = contour_polygons(&grid, &[0.0]).remove(0);
    assert_same(
        &[polygon(
            "POLYGON ((0 1, 0 2, 1 2, 2 2, 2 1, 2 0, 1 0, 0 0, 0 1))",
        )],
        &polygons,
    );
}

#[test]
fn a_hole_and_an_island_come_out_as_two_polygons() {
    #[rustfmt::skip]
    let grid = Grid::from_vec(5, 5, vec![
        1.0, 1.0, 1.0, 1.0, 1.0,
        1.0, 0.0, 0.0, 0.0, 1.0,
        1.0, 0.0, 1.0, 0.0, 1.0,
        1.0, 0.0, 0.0, 0.0, 1.0,
        1.0, 1.0, 1.0, 1.0, 1.0,
    ]);
    let polygons = contour_polygons(&grid, &[0.5]).remove(0);
    assert_eq!(polygons.len(), 2);

    let lake = &polygons[0];
    assert_eq!(lake.interiors().len(), 1);
    assert!(
        lake.exterior().relate(&line(
            "LINESTRING (0 0, 0 1, 0 2, 0 3, 0 4, 1 4, 2 4, 3 4, 4 4, 4 3, 4 2, 4 1, 4 0, 3 0, 2 0, 1 0, 0 0)"
        )).is_equal_topo()
    );
    assert!(
        lake.interiors()[0].relate(&line(
            "LINESTRING (0.5 1, 1 0.5, 2 0.5, 3 0.5, 3.5 1, 3.5 2, 3.5 3, 3 3.5, 2 3.5, 1 3.5, 0.5 3, 0.5 2, 0.5 1)"
        )).is_equal_topo()
    );

    let island = &polygons[1];
    assert!(island.interiors().is_empty());
    assert!(
        island
            .exterior()
            .relate(&line("LINESTRING (1.5 2, 2 2.5, 2.5 2, 2 1.5, 1.5 2)"))
            .is_equal_topo()
    );
}

#[test]
fn shells_keep_the_high_ground_on_their_right() {
    use geo::Area;
    // With y up, a clockwise ring has a negative signed area.
    let signed_area = |ring: &LineString<f64>| Polygon::new(ring.clone(), vec![]).signed_area();
    let grid = Grid::from_fn(6, 6, |x, y| {
        if (2..4).contains(&x) && (2..4).contains(&y) {
            1.0
        } else {
            0.0
        }
    });
    let polygons = contour_polygons(&grid, &[0.5]).remove(0);
    assert_eq!(polygons.len(), 1);
    assert!(signed_area(polygons[0].exterior()) < 0.0);

    let inverted = grid.map(|v| 1.0 - v);
    let polygons = contour_polygons(&inverted, &[0.5]).remove(0);
    assert_eq!(polygons.len(), 1);
    assert!(signed_area(polygons[0].exterior()) < 0.0);
    assert!(signed_area(&polygons[0].interiors()[0]) > 0.0);
}

#[test]
fn lines_are_left_open_at_the_edges() {
    let ramp = Grid::from_fn(4, 4, |x, _| x as f64);
    let lines = contour_lines(&ramp, &[1.5]).remove(0);
    assert_eq!(lines.len(), 1);
    assert!(!lines[0].is_closed());
    assert_same(&[line("LINESTRING (1.5 3, 1.5 2, 1.5 1, 1.5 0)")], &lines);
}

#[test]
#[allow(
    clippy::unreadable_literal,
    reason = "the grid is quoted as it was reported"
)]
fn grids_that_once_produced_open_rings() {
    #[rustfmt::skip]
    let grid = Grid::from_vec(4, 4, vec![
        133.3801854240864, 121.23325422569911, 153.52819487296264, 167.57377406292332,
        100.937349262252, 96.62896517856514, 132.65708268451803, 147.307915356104,
        98.7659308960914, 104.55934526711907, 141.3071569592299, 151.71211629894563,
        139.87179431281479, 144.5483699607932, 171.74295402684095, 175.7901414451639,
    ]);
    let polygons = contour_polygons(&grid, &[99.0]).remove(0);
    assert!(!polygons.is_empty());
    assert!(polygons.iter().all(|p| p.exterior().is_closed()));

    #[rustfmt::skip]
    let grid = Grid::from_vec(4, 4, vec![
        491.0, 495.0, 502.0, 503.0,
        487.0, 493.0, 500.0, 499.0,
        490.0, 495.0, 500.0, 497.0,
        499.0, 502.0, 505.0, 500.0,
    ]);
    let polygons = contour_polygons(&grid, &[500.0]).remove(0);
    assert!(!polygons.is_empty());
    assert!(polygons.iter().all(|p| p.exterior().is_closed()));
}

#[test]
fn every_level_of_a_hill_closes_and_nests() {
    use geo::Area;
    let hill = Grid::from_fn(32, 32, |x, y| {
        let (dx, dy) = (x as f64 - 15.5, y as f64 - 15.5);
        1000.0 - (dx * dx + dy * dy)
    });
    let mut previous = f64::MAX;
    for level in (600..1000).step_by(50) {
        let polygons = contour_polygons(&hill, &[f64::from(level)]).remove(0);
        assert_eq!(polygons.len(), 1, "level {level}");
        let area = polygons[0].unsigned_area();
        assert!(area < previous, "level {level}: {area} >= {previous}");
        previous = area;

        // Below the height of the sides of the grid, the contour leaves it at each corner
        // and is traced as four open arcs; above, as one closed ring.
        let lines = contour_lines(&hill, &[f64::from(level)]).remove(0);
        if f64::from(level) <= hill[(0, 15)] {
            assert_eq!(lines.len(), 4, "level {level}");
            assert!(lines.iter().all(|line| !line.is_closed()));
        } else {
            assert_eq!(lines.len(), 1, "level {level}");
            assert!(lines[0].is_closed());
        }
    }
}

#[test]
fn many_levels_in_one_sweep_trace_the_same_as_one_at_a_time() {
    let hill = Grid::from_fn(40, 30, |x, y| {
        let (dx, dy) = (x as f64 - 19.5, y as f64 - 14.5);
        let v = 1000.0 - (dx * dx + dy * dy) + 40.0 * ((x as f64) / 3.0).sin();
        // A patch of no data, so that the sweep has to treat it as below every level.
        if (5..8).contains(&x) && (5..8).contains(&y) {
            f64::NAN
        } else {
            v
        }
    });
    // Unsorted, with a duplicate and a level nothing reaches.
    let levels = [900.0, 600.0, 750.0, 5000.0, 600.0, 999.0];
    let lines = contour_lines(&hill, &levels);
    let polygons = contour_polygons(&hill, &levels);
    assert_eq!(lines.len(), levels.len());
    for (i, &level) in levels.iter().enumerate() {
        let alone = contour_lines(&hill, &[level]).remove(0);
        assert_same(&alone, &lines[i]);
        let alone = contour_polygons(&hill, &[level]).remove(0);
        assert_same(&alone, &polygons[i]);
        assert_eq!(alone.is_empty(), level > 1000.0, "level {level}");
    }
}
