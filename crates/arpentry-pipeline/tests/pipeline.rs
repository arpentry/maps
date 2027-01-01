//! The pipeline as its users see it: recipes that derive only what is stale, partitions
//! whose tiles meet at their edges, chains built from a document, and tiles that are the
//! same bytes whichever way they were made.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arpentry_collection::{Collection, CollectionWriter, Feature, Value, Zooms};
use arpentry_maplibre::map::MapSpec;
use arpentry_maplibre::vectortile;
use arpentry_pipeline::{
    DeriveError, DeriveOptions, Map, OpenError, Partition, Recipes, TileCoord, chains, derive,
    export, gzip, tile,
};
use geo::{Area, Contains, Geometry, Point, Polygon, polygon};

/// Around Lausanne, in metres.
const ORIGIN: [f64; 2] = [737_000.0, 5_864_000.0];

fn square(x: f64, y: f64, side: f64) -> Geometry<f64> {
    let [x, y] = [ORIGIN[0] + x, ORIGIN[1] + y];
    polygon![(x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)]
        .into()
}

fn write(data: &Path, name: &str, features: &[(u64, Feature)]) -> Collection {
    let mut writer = CollectionWriter::create(&data.join(name)).unwrap();
    for (id, feature) in features {
        writer.add(*id, feature).unwrap();
    }
    writer.finish(None).unwrap()
}

/// A patchwork of fields: forest and meadow squares in a grid, touching or nearly, and a
/// few buildings and a road.
fn areas() -> Vec<(u64, Feature)> {
    let mut features = Vec::new();
    let mut id = 0;
    for i in 0..12 {
        for j in 0..12 {
            let landuse = if (i / 3 + j / 3) % 2 == 0 {
                "forest"
            } else {
                "meadow"
            };
            let feature = Feature::new(square(f64::from(i) * 101.0, f64::from(j) * 101.0, 100.0))
                .with("landuse", Value::from(landuse));
            features.push((id, feature));
            id += 1;
        }
    }
    for k in 0..5 {
        let building = Feature::new(square(20.0 + f64::from(k) * 200.0, 30.0, 12.0))
            .with("building", Value::from("yes"));
        features.push((id, building));
        id += 1;
    }
    features
}

fn names(summary: &[arpentry_pipeline::Built]) -> Vec<&str> {
    summary.iter().map(|built| built.name.as_str()).collect()
}

#[test]
fn a_second_derive_does_nothing() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let mut recipes = Recipes::new();
    recipes.map("landuse", "osm.areas", "1", |f| {
        f.has("landuse").then(|| f.to_owned())
    });

    let first = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert_eq!(names(&first.built), ["landuse"]);
    assert_eq!(first.built[0].features, 144);
    let second = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(second.built.is_empty());
    assert_eq!(second.fresh, ["landuse"]);
    assert!(second.succeeded());
}

fn chain_of_three(version: &'static str) -> Recipes {
    let mut recipes = Recipes::new();
    recipes.map("a", "osm.areas", version, |f| Some(f.to_owned()));
    recipes.map("b", "a", "1", |f| f.has("landuse").then(|| f.to_owned()));
    recipes.map("c", "osm.areas", "1", |f| {
        f.has("building").then(|| f.to_owned())
    });
    recipes
}

#[test]
fn a_new_version_rebuilds_that_recipe_and_what_depends_on_it_and_nothing_else() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    derive(&chain_of_three("1"), data.path(), &DeriveOptions::default()).unwrap();

    let bumped = derive(&chain_of_three("2"), data.path(), &DeriveOptions::default()).unwrap();
    assert_eq!(names(&bumped.built), ["a", "b"]);
    assert_eq!(bumped.fresh, ["c"]);

    let forced = DeriveOptions {
        force: vec!["b".to_owned()],
        ..DeriveOptions::default()
    };
    let forced = derive(&chain_of_three("2"), data.path(), &forced).unwrap();
    assert_eq!(names(&forced.built), ["b"]);

    // A new generation of the import is a new input to everything that reads it.
    write(data.path(), "osm.areas", &areas());
    let reimported = derive(&chain_of_three("2"), data.path(), &DeriveOptions::default()).unwrap();
    let mut built = names(&reimported.built);
    built.sort_unstable();
    assert_eq!(built, ["a", "b", "c"]);
}

