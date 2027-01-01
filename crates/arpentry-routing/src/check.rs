//! Checking a hierarchy and an archive against Dijkstra's algorithm on the graph.

use arpentry_io::AsyncReadAt;

use crate::dijkstra;
use crate::graph::Direction;
use crate::hierarchy::Customized;
use crate::point::Point;
use crate::router::{Reads, Router};
use crate::search::{Seed, search};
use crate::{Error, Result};

/// How many answers were compared, and the ones that disagreed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub compared: usize,
    pub disagreements: Vec<String>,
}

/// Compares, for `count` pseudo-random pairs each:
///
/// - the hierarchy in memory with Dijkstra, between two vertices of one network of the
///   profile ([`crate::Graph::network`]);
/// - the archive `router` reads with Dijkstra, between two points near such vertices,
///   Dijkstra starting and ending where the archive snapped them, so that both answer the
///   same question.
///
/// The pairs are of one network so that there is a route to compare: between two
/// networks there is none, which Dijkstra says only once it has walked the whole of one.
///
/// An archive of another profile than `customized`'s is one disagreement, and nothing
/// more is compared.
///
/// # Panics
///
/// If the graph holds 2^32 vertices or more.
pub async fn check<R: AsyncReadAt>(
    customized: &Customized<'_>,
    router: &Router<R>,
    count: usize,
    seed: u64,
) -> Result<Checked> {
    let profile = customized.profile();
    if router.profile() != profile {
        return Ok(Checked {
            compared: 0,
            disagreements: vec![format!(
                "the archive is for {}, the hierarchy for {profile}",
                router.profile()
            )],
        });
    }
    let (graph, order) = (customized.contracted.graph(), customized.contracted.order());
    let adjacency = graph.adjacency(profile, Direction::Forward);
    let networked: Vec<u32> = (0..u32::try_from(graph.vertices())
        .expect("fewer than 2^32 vertices"))
        .filter(|&vertex| graph.network(vertex, profile).is_some())
        .collect();
    if networked.is_empty() {
        return Ok(Checked::default());
    }
    let mut state = seed;
    // A vertex, then another of its network: the first of some tries to fall on it, or
    // the vertex itself where the network is too small a share of the graph to be found.
    let mut pair = || {
        let mut pick = || networked[next(&mut state) as usize % networked.len()];
        let s = pick();
        let same = |&t: &u32| graph.network(t, profile) == graph.network(s, profile);
        let t = (0..TRIES).map(|_| pick()).find(same).unwrap_or(s);
        (s, t)
    };
    let mut checked = Checked::default();

    for _ in 0..count {
        let (s, t) = pair();
        let expected = dijkstra::shortest(&adjacency, graph.vertices(), &[(s, 0)], &[(t, 0)]);
        let seed = |vertex: u32| {
            [Seed {
                vertex: order.rank[vertex as usize],
                weight: 0,
            }]
        };
        let found = search(customized, &seed(s), &seed(t))
            .map_err(|_| Error::Format("the hierarchy lacks a record".into()))?
            .map(|found| found.weight);
        checked.compared += 1;
        if found != expected {
            checked.disagreements.push(format!(
                "hierarchy {s} → {t}: {found:?}, Dijkstra {expected:?}"
            ));
        }
    }

    for _ in 0..count {
        // Thirty metres or so off each vertex, so that the points snap onto an edge.
        let jitter = |vertex: u32| {
            let point = graph.point(vertex);
            Point {
                lon: point.lon + 3_000,
                lat: point.lat + 2_000,
            }
        };
        let (s, t) = pair();
        let (from, to) = (jitter(s), jitter(t));
        let route = router.route(from, &[], to).await?;
        let Some([a, b]) = router.snap([from, to], &mut Reads::default()).await? else {
            checked.compared += 1;
            if route.is_some() {
                checked
                    .disagreements
                    .push(format!("archive {from:?} → {to:?}: a route but no snap"));
            }
            continue;
        };
        let vertex = |seed: Seed| (order.vertex[seed.vertex as usize], seed.weight);
        let sources: Vec<_> = a.sources().into_iter().map(vertex).collect();
        let targets: Vec<_> = b.targets().into_iter().map(vertex).collect();
        let expected = [
            dijkstra::shortest(&adjacency, graph.vertices(), &sources, &targets),
            a.direct(&b).map(u64::from),
        ]
        .into_iter()
        .flatten()
        .min();
        checked.compared += 1;
        if route.as_ref().map(|route| route.time) != expected {
            checked.disagreements.push(format!(
                "archive {from:?} → {to:?}: {:?}, Dijkstra {expected:?}",
                route.map(|route| route.time)
            ));
        }
    }
    Ok(checked)
}

