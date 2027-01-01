//! The `places` collection read back as the entries an archive is built from.
//!
//! The other half of the contract in [`recipes`](crate::recipes()): these read exactly the
//! tags those write, which is why the two live in one crate.

use arpentry_collection::{Collection, FeatureRef, ValueRef};
use arpentry_search::Entry;

use crate::{FEATURE, KIND, LOCALITY, PROMINENCE};

/// Every entry the collection holds.
///
/// A feature that carries no name is skipped rather than refused: the collection is built
/// by recipes that should not produce one, and an archive missing an entry is a better
/// answer than a build that stops on the one feature nobody can name.
pub fn entries(collection: &Collection) -> impl Iterator<Item = Entry> + '_ {
    collection.iter().filter_map(|feature| entry(&feature))
}

/// The entry a feature of the collection is, or `None` for one that carries no name.
pub(crate) fn entry(feature: &FeatureRef<'_>) -> Option<Entry> {
    let names = crate::classify::names(feature);
    if names.is_empty() {
        return None;
    }
    // The recipes store a label point. Anything else is a collection built by something
    // else, and its envelope's middle is the best that can be said of it.
    let point = if let geo::Geometry::Point(point) = feature.geometry() {
        [point.x(), point.y()]
    } else {
        let envelope = feature.envelope();
        [
            f64::midpoint(envelope.min[0], envelope.max[0]),
            f64::midpoint(envelope.min[1], envelope.max[1]),
        ]
    };
    Some(Entry {
        names,
        point,
        kind: arpentry_search::Kind::named(text(feature, KIND).unwrap_or("other")),
        prominence: prominence(feature),
        locality: text(feature, LOCALITY).map(str::to_owned),
        feature: match feature.get(FEATURE) {
            Some(ValueRef::Integer(id)) => u64::try_from(id).unwrap_or(0),
            _ => feature.id(),
        },
        details: crate::details::details(feature),
    })
}

fn text<'a>(feature: &FeatureRef<'a>, key: &str) -> Option<&'a str> {
    feature.get(key).and_then(|value| value.as_str())
}

/// How prominent the collection says the entry is, or its zoom range's start where it does
/// not say -- which is the same number, since the recipes set one from the other.
fn prominence(feature: &FeatureRef<'_>) -> u8 {
    match feature.get(PROMINENCE) {
        Some(ValueRef::Integer(prominence)) => u8::try_from(prominence).unwrap_or(u8::MAX),
        _ => feature.zooms().min(),
    }
}

#[cfg(test)]
mod tests {
    use arpentry_collection::{CollectionWriter, Feature, Value};
    use arpentry_search::Kind;
    use geo::point;

    use super::*;

    #[test]
    fn a_stored_candidate_reads_back_as_the_entry_it_was() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut writer =
            CollectionWriter::create(&directory.path().join("places")).expect("a writer");
        let feature = Feature::new(point!(x: 683_000.0, y: 5_808_000.0).into())
            .with("name", Value::from("Genève"))
            .with("name:de", Value::from("Genf"))
            .with(KIND, Value::from("place"))
            .with(PROMINENCE, Value::Integer(6))
            .with(LOCALITY, Value::from("Genève"))
            .with(FEATURE, Value::Integer(4242))
            .with("website", Value::from("https://www.geneve.ch"))
            .with("wikidata", Value::from("Q71"))
            // Neither a name nor a detail, so neither.
            .with("source", Value::from("survey"));
        writer.add(1, &feature).expect("added");
        let collection = writer.finish(None).expect("finished");

        let entries: Vec<Entry> = entries(&collection).collect();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.names, ["Genève", "Genf"]);
        assert_eq!(entry.kind, Kind::Place);
        assert_eq!(entry.prominence, 6);
        assert_eq!(entry.locality.as_deref(), Some("Genève"));
        assert_eq!(entry.feature, 4242);
        assert_eq!(
            entry.details.website.as_deref(),
            Some("https://www.geneve.ch")
        );
        assert_eq!(entry.details.identifiers.wikidata, Some(71));
        assert!((entry.point[0] - 683_000.0).abs() < 0.1);
    }

    #[test]
    fn a_feature_with_no_name_is_left_out() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut writer =
            CollectionWriter::create(&directory.path().join("places")).expect("a writer");
        writer
            .add(
                1,
                &Feature::new(point!(x: 0.0, y: 0.0).into()).with(KIND, Value::from("other")),
            )
            .expect("added");
        let collection = writer.finish(None).expect("finished");
        assert_eq!(entries(&collection).count(), 0);
    }
}