#[test]
fn a_target_builds_what_it_is_made_from_and_nothing_else() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let wanted = |targets: &[&str]| DeriveOptions {
        targets: targets.iter().map(|&target| target.to_owned()).collect(),
        ..DeriveOptions::default()
    };

    let summary = derive(&chain_of_three("1"), data.path(), &wanted(&["b"])).unwrap();
    assert_eq!(names(&summary.built), ["a", "b"]);
    assert!(Collection::open(&data.path().join("c")).is_err());

    // What is built is fresh, and what is not wanted is not mentioned, stale as it is.
    let again = derive(
        &chain_of_three("1"),
        data.path(),
        &wanted(&["b", "osm.areas"]),
    )
    .unwrap();
    assert!(again.built.is_empty());
    assert_eq!(again.fresh, ["a", "b"]);

    let unknown = derive(&chain_of_three("1"), data.path(), &wanted(&["d"])).unwrap_err();
    assert!(matches!(unknown, DeriveError::UnknownTarget(name) if name == "d"));
}

#[test]
fn a_failed_recipe_keeps_its_old_collection_and_stops_only_what_depends_on_it() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    derive(&chain_of_three("1"), data.path(), &DeriveOptions::default()).unwrap();
    let before = Collection::open(&data.path().join("a"))
        .unwrap()
        .header()
        .generation
        .clone();

    let mut recipes = Recipes::new();
    recipes.map("a", "osm.areas", "broken", |_| panic!("no good"));
    recipes.map("b", "a", "1", |f| Some(f.to_owned()));
    recipes.map("c", "osm.areas", "2", |f| Some(f.to_owned()));
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(!summary.succeeded());
    assert_eq!(summary.failed[0].0, "a");
    assert!(
        summary.failed[0].1.contains("no good"),
        "{}",
        summary.failed[0].1
    );
    assert_eq!(summary.blocked, ["b"]);
    assert_eq!(names(&summary.built), ["c"]);
    let after = Collection::open(&data.path().join("a"))
        .unwrap()
        .header()
        .generation
        .clone();
    assert_eq!(before, after);
}

/// A recipe whose collection cannot be written stops there, rather than after computing the
/// rest of it: a planet's worth of features for a full disk, say. Here what cannot be written
/// is a collection of geometries, which a feature cannot be.
#[test]
fn a_recipe_stops_computing_once_its_collection_cannot_be_written() {
    const POINTS: u64 = 200_000;
    let data = tempfile::tempdir().unwrap();
    let points: Vec<(u64, Feature)> = (0..POINTS)
        .map(|id| (id, Feature::new(Point::from(ORIGIN).into())))
        .collect();
    write(data.path(), "osm.points", &points);

    let calls = Arc::new(AtomicU64::new(0));
    let unwritable = |calls: &Arc<AtomicU64>| {
        let calls = Arc::clone(calls);
        move || {
            calls.fetch_add(1, Ordering::Relaxed);
            let nested = geo::GeometryCollection::default();
            Some(Feature::new(Geometry::GeometryCollection(nested)))
        }
    };
    let (mapped, joined) = (unwritable(&calls), unwritable(&calls));
    let mut map = Recipes::new();
    map.map("mapped", "osm.points", "1", move |_| mapped());
    let mut join = Recipes::new();
    join.join("joined", "osm.points", &[], 0.0, "1", move |_, _| joined());

    for recipes in [map, join] {
        calls.store(0, Ordering::Relaxed);
        let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
        assert_eq!(summary.failed.len(), 1);
        let calls = calls.load(Ordering::Relaxed);
        assert!(calls < POINTS, "every one of {calls} features was computed");
    }
}