/// How many vertices are drawn to find one on the network of another: the planet's
/// smallest network is a two-millionth of its graph, and is found in some two million.
const TRIES: u32 = 1 << 26;

/// A small generator of pseudo-random numbers, so that a check repeats exactly.
pub(crate) fn next(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    u32::try_from(*state >> 33).expect("31 bits")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Layout, write};
    use crate::graph::tests::grid;
    use crate::hierarchy::Contracted;
    use crate::profile::Profile;

    #[tokio::test]
    async fn an_archive_answers_as_dijkstra_does() {
        let contracted = Contracted::new(grid(40));
        let directory = tempfile::tempdir().unwrap();
        // Small leaves, small pieces and a small top, so that leaves, several pieces one
        // above the other and the top all take part in a graph of 1,600 vertices.
        let layout = Layout {
            leaf: 64,
            top: 800,
            piece: 800,
            through: 800,
            zoom: 16,
        };
        for profile in Profile::ALL {
            let customized = contracted.customize(profile);
            let path = directory.path().join(format!("{profile}.routing"));
            let summary = write(&customized, layout, &path).unwrap();
            assert!(
                summary.climbs.most_blocks >= 3,
                "some search climbs a leaf and two pieces, one above the other"
            );
            let router = Router::open(std::fs::File::open(&path).unwrap())
                .await
                .unwrap();
            let checked = check(&customized, &router, 100, 3).await.unwrap();
            assert_eq!(checked.compared, 200);
            assert!(
                checked.disagreements.is_empty(),
                "{:?}",
                checked.disagreements
            );
        }
    }

    #[tokio::test]
    async fn a_matrix_answers_as_routes_do() {
        let contracted = Contracted::new(grid(40));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        let layout = Layout {
            leaf: 64,
            top: 800,
            piece: 800,
            through: 800,
            zoom: 16,
        };
        let mut state = 11;
        let vertices = u32::try_from(graph.vertices()).unwrap();
        let mut points: Vec<Point> = (0..12)
            .map(|_| {
                let point = graph.point(next(&mut state) % vertices);
                Point {
                    lon: point.lon + 3_000,
                    lat: point.lat + 2_000,
                }
            })
            .collect();
        // Twice the same point, and one far from every road.
        points.push(points[0]);
        points.push(Point::from_degrees(-60.0, -60.0));
        for profile in Profile::ALL {
            let path = directory.path().join(format!("{profile}.routing"));
            write(&contracted.customize(profile), layout, &path).unwrap();
            let router = Router::open(std::fs::File::open(&path).unwrap())
                .await
                .unwrap();
            let matrix = router.matrix(&points).await.unwrap();
            assert_eq!(matrix.size(), points.len());
            // The same times when the points climb a few at a time, in more rounds, as
            // they do where the pieces above them are too many to keep at once.
            let sparing = Router::open(std::fs::File::open(&path).unwrap())
                .await
                .unwrap()
                .keeping_while_climbing(300);
            let batched = sparing.matrix(&points).await.unwrap();
            assert!(
                batched.reads.rounds > matrix.reads.rounds,
                "{:?}",
                batched.reads
            );
            for from in 0..points.len() {
                for to in 0..points.len() {
                    assert_eq!(batched.time(from, to), matrix.time(from, to));
                }
            }
            assert!(!matrix.snapped[points.len() - 1]);
            for (from, &a) in points.iter().enumerate() {
                for (to, &b) in points.iter().enumerate() {
                    let expected = if from == to && matrix.snapped[from] {
                        Some(0)
                    } else {
                        router
                            .route(a, &[], b)
                            .await
                            .unwrap()
                            .map(|route| route.time)
                    };
                    assert_eq!(
                        matrix.time(from, to).map(u64::from),
                        expected,
                        "{profile} {from} → {to}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn a_route_is_drawn_unbroken_from_the_blocks_paths_pass_through() {
        let contracted = Contracted::new(grid(40));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        // Small enough that a route crosses leaves it never reads whole: all it knows of
        // them is what the through blocks hold.
        let layout = Layout {
            leaf: 64,
            top: 800,
            piece: 800,
            through: 800,
            zoom: 16,
        };
        let path = directory.path().join("car.routing");
        let summary = write(&contracted.customize(Profile::Car), layout, &path).unwrap();
        assert!(summary.through.count > 1);
        assert!(
            summary.through.bytes < summary.leaves.bytes + summary.pieces.bytes,
            "a through block holds a part of the records, not all of them"
        );
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        let mut state = 5;
        let vertices = u32::try_from(graph.vertices()).unwrap();
        for _ in 0..50 {
            let from = graph.point(next(&mut state) % vertices);
            let to = graph.point(next(&mut state) % vertices);
            let route = router.route(from, &[], to).await.unwrap().unwrap();
            // The grid's streets are 100 m long: a longer step is an edge that is not the
            // path's.
            for pair in route.points.windows(2) {
                assert!(pair[0].distance(pair[1]) < 150.0, "{from:?} → {to:?}");
            }
            assert!(route.points[0].distance(from) < 1.0);
            assert!(route.points.last().unwrap().distance(to) < 1.0);
            assert!((route.distance - crate::point::length(&route.points)).abs() < 1.0);
        }
    }

    #[tokio::test]
    async fn a_route_through_stops_is_its_legs_joined() {
        let contracted = Contracted::new(grid(40));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("car.routing");
        write(
            &contracted.customize(Profile::Car),
            Layout::default(),
            &path,
        )
        .unwrap();
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        let off = |vertex: u32| {
            let point = graph.point(vertex);
            Point {
                lon: point.lon + 3_000,
                lat: point.lat + 2_000,
            }
        };
        let (a, b, c) = (off(41), off(820), off(1_558));

        let ab = router.route(a, &[], b).await.unwrap().unwrap();
        let bc = router.route(b, &[], c).await.unwrap().unwrap();
        assert_eq!(ab.legs.len(), 1);
        assert_eq!(ab.legs[0].end, ab.points.len() - 1);

        let abc = router.route(a, &[b], c).await.unwrap().unwrap();
        assert_eq!(abc.time, ab.time + bc.time);
        assert!((abc.distance - (ab.distance + bc.distance)).abs() < 1e-6);
        // The stop between is drawn once, where the first leg ends and the second starts.
        assert_eq!(abc.points.len(), ab.points.len() + bc.points.len() - 1);
        assert_eq!(abc.points[abc.legs[0].end], *ab.points.last().unwrap());
        let legs: Vec<(u64, usize)> = abc.legs.iter().map(|leg| (leg.time, leg.end)).collect();
        assert_eq!(
            legs,
            [
                (ab.time, ab.points.len() - 1),
                (bc.time, abc.points.len() - 1)
            ]
        );

        // A stop far from every road leaves no route, wherever it is.
        let nowhere = Point::from_degrees(-60.0, -60.0);
        assert!(router.route(a, &[nowhere], c).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_area_holds_each_road_through_it_once() {
        let contracted = Contracted::new(grid(40));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        // Small tiles, so that an edge lies in several and must be told apart.
        let layout = Layout {
            zoom: 17,
            ..Layout::default()
        };
        let path = directory.path().join("car.routing");
        let summary = write(&contracted.customize(Profile::Car), layout, &path).unwrap();
        // The grid runs from 7.0 to 7.0507 east, and a page of the tile directory ends at
        // 7.03125: its tiles are named by two pages.
        assert_eq!(summary.pages.count, 2);
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        // The middle of the grid, within one page, and a rectangle across both.
        for bounds in [[7.01, 46.01, 7.03, 46.02], [7.025, 46.005, 7.04, 46.015]] {
            let area = router.area(bounds).await.unwrap();
            // The pages that name the tiles, then the tiles.
            assert_eq!(area.reads.rounds, 2);
            assert!(router.tiles_within(bounds) > 1);
            let through = |edge: u32| {
                graph.shape(edge).windows(2).any(|pair| {
                    let (a, b) = (pair[0], pair[1]);
                    a.lon().max(b.lon()) >= bounds[0]
                        && a.lon().min(b.lon()) <= bounds[2]
                        && a.lat().max(b.lat()) >= bounds[1]
                        && a.lat().min(b.lat()) <= bounds[3]
                })
            };
            let expected: Vec<u32> = (0..u32::try_from(graph.edges().len()).unwrap())
                .filter(|&edge| graph.is_snappable(edge, Profile::Car) && through(edge))
                .collect();
            let found: Vec<u32> = area.edges.iter().map(|edge| edge.edge).collect();
            assert_eq!(found, expected);
            for edge in &area.edges {
                let weights = graph.weights(edge.edge, Profile::Car);
                let open = |weight: u32| (weight != crate::graph::CLOSED).then_some(weight);
                assert_eq!(edge.forward, open(weights.forward));
                assert_eq!(edge.backward, open(weights.backward));
                assert_eq!(edge.class, graph.class(edge.edge));
                assert_eq!(edge.shape, graph.shape(edge.edge));
            }
            router.forget();
        }
        // An area the other way round spans nothing, and one far from every road reads
        // nothing.
        assert_eq!(router.tiles_within([7.03, 46.01, 7.01, 46.02]), 0);
        let nowhere = router.area([-60.1, -60.1, -60.0, -60.0]).await.unwrap();
        assert!(nowhere.edges.is_empty());
        assert_eq!(nowhere.reads, Reads::default());
    }

    #[tokio::test]
    async fn what_an_archive_opens_on_does_not_grow_with_its_tiles() {
        let contracted = Contracted::new(grid(40));
        let customized = contracted.customize(Profile::Car);
        let directory = tempfile::tempdir().unwrap();
        let written = |zoom: u32| {
            let path = directory.path().join(format!("{zoom}.routing"));
            let layout = Layout {
                zoom,
                ..Layout::default()
            };
            (write(&customized, layout, &path).unwrap(), path)
        };
        let ((coarse, _), (fine, path)) = (written(14), written(17));
        assert!(fine.tiles.count > 8 * coarse.tiles.count);
        assert_eq!(fine.pages.count, coarse.pages.count);
        assert_eq!(fine.directory_memory, coarse.directory_memory);
        // Opening reads the header, the directory and the top, and no page or tile.
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        assert_eq!(router.opened().bytes, 64 + fine.directory + fine.top);
        assert_eq!(
            router.areas().await.unwrap().len() as u64,
            fine.tiles.count,
            "every tile is named by some page"
        );
    }

    #[tokio::test]
    async fn a_page_read_for_one_route_serves_the_next() {
        let contracted = Contracted::new(grid(40));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("car.routing");
        let layout = Layout {
            leaf: 64,
            top: 800,
            piece: 800,
            through: 800,
            zoom: 16,
        };
        write(&contracted.customize(Profile::Car), layout, &path).unwrap();
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        // From the west of the grid to its east, across the two pages of its tiles, then
        // between two other corners: the second route finds both pages at hand, and so a
        // round fewer to wait for than when it is asked first.
        let (a, b) = (graph.point(0), graph.point(39));
        let (c, d) = (graph.point(1_560), graph.point(1_599));
        let first = router.route(a, &[], b).await.unwrap().unwrap();
        let after = router.route(c, &[], d).await.unwrap().unwrap();
        // The same route again waits for nothing.
        let again = router.route(a, &[], b).await.unwrap().unwrap();
        assert_eq!(again.reads.rounds, 0);
        assert_eq!(again.points, first.points);
        router.forget();
        let cold = router.route(c, &[], d).await.unwrap().unwrap();
        assert_eq!(cold.points, after.points);
        assert_eq!(cold.reads.hits, 0);
        assert!(after.reads.hits >= 2, "{:?}", after.reads);
        assert!(after.reads.rounds < cold.reads.rounds, "{:?}", after.reads);
    }

    #[tokio::test]
    async fn a_route_is_answered_on_every_island_and_none_between_two() {
        // Islands of 256 and 225 junctions, and an islet of 9, which is no network.
        let contracted = Contracted::new(crate::graph::tests::islands(&[16, 15, 3]));
        let graph = contracted.graph();
        let directory = tempfile::tempdir().unwrap();
        let layout = Layout {
            leaf: 64,
            top: 800,
            piece: 800,
            through: 800,
            zoom: 16,
        };
        for profile in Profile::ALL {
            let customized = contracted.customize(profile);
            let path = directory.path().join(format!("{profile}.routing"));
            write(&customized, layout, &path).unwrap();
            let router = Router::open(std::fs::File::open(&path).unwrap())
                .await
                .unwrap();
            // Routes of one network or the other, as the pairs fall.
            let checked = check(&customized, &router, 60, 7).await.unwrap();
            assert_eq!(checked.compared, 120);
            assert!(
                checked.disagreements.is_empty(),
                "{:?}",
                checked.disagreements
            );
            // Across each island, corner to corner; then from one to the other, and to
            // the islet, whose roads no tile holds.
            let (large, small, islet) = ([0, 255], [256, 480], 485);
            for [a, b] in [large, small] {
                let route = router.route(graph.point(a), &[], graph.point(b)).await;
                let route = route.unwrap().expect("a route across an island");
                assert!(route.points[0].distance(graph.point(a)) < 1.0);
                assert!(route.points.last().unwrap().distance(graph.point(b)) < 1.0);
            }
            let between = |a: u32, b: u32| router.route(graph.point(a), &[], graph.point(b));
            assert!(between(large[0], small[0]).await.unwrap().is_none());
            assert!(between(small[1], large[1]).await.unwrap().is_none());
            assert!(between(large[0], islet).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn an_archive_of_another_profile_is_a_disagreement() {
        let contracted = Contracted::new(grid(10));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("car.routing");
        write(
            &contracted.customize(Profile::Car),
            Layout::default(),
            &path,
        )
        .unwrap();
        let router = Router::open(std::fs::File::open(&path).unwrap())
            .await
            .unwrap();
        let checked = check(&contracted.customize(Profile::Bike), &router, 10, 3)
            .await
            .unwrap();
        assert_eq!(checked.compared, 0);
        assert_eq!(checked.disagreements.len(), 1);
    }
}
