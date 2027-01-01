//! `arpentry compile`.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use arpentry_maplibre::map;
use arpentry_maplibre::tilejson::TileJson;
use clap::{Args, ValueEnum};

use crate::document::Document;

#[derive(Debug, Args)]
pub(crate) struct Compile {
    /// The map document.
    map: PathBuf,
    /// What to print.
    output: Output,
    /// Where the style reads its tiles' TileJSON, instead of where the document says; the
    /// sprite and glyphs the document names on its tiles' host move with them. A path
    /// such as `/tiles.json` serves them from the origin the style is read from.
    #[arg(long)]
    tilejson: Option<String>,
}

/// What a map derives, each a document of its own.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Output {
    /// The MapLibre style.
    Style,
    /// The tileset: which collections each source layer reads, at which zooms.
    Tileset,
    /// The TileJSON the source is described by.
    Tilejson,
    /// The generalized levels the map's chains build.
    Chains,
}

impl Compile {
    pub(crate) fn run(self) -> Result<()> {
        let spec = Document::read(&self.map)?.spec;
        let mut out = std::io::stdout().lock();
        match self.output {
            Output::Style => {
                let mut style = map::style(&spec)?;
                if let Some(tilejson) = &self.tilejson {
                    style.relocate(tilejson);
                }
                serde_json::to_writer_pretty(&mut out, &style)?;
            }
            Output::Tileset => serde_json::to_writer_pretty(&mut out, &map::tileset(&spec)?)?,
            Output::Tilejson => {
                serde_json::to_writer_pretty(&mut out, &TileJson::from(&map::tileset(&spec)?))?;
            }
            Output::Chains => serde_json::to_writer_pretty(&mut out, &map::chains(&spec)?)?,
        }
        writeln!(out)?;
        Ok(())
    }
}