#[test]
fn refuses_a_set_that_cannot_be_built() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let run =
        |recipes: &Recipes| derive(recipes, data.path(), &DeriveOptions::default()).unwrap_err();

    let mut missing = Recipes::new();
    missing.map("x", "nowhere", "1", |f| Some(f.to_owned()));
    assert!(matches!(run(&missing), DeriveError::MissingInput { .. }));

    // What is there and cannot be read was imported, and importing it is not the advice.
    std::fs::create_dir(data.path().join("damaged")).unwrap();
    std::fs::write(data.path().join("damaged/header.json"), "{").unwrap();
    let mut damaged = Recipes::new();
    damaged.map("x", "damaged", "1", |f| Some(f.to_owned()));
    assert!(matches!(run(&damaged), DeriveError::UnreadableInput { .. }));

    let mut cycle = Recipes::new();
    cycle.map("x", "y", "1", |f| Some(f.to_owned()));
    cycle.map("y", "x", "1", |f| Some(f.to_owned()));
    assert!(matches!(run(&cycle), DeriveError::Cycle(names) if names.len() == 2));

    let mut twice = Recipes::new();
    twice.map("x", "osm.areas", "1", |f| Some(f.to_owned()));
    twice.map("x", "osm.areas", "1", |f| Some(f.to_owned()));
    assert!(matches!(run(&twice), DeriveError::Duplicate(_)));

    let mut deep = Recipes::new();
    deep.partition(
        "x",
        &["osm.areas"],
        Partition {
            zoom: 19,
            buffer: 0.0,
        },
        "1",
        |_| Vec::new(),
    );
    assert!(matches!(run(&deep), DeriveError::Deep { .. }));
}

#[test]
fn a_join_looks_around_the_feature_it_was_given() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let mut recipes = Recipes::new();
    recipes.map("landuse", "osm.areas", "1", |f| {
        f.has("landuse").then(|| f.to_owned())
    });
    recipes.join(
        "building",
        "osm.areas",
        &["landuse"],
        0.0,
        "1",
        |f, probes| {
            if !f.has("building") {
                return None;
            }
            let at = arpentry_generalize::label_point(&f.geometry())?;
            let zone = probes
                .query(
                    "landuse",
                    arpentry_collection::Rect::point([at.x(), at.y()]),
                )
                .find(|zone| zone.geometry().contains(&at))
                .and_then(|zone| zone.get("landuse").map(Value::from));
            Some(f.to_owned().with("zoning", zone))
        },
    );
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");
    let buildings = Collection::open(&data.path().join("building")).unwrap();
    assert_eq!(buildings.len(), 5);
    for building in buildings.iter() {
        assert!(building.get("zoning").is_some(), "{building:?}");
    }
}

