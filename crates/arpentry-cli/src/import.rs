//! `arpentry import`.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use arpentry_import::{
    import_geoparquet, import_geotiff, import_osm, import_overture, import_shapefile, import_text,
};
use clap::Args;

#[derive(Debug, Args)]
pub(crate) struct Import {
    /// The file to read: `.osm.pbf` for OpenStreetMap, `.shp` for a shapefile, whose
    /// companions are found beside it, `.parquet` for GeoParquet, `.tif` or `.tiff` for a
    /// raster, or a directory of them for one cut into files, `.geojsonl`, `.geojsons`,
    /// `.ndjson` or `.jsonl` for GeoJSON features one per line, or `-` for that text on
    /// standard input.
    file: PathBuf,
    /// The data directory the collections are written to.
    data: PathBuf,
    /// The name of the collection a shapefile, a GeoParquet file, a raster or a text file is
    /// read into; by default the file's name, without its extension.
    #[arg(long)]
    name: Option<String>,
    /// For a raster, the value a pixel reaches where the ground is read as an area: a
    /// canopy height map with `--at-least 3` becomes the ground under trees of 3 m and more.
    #[arg(long, value_name = "VALUE")]
    at_least: Option<f64>,
    /// Reads the GeoParquet file, or every one of the directory and of the directories in
    /// it, as a theme Overture Maps publishes, into `overture.points`, `overture.lines` and
    /// `overture.areas`. A file without a `type` column is of the type its directory names,
    /// `type=<type>`, which is how Overture lays a release out.
    #[arg(long, conflicts_with_all = ["name", "at_least"])]
    overture: bool,
}

/// The extensions of a raster.
const RASTER: [&str; 2] = ["tif", "tiff"];

/// The extensions of the text form.
const TEXT: [&str; 4] = ["geojsonl", "geojsons", "ndjson", "jsonl"];

impl Import {
    pub(crate) fn run(self) -> Result<()> {
        let summary = if self.file.as_os_str() == "-" {
            let Some(name) = &self.name else {
                bail!("text read from standard input needs --name, the collection to write");
            };
            import_text(io::stdin().lock(), name, &self.data)?
        } else {
            std::fs::metadata(&self.file)
                .with_context(|| format!("cannot open {}", self.file.display()))?;
            let file_name = self
                .file
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let extension = self
                .file
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or_default();
            let open = || {
                File::open(&self.file)
                    .with_context(|| format!("cannot open {}", self.file.display()))
            };
            // The collection a file of one collection is read into: named by the caller,
            // or after the file.
            let name = || match &self.name {
                Some(name) => name.clone(),
                None => file_name
                    .strip_suffix(&format!(".{extension}"))
                    .unwrap_or(file_name)
                    .to_lowercase(),
            };
            if self.overture {
                let files = self.files(&["parquet"])?;
                if files.is_empty() {
                    bail!("there is no .parquet file in {}", self.file.display());
                }
                import_overture(&files, &self.data)?
            } else if self.file.is_dir() || RASTER.contains(&extension) {
                let Some(level) = self.at_least else {
                    if self.file.is_dir() {
                        bail!(
                            "{} is a directory: add --overture to read Overture Maps' GeoParquet \
                             files, or --at-least and the value areas are traced at to read \
                             rasters",
                            self.file.display()
                        );
                    }
                    bail!("a raster needs --at-least, the value its areas are traced at");
                };
                import_geotiff(&self.files(&RASTER)?, level, &name(), &self.data)?
            } else if extension == "pbf" {
                import_osm(open()?, &self.data)?
            } else if extension == "shp" {
                import_shapefile(
                    arpentry_shapefile::Reader::open(&self.file)?,
                    &name(),
                    &self.data,
                )?
            } else if extension == "parquet" {
                let reader = arpentry_geoparquet::Reader::open(&self.file)?;
                import_geoparquet(reader, &name(), &self.data)?
            } else if TEXT.contains(&extension) {
                import_text(BufReader::new(open()?), &name(), &self.data)?
            } else {
                bail!(
                    "{} is in no format this reads: use .osm.pbf, .shp, .parquet, .tif, or one \
                     of .{} for GeoJSON features one per line",
                    self.file.display(),
                    TEXT.join(", .")
                );
            }
        };
        eprintln!("{summary}");
        Ok(())
    }

