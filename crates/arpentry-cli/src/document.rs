//! The map document the derive, serve, export and compile commands read.
//!
//! A document is JSON, or the JavaScript module that exports it: a path ending in `.js` is
//! evaluated, with the process environment as its global `env`, and the JSON its default
//! export turns into is the document. This is how Apache Baremaps reads a map, and it lets
//! a map be written as one module per layer rather than as one file of generated JSON.

use std::path::{Path, PathBuf};
use std::{fs, io};

use anyhow::{Context, Result};
use arpentry_collection::CollectionError;
use arpentry_maplibre::map::MapSpec;
use arpentry_pipeline::{Map, OpenError};

/// A map document, read.
#[derive(Debug)]
pub(crate) struct Document {
    /// The path it was read from, which relief archives are found relative to.
    path: PathBuf,
    pub(crate) spec: MapSpec,
    /// Every file the document was read from: the document itself, or each module the
    /// entry imported. A change to any of them is a change to the document.
    pub(crate) sources: Vec<PathBuf>,
}

impl Document {
    /// Reads the document at `path`, evaluating it when it is a module.
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let not_a_document = || format!("{} is not a map document", path.display());
        let (json, sources) = if path.extension().is_some_and(|extension| extension == "js") {
            let evaluation = arpentry_script::evaluate(path, std::env::vars())
                .with_context(|| format!("cannot evaluate {}", path.display()))?;
            (evaluation.json, evaluation.sources)
        } else {
            let json = fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            (json, vec![path.to_owned()])
        };
        let spec = MapSpec::parse(&json).with_context(not_a_document)?;
        Ok(Self {
            path: path.to_owned(),
            spec,
            sources,
        })
    }

    /// The directory the document is in, which the paths it names are relative to.
    pub(crate) fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// Opens the map over a data directory, writing tiles through `last`, or through the
    /// document's own maxzoom when `None`: see [`arpentry_pipeline::Map::from_spec_to`].
    pub(crate) fn open(self, data: &Path, last: Option<u8>) -> Result<Map> {
        let base = self.dir().to_owned();
        let last = last.unwrap_or(self.spec.source.maxzoom);
        let map = self.path.display();
        Map::from_spec_to(self.spec, &base, data, last).map_err(|error| {
            let context = match &error {
                OpenError::Collection {
                    error: CollectionError::NotFound(_),
                    ..
                } => format!(
                    "{map} is not built in {}: run `derive` first",
                    data.display()
                ),
                OpenError::Archive {
                    block,
                    error: arpentry_pmtiles::Error::Io(cause),
                    ..
                } if cause.kind() == io::ErrorKind::NotFound => format!(
                    "{map} draws a {block} that is not there: trace it with `arpentry-relief`, or \
                     take `{block}` out of the map"
                ),
                _ => format!("cannot open {map}"),
            };
            anyhow::Error::new(error).context(context)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENT: &str = r#"{
        "source": {"tiles": ["http://localhost/{z}/{x}/{y}.mvt"], "minzoom": 0, "maxzoom": 14},
        "layers": [{"id": "background", "type": "background"}]
    }"#;

    #[test]
    fn a_module_reads_as_the_json_it_exports() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("map.json"), DOCUMENT).unwrap();
        fs::write(
            dir.path().join("map.js"),
            format!("import layers from './layers.js';\nexport default {{...{DOCUMENT}, layers}};"),
        )
        .unwrap();
        fs::write(
            dir.path().join("layers.js"),
            r#"export default [{"id": "background", "type": "background"}];"#,
        )
        .unwrap();

        let json = Document::read(&dir.path().join("map.json")).unwrap();
        let module = Document::read(&dir.path().join("map.js")).unwrap();
        assert_eq!(json.spec, module.spec);
        assert_eq!(json.sources, [dir.path().join("map.json")]);
        assert_eq!(module.sources.len(), 2, "the entry and what it imports");
    }

    /// The commonest mistake of a first map: serving it before deriving it.
    #[test]
    fn a_map_whose_data_is_missing_says_how_to_make_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map.json");
        let water = r#"{"id": "water", "type": "fill", "sourceLayer": "water",
            "sourceQueries": [{"minzoom": 0, "maxzoom": 14, "from": "osm.areas"}]}"#;
        fs::write(
            &path,
            DOCUMENT.replace(r#"{"id": "background", "type": "background"}"#, water),
        )
        .unwrap();
        let document = Document::read(&path).unwrap();
        let error = document.open(&dir.path().join("data"), None).unwrap_err();
        let error = crate::explain(&error);
        assert!(error.contains("`derive`"), "{error}");
        assert_eq!(
            error.matches("there is no collection").count(),
            1,
            "{error}"
        );
    }
}