/// `containing` answers what a join would find by querying the envelopes and asking `geo`,
/// for areas small and large, for points inside, outside, and on the edges that fields
/// share, and for the many features that ask about the same areas one after the other.
#[test]
fn a_join_finds_the_areas_holding_a_point_as_geo_does() {
    let data = tempfile::tempdir().unwrap();
    let mut areas = areas();
    // A star with a thousand points over the whole patchwork, with a hole: large enough
    // to be indexed rather than walked round.
    let [x, y] = [ORIGIN[0] + 606.0, ORIGIN[1] + 606.0];
    let star = |radius: f64, points: u32| -> geo::LineString<f64> {
        (0..points)
            .map(|i| {
                let angle = f64::from(i) * std::f64::consts::TAU / f64::from(points);
                let reach = if i % 2 == 0 { radius } else { radius * 0.8 };
                geo::coord! { x: (x + reach * angle.cos()).round(), y: (y + reach * angle.sin()).round() }
            })
            .collect()
    };
    let large = Polygon::new(star(700.0, 1000), vec![star(200.0, 400)]);
    areas.push((
        1000,
        Feature::new(large.into()).with("region", Value::from("star")),
    ));
    write(data.path(), "osm.areas", &areas);
    // Points every 50.5 m: every other one on the edge of a field, some on a corner.
    let points: Vec<(u64, Feature)> = (0u32..26)
        .flat_map(|i| (0u32..26).map(move |j| (i, j)))
        .map(|(i, j)| {
            let at = Point::new(
                ORIGIN[0] - 10.0 + f64::from(i) * 50.5,
                ORIGIN[1] - 10.0 + f64::from(j) * 50.5,
            );
            (u64::from(i * 26 + j), Feature::new(at.into()))
        })
        .collect();
    write(data.path(), "points", &points);

    let mut recipes = Recipes::new();
    recipes.join("held", "points", &["osm.areas"], 0.0, "1", |f, probes| {
        let Geometry::Point(at) = f.geometry() else {
            return None;
        };
        let ids = |found: &mut dyn Iterator<Item = arpentry_collection::FeatureRef<'_>>| {
            found
                .map(|area| area.id().to_string())
                .collect::<Vec<_>>()
                .join(",")
        };
        let forest = |area: &arpentry_collection::FeatureRef<'_>| {
            area.get("landuse") != Some(arpentry_collection::ValueRef::String("forest"))
        };
        let found = ids(&mut probes.containing("osm.areas", at, forest));
        let expected = ids(&mut probes
            .query(
                "osm.areas",
                arpentry_collection::Rect::point([at.x(), at.y()]),
            )
            .filter(forest)
            .filter(|area| area.geometry().contains(&at)));
        Some(
            f.to_owned()
                .with("found", Value::from(found.as_str()))
                .with("expected", Value::from(expected.as_str())),
        )
    });
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");

    let held = Collection::open(&data.path().join("held")).unwrap();
    assert_eq!(held.len(), 26 * 26);
    let mut in_star = 0;
    for point in held.iter() {
        let found = point.get("found").and_then(|value| value.as_str()).unwrap();
        assert_eq!(
            Some(found),
            point.get("expected").and_then(|value| value.as_str())
        );
        in_star += usize::from(found.split(',').any(|id| id == "1000"));
    }
    assert!(
        in_star > 0 && in_star < 26 * 26,
        "{in_star} points in the star"
    );
}

/// A whole recipe given its inputs where they are stored sees what one given their features
/// does, and its outputs are stored in the order it made them, though none is held.
#[test]
fn a_whole_recipe_reads_its_inputs_where_they_are_stored() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let mut recipes = Recipes::new();
    recipes.whole_stored("copy", &["osm.areas"], "1", |stored| {
        let areas = stored.input("osm.areas");
        // Decided from every feature, then each read again by its identifier.
        let mut ids: Vec<u64> = areas.iter().map(|feature| feature.id()).collect();
        ids.reverse();
        let seen = ids.len().to_string();
        Box::new(ids.into_iter().filter_map(move |id| {
            let feature = areas.get(id)?.to_owned();
            Some(feature.with("seen", Value::from(seen.as_str())))
        }))
    });
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");

    let original = Collection::open(&data.path().join("osm.areas")).unwrap();
    let copy = Collection::open(&data.path().join("copy")).unwrap();
    assert_eq!(copy.len(), original.len());
    let everything = original.len().to_string();
    for feature in copy.iter() {
        assert_eq!(
            feature.get("seen").map(Value::from),
            Some(Value::from(everything.as_str()))
        );
    }
    // Numbered in the order they were made: the first is the last feature read.
    let last = original.iter().last().unwrap();
    assert_eq!(copy.get(0).unwrap().geometry(), last.geometry());
}

