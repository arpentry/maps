//! The Java module carried a Chaikin smoother of its own; `geo` has one with the same
//! contract -- the endpoints of an open line stay put, a ring is cut all the way around --
//! so this crate leans on it. These are the Java module's tests run against it.

use geo::{ChaikinSmoothing, LineString, Polygon};
use wkt::ToWkt;

#[test]
fn an_open_line_keeps_its_ends() {
    let line = LineString::from(vec![(0.0, 0.0), (1.0, 1.0)]);
    assert_eq!(
        line.chaikin_smoothing(2).wkt_string(),
        "LINESTRING(0 0,0.0625 0.0625,0.1875 0.1875,0.375 0.375,0.625 0.625,0.8125 0.8125,0.9375 0.9375,1 1)"
    );
}

#[test]
fn a_ring_is_cut_all_the_way_around() {
    let ring = Polygon::new(
        LineString::from(vec![
            (0.0, 0.0),
            (0.0, 4.0),
            (4.0, 4.0),
            (4.0, 0.0),
            (0.0, 0.0),
        ]),
        vec![],
    );
    assert_eq!(
        ring.chaikin_smoothing(1).wkt_string(),
        "POLYGON((0 1,0 3,1 4,3 4,4 3,4 1,3 0,1 0,0 1))"
    );
}
