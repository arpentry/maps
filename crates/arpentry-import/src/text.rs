//! Importing the text form.

use std::io::BufRead;
use std::path::Path;

use arpentry_collection::{CollectionWriter, text};

use crate::{ImportError, ImportSummary};

/// Reads GeoJSON features, one per line, into the collection `name` in `data`.
///
/// A feature is stored under its `id` when that is a non-negative integer, and under its
/// position among the features of the file otherwise. Scalar properties become tags;
/// nested ones, and nulls, are dropped and counted. Blank lines are skipped.
///
/// # Errors
///
/// [`ImportError::Text`] for a line that is not a feature, with its number;
/// [`ImportError::Collection`] if the collection cannot be written, which includes two
/// features given the same identifier.
pub fn import_text(
    input: impl BufRead,
    name: &str,
    data: &Path,
) -> Result<ImportSummary, ImportError> {
    let mut writer = CollectionWriter::create(&data.join(name))?;
    let mut summary = ImportSummary::default();
    let mut position = 0u64;
    for (number, line) in input.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let parsed = text::parse(&line).map_err(|error| ImportError::Text {
            line: number + 1,
            error,
        })?;
        summary.skip("properties that are not scalars", parsed.dropped as u64);
        writer.add(parsed.id.unwrap_or(position), &parsed.feature)?;
        position += 1;
    }
    let collection = writer.finish(None)?;
    summary
        .collections
        .push((name.to_owned(), collection.len() as u64));
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_lines_of_geojson() {
        let data = tempfile::tempdir().unwrap();
        let input = concat!(
            r#"{"type":"Feature","id":10,"properties":{"name":"a","tags":{"x":1}},"geometry":{"type":"Point","coordinates":[6.6,46.5]}}"#,
            "\n\n",
            r#"{"type":"Feature","properties":{"name":"b"},"geometry":{"type":"Point","coordinates":[7.4,46.9]}}"#,
            "\n",
        );
        let summary = import_text(input.as_bytes(), "places", data.path()).unwrap();
        assert_eq!(summary.collections, [("places".to_owned(), 2)]);
        assert_eq!(summary.skipped["properties that are not scalars"], 1);
        let places = arpentry_collection::Collection::open(&data.path().join("places")).unwrap();
        assert!(places.get(10).is_some());
        assert!(
            places.get(1).is_some(),
            "the second feature, by its position"
        );
    }

    #[test]
    fn reports_the_line_that_is_not_a_feature() {
        let data = tempfile::tempdir().unwrap();
        let input = "\n{\"type\":\"Feature\"}\n";
        let error = import_text(input.as_bytes(), "broken", data.path()).unwrap_err();
        assert!(
            matches!(error, ImportError::Text { line: 2, .. }),
            "{error}"
        );
        assert!(!data.path().join("broken").exists());
    }
}