/// What a `whole` recipe is for: the function is given every feature, so what it computes
/// cannot depend on where the tile edges fall, and its result is stored as it is.
///
/// Each output is tagged with the number of features the function saw. A partition would
/// stamp a different number on each tile, having seen only that tile's neighbourhood; here
/// every output carries the same one.
#[test]
fn a_whole_recipe_sees_every_feature_and_stores_its_outputs_whole() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let mut recipes = Recipes::new();
    recipes.whole("copy", &["osm.areas"], "1", |mut collected| {
        let features = collected.take("osm.areas");
        let seen = features.len().to_string();
        features
            .into_iter()
            .map(|feature| feature.with("seen", Value::from(seen.as_str())))
            .collect()
    });
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");

    let original = Collection::open(&data.path().join("osm.areas")).unwrap();
    let copy = Collection::open(&data.path().join("copy")).unwrap();
    let everything = original.len().to_string();
    for feature in copy.iter() {
        assert_eq!(
            feature.get("seen").map(Value::from),
            Some(Value::from(everything.as_str())),
            "every output was made by a function that had seen the whole collection"
        );
    }

    assert_eq!(
        copy.len(),
        original.len(),
        "shapes crossing a tile edge are stored whole, not as a piece per tile"
    );
    let total = |collection: &Collection| {
        collection
            .iter()
            .map(|f| f.geometry().unsigned_area())
            .sum::<f64>()
    };
    let (before, after) = (total(&original), total(&copy));
    assert!(
        (before - after).abs() < before * 1e-9,
        "and cover what they did: {after} of {before}"
    );
}

#[test]
fn a_partition_cuts_at_tile_edges_and_keeps_points_once() {
    let data = tempfile::tempdir().unwrap();
    let mut features = areas();
    features.push((
        1000,
        Feature::new(Point::new(ORIGIN[0] + 7.0, ORIGIN[1] + 9.0).into()),
    ));
    write(data.path(), "osm.areas", &features);
    let zoom = 16;
    let mut recipes = Recipes::new();
    recipes.partition(
        "copy",
        &["osm.areas"],
        Partition { zoom, buffer: 8.0 },
        "1",
        |mut batch| batch.take("osm.areas"),
    );
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");

    let copy = Collection::open(&data.path().join("copy")).unwrap();
    let total = |collection: &Collection| {
        collection
            .iter()
            .map(|f| f.geometry().unsigned_area())
            .sum::<f64>()
    };
    let original = Collection::open(&data.path().join("osm.areas")).unwrap();
    assert!(
        (total(&copy) - total(&original)).abs() < 1.0,
        "the pieces add up to the whole"
    );
    assert!(
        copy.len() > original.len(),
        "squares crossing a tile edge are cut in pieces"
    );
    let points = copy.iter().filter(|f| f.geometry_type() == "Point").count();
    assert_eq!(points, 1, "a point belongs to one tile");
    for feature in copy.iter() {
        let owner = TileCoord::from(arpentry_pipeline::TileId::new(feature.id() >> 24).unwrap());
        assert_eq!(owner.z(), zoom);
        let area = tile::area(owner);
        let envelope = feature.envelope();
        let slack = 0.02;
        assert!(envelope.min[0] >= area.min[0] - slack && envelope.max[0] <= area.max[0] + slack);
        assert!(envelope.min[1] >= area.min[1] - slack && envelope.max[1] <= area.max[1] + slack);
    }
}

const DOCUMENT: &str = r#"{
  "name": "test",
  "source": {"minzoom": 0, "maxzoom": 15},
  "layers": [
    {"id": "landuse", "type": "fill", "sourceLayer": "landuse",
     "sourceQueries": [{"minzoom": 10, "from": "landuse"}],
     "generalize": {"by": "landuse", "top": 13, "bottom": 11, "merge_down_to": 12},
     "paint": {"fill-color": ["match", ["get", "landuse"], "forest", "green", "grey"]}},
    {"id": "building", "type": "fill", "sourceLayer": "building", "minzoom": 14,
     "sourceQueries": [{"minzoom": 14, "from": "osm.areas", "filter": ["has", "building"]}]}
  ]
}"#;

fn prepared() -> (tempfile::TempDir, MapSpec) {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let spec = MapSpec::parse(DOCUMENT).unwrap();
    let mut recipes = Recipes::new();
    recipes.map("landuse", "osm.areas", "1", |f| {
        f.has("landuse").then(|| f.to_owned())
    });
    recipes.extend(chains(&spec).unwrap());
    let summary = derive(&recipes, data.path(), &DeriveOptions::default()).unwrap();
    assert!(summary.succeeded(), "{summary}");
    (data, spec)
}