    /// The files to read: the file, or every file with one of the extensions in the
    /// directory and in the directories in it, in the order of their paths so that a run
    /// reads them as the last one did.
    ///
    /// There may be none, and what that means is the caller's to say. Overture publishes files
    /// for everywhere, so a directory without one is mistyped or not fetched yet, and is
    /// refused rather than read as an empty world over the last one. A raster covers what its
    /// survey covered: a directory without one is ground where nothing was measured, and reads
    /// as an empty collection, which a map of that ground needs to be there.
    /// `scripts/planet/run.sh` imports its canopy so when none was fetched.
    fn files(&self, extensions: &[&str]) -> Result<Vec<PathBuf>> {
        if !self.file.is_dir() {
            return Ok(vec![self.file.clone()]);
        }
        let mut files = Vec::new();
        let mut directories = vec![self.file.clone()];
        while let Some(directory) = directories.pop() {
            let entries = std::fs::read_dir(&directory)
                .with_context(|| format!("cannot list {}", directory.display()))?;
            for entry in entries {
                let path = entry?.path();
                let extension = path.extension().and_then(|extension| extension.to_str());
                if path.is_dir() {
                    directories.push(path);
                } else if extension.is_some_and(|extension| extensions.contains(&extension)) {
                    files.push(path);
                }
            }
        }
        files.sort();
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use arpentry_collection::Collection;

    use super::*;

    fn import(file: PathBuf, data: PathBuf) -> Import {
        Import {
            file,
            data,
            name: Some("ground".to_owned()),
            at_least: None,
            overture: false,
        }
    }

    /// A directory mistyped, or not fetched into yet, holds no file of Overture's. Importing
    /// none would replace what is there with nothing, and say it went well.
    #[test]
    fn a_directory_holding_nothing_of_overtures_replaces_nothing() {
        let scratch = tempfile::tempdir().unwrap();
        let (empty, data) = (scratch.path().join("empty"), scratch.path().join("data"));
        std::fs::create_dir(&empty).unwrap();
        let text = scratch.path().join("overture.points.geojsonl");
        std::fs::write(
            &text,
            r#"{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[6.6,46.5]}}"#,
        )
        .unwrap();
        let points = Import {
            name: None,
            ..import(text, data.clone())
        };
        points.run().unwrap();

        let overture = Import {
            name: None,
            overture: true,
            ..import(empty.clone(), data.clone())
        };
        let error = overture.run().unwrap_err().to_string();
        assert!(error.contains(&empty.display().to_string()), "{error}");
        let points = Collection::open(&data.join("overture.points")).unwrap();
        assert_eq!(points.len(), 1);
        assert!(!data.join("overture.areas").exists());
    }

    /// What `scripts/planet/run.sh` does where no canopy was fetched: the map draws its canopy
    /// from a collection that has to be there.
    #[test]
    fn a_directory_holding_no_raster_is_an_empty_collection() {
        let scratch = tempfile::tempdir().unwrap();
        let (canopy, data) = (scratch.path().join("canopy"), scratch.path().join("data"));
        std::fs::create_dir(&canopy).unwrap();
        let command = Import {
            name: Some("canopy_height".to_owned()),
            at_least: Some(3.0),
            ..import(canopy, data.clone())
        };
        command.run().unwrap();
        let height = Collection::open(&data.join("canopy_height")).unwrap();
        assert_eq!(height.len(), 0);
    }

    #[test]
    fn a_mistake_is_answered_with_what_to_do() {
        let scratch = tempfile::tempdir().unwrap();
        let refused = |file: PathBuf| {
            let error = import(file, scratch.path().join("data")).run().unwrap_err();
            format!("{error:#}")
        };
        // A directory is of rasters or of Overture's files, and only the caller knows which.
        let directory = refused(scratch.path().to_owned());
        assert!(
            directory.contains("--overture") && directory.contains("--at-least"),
            "{directory}"
        );
        // A path with nothing at it is not a format.
        let missing = refused(scratch.path().join("nowhere"));
        assert!(missing.contains("No such file"), "{missing}");
    }
}