#[test]
fn a_chain_builds_a_level_per_zoom_each_coarser_than_the_one_above() {
    let (data, _) = prepared();
    let mut counts = Vec::new();
    for zoom in 11..=13 {
        let level = Collection::open(&data.path().join(format!("landuse.z{zoom}"))).unwrap();
        assert!(level.iter().all(|f| f.zooms() == Zooms::at(zoom)));
        assert!(level.iter().all(|f| f.get("landuse").is_some()));
        assert!(
            level.iter().all(|f| f.tags().count() == 1),
            "only the value merged by"
        );
        counts.push(level.len());
    }
    let squares = 144;
    assert!(counts[1] < squares, "zoom 12 merges neighbours: {counts:?}");
}

#[test]
fn draws_what_the_document_asks_for_and_nothing_else() {
    let (data, spec) = prepared();
    let map = Map::from_spec(spec, data.path(), data.path()).unwrap();
    let (columns, rows) = tile::span(
        arpentry_collection::Rect::point([ORIGIN[0] + 25.0, ORIGIN[1] + 35.0]),
        14,
        0.0,
    )
    .unwrap();
    let coord = TileCoord::new(14, *columns.start(), *rows.start()).unwrap();
    let bytes = map
        .tiles()
        .tile(coord)
        .unwrap()
        .expect("the tile holds the fields");
    let decoded = vectortile::decode(&bytes).unwrap();
    let layers: Vec<&str> = decoded.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(layers, ["landuse", "building"]);
    for feature in &decoded.layers[1].features {
        assert!(
            feature.tags.is_empty(),
            "the style reads no attribute of a building"
        );
    }
    assert!(
        decoded.layers[0]
            .features
            .iter()
            .all(|f| f.tag("landuse").is_some())
    );
    assert!(
        map.tiles()
            .coverage(14, arpentry_pipeline::tile::world())
            .contains(coord)
    );
    assert!(
        map.tiles()
            .coverage(14, arpentry_pipeline::tile::area(coord))
            .contains(coord)
    );

    let far = TileCoord::new(14, 0, 0).unwrap();
    assert!(
        map.tiles()
            .coverage(14, arpentry_pipeline::tile::area(far))
            .is_empty()
    );
    assert_eq!(map.tiles().tile(far).unwrap(), None);
}

/// The deepest zoom a document draws is the one every deeper zoom is cut from, and a cut
/// magnifies what it finds without adding to it. So the deepest is written on a finer grid
/// than the zooms drawn above it, and how much finer is what decides whether a line held
/// straight at zoom 20 or arrives there in steps. Nothing else observes this: written coarse,
/// every tile still parses, every test still passes, and the map is bumpy where nobody
/// exported.
#[test]
fn the_deepest_zoom_is_written_finer_than_the_zooms_above_it() {
    let (data, spec) = prepared();
    let deepest = spec.source.maxzoom;
    let map = Map::from_spec(spec, data.path(), data.path()).unwrap();

    let extent_at = |zoom: u8| {
        let (columns, rows) = tile::span(
            arpentry_collection::Rect::point([ORIGIN[0] + 25.0, ORIGIN[1] + 35.0]),
            zoom,
            0.0,
        )
        .unwrap();
        let coord = TileCoord::new(zoom, *columns.start(), *rows.start()).unwrap();
        let bytes = map
            .tiles()
            .tile(coord)
            .unwrap()
            .expect("the tile holds the fields");
        let decoded = vectortile::decode(&bytes).unwrap();
        let extents: Vec<u32> = decoded.layers.iter().map(|layer| layer.extent).collect();
        // This document draws every layer from the collections. A document that also names
        // relief would carry the archives' layers alongside, in whatever units those were
        // written in: a tile declares an extent per layer, and the cut magnifies each in
        // its own.
        assert!(
            extents.windows(2).all(|pair| pair[0] == pair[1]),
            "the layers a renderer draws for one tile share its grid: {extents:?}"
        );
        extents[0]
    };

    let above = extent_at(deepest - 1);
    let source = extent_at(deepest);
    assert_eq!(
        above,
        vectortile::EXTENT,
        "a drawn zoom is drawn to be read"
    );
    assert_eq!(
        source,
        vectortile::EXTENT * 64,
        "the deepest zoom carries six more doublings, one for each zoom cut below it"
    );
}

#[test]
fn an_exported_tile_is_the_tile_that_is_served() {
    let (data, spec) = prepared();
    let map = Map::from_spec(spec, data.path(), data.path()).unwrap();
    let path = data.path().join("tiles.pmtiles");
    let mut writer = arpentry_pmtiles::Writer::create(&path).unwrap();
    let summary = export(map.tiles(), 10..=14, None, &mut writer).unwrap();
    writer.finish().unwrap();
    assert!(summary.tiles > 0);

    let reader = arpentry_pmtiles::Reader::open(&path).unwrap();
    let mut compared = 0;
    for zoom in 10..=14 {
        for coord in map
            .tiles()
            .coverage(zoom, arpentry_pipeline::tile::world())
            .iter()
        {
            let served = map
                .tiles()
                .tile(coord)
                .unwrap()
                .map(|tile| gzip(&tile).unwrap());
            assert_eq!(reader.tile(coord).unwrap(), served, "{coord}");
            compared += 1;
        }
    }
    assert!(compared > 0);
}

const WIDENED_DOCUMENT: &str = r#"{
  "name": "widened",
  "source": {"minzoom": 0, "maxzoom": 15},
  "layers": [
    {"id": "shape", "type": "fill", "sourceLayer": "shape",
     "sourceQueries": [{"minzoom": 0, "maxzoom": 15, "from": "osm.areas"}],
     "paint": {"fill-color": "grey"}},
    {"id": "shape_kind", "type": "symbol", "sourceLayer": "shape", "minzoom": 14,
     "layout": {"text-field": ["get", "building"]}}
  ]
}"#;

/// A deepest written tile that falls short of the document's own ceiling still carries
/// what a deeper style layer needs of a query that also draws above it: `shape_kind` reads
/// `building` only from zoom 14, and an export stopping at 10 still finds it in the
/// deepest tile, which is compiled for every zoom it is read for (`map::tileset_to`). A
/// shallower zoom in the same export does not carry it, and every feature is drawn once.
#[test]
fn a_widened_deepest_zoom_carries_what_a_deeper_layer_needs() {
    let data = tempfile::tempdir().unwrap();
    write(data.path(), "osm.areas", &areas());
    let spec = MapSpec::parse(WIDENED_DOCUMENT).unwrap();
    let map = Map::from_spec_to(spec, data.path(), data.path(), 10).unwrap();

    let shape_at = |map: &Map, zoom: u8| {
        let (columns, rows) = tile::span(
            arpentry_collection::Rect::point([ORIGIN[0] + 25.0, ORIGIN[1] + 35.0]),
            zoom,
            0.0,
        )
        .unwrap();
        let coord = TileCoord::new(zoom, *columns.start(), *rows.start()).unwrap();
        let bytes = map
            .tiles()
            .tile(coord)
            .unwrap()
            .expect("the tile holds the shape layer");
        let decoded = vectortile::decode(&bytes).unwrap();
        decoded
            .layers
            .into_iter()
            .find(|layer| layer.name == "shape")
            .expect("the shape source layer")
    };

    let widened = shape_at(&map, 10);
    assert_eq!(
        widened.features.len(),
        areas().len(),
        "every feature once, not once per band of the query that widening merged"
    );
    let tagged = widened
        .features
        .iter()
        .filter(|f| f.tag("building").is_some())
        .count();
    assert_eq!(
        tagged, 5,
        "the widened deepest tile carries what shape_kind needs, though it draws from 14 -- \
         once per building, not doubled by the band widening merged in"
    );

    let shallower = shape_at(&map, 8);
    assert!(
        shallower
            .features
            .iter()
            .all(|f| f.tag("building").is_none()),
        "a zoom below the deepest written one is not widened"
    );

    // Regular mode -- writing through the document's own ceiling, as `from_spec` does -- draws
    // zoom 10 as an ordinary, unwidened zoom: proof this feature changes nothing for it.
    let spec = MapSpec::parse(WIDENED_DOCUMENT).unwrap();
    let regular = Map::from_spec(spec, data.path(), data.path()).unwrap();
    let shape = shape_at(&regular, 10);
    assert!(
        shape.features.iter().all(|f| f.tag("building").is_none()),
        "regular mode never widens: zoom 10 is not the deepest zoom it writes"
    );
}

#[test]
fn refuses_a_document_it_cannot_honour() {
    let (data, _) = prepared();
    let missing =
        MapSpec::parse(&DOCUMENT.replace(r#""from": "osm.areas""#, r#""from": "nowhere""#))
            .unwrap();
    assert!(matches!(
        Map::from_spec(missing, data.path(), data.path()),
        Err(OpenError::Collection { .. })
    ));
    let zoomed = MapSpec::parse(&DOCUMENT.replace(
        r#""filter": ["has", "building"]"#,
        r#""filter": [">", ["zoom"], 3]"#,
    ))
    .unwrap();
    assert!(matches!(
        Map::from_spec(zoomed, data.path(), data.path()),
        Err(OpenError::Filter { .. })
    ));
    let _ = Polygon::<f64>::new(geo::LineString::new(Vec::new()), Vec::new());
}

const RELIEF_DOCUMENT: &str = r##"{
  "name": "relief",
  "source": {"minzoom": 0, "maxzoom": 3},
  "terrain": {"tiles": "terrain.pmtiles"},
  "layers": [
    {"id": "shade", "type": "fill", "sourceLayer": "hillshade",
     "paint": {"fill-color": ["match", ["get", "level"], "1", "#fff", "#000"]}},
    {"id": "contour", "type": "line", "sourceLayer": "contour", "minzoom": 2,
     "paint": {"line-color": "#000"}}
  ]
}"##;

/// A relief archive is traced at every zoom, and a tile carries each of its layers only
/// from the zoom the style first draws it: the contours from 2 here, the shading
/// throughout.
#[test]
fn a_relief_layer_is_carried_from_the_zoom_it_is_drawn() {
    let data = tempfile::tempdir().unwrap();
    let layer = |name: &str| vectortile::Layer {
        name: name.to_owned(),
        extent: vectortile::EXTENT,
        features: vec![vectortile::Feature {
            id: None,
            tags: vec![("level".to_owned(), vectortile::Value::from("1"))],
            geometry: Point::new(10.0, 20.0).into(),
        }],
    };
    let bytes = vectortile::encode(&vectortile::Tile {
        layers: vec![layer("hillshade"), layer("contour")],
    });
    let mut writer = arpentry_pmtiles::Writer::create(data.path().join("terrain.pmtiles")).unwrap();
    writer.set_tile_type(arpentry_pmtiles::TileType::Mvt);
    writer.set_tile_compression(arpentry_pmtiles::Compression::None);
    for zoom in 0..=3 {
        writer
            .add_tile(TileCoord::new(zoom, 0, 0).unwrap(), &bytes)
            .unwrap();
    }
    writer.finish().unwrap();

    let spec = MapSpec::parse(RELIEF_DOCUMENT).unwrap();
    let map = Map::from_spec(spec, data.path(), data.path()).unwrap();
    let names = |zoom: u8| {
        let tile = map
            .tiles()
            .tile(TileCoord::new(zoom, 0, 0).unwrap())
            .unwrap()
            .expect("the shading is drawn at every zoom");
        let tile = vectortile::decode(&tile).unwrap();
        tile.layers.into_iter().map(|l| l.name).collect::<Vec<_>>()
    };
    assert_eq!(names(0), ["hillshade"]);
    assert_eq!(names(1), ["hillshade"]);
    assert_eq!(names(2), ["hillshade", "contour"]);
    assert_eq!(names(3), ["hillshade", "contour"]);
}
