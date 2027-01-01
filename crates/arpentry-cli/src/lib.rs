//! The command line: one command per stage of the pipeline.
//!
//! | Command | Reads | Writes |
//! | --- | --- | --- |
//! | `import <file> <data>` | a file, by its extension, or `-` for the text form | collections |
//! | `cat <data>/<name>` | one collection | GeoJSON features on standard output |
//! | `info <data>/<name>` | one collection | its header |
//! | `derive <map> <data> [<collection>...]` | the recipes and the map's chains | the stale collections, or those the named ones are built from |
//! | `serve <map> <data>` | collections and relief archives | tiles over HTTP |
//! | `export <map> <data> <archive>` | collections and relief archives | one tile archive |
//! | `compile <map> <output>` | the map | its style, tileset, TileJSON or chains on standard output |
//! | `index <data>/places... <archive>` | collections of places, or an archive of them | one gazetteer archive |
//! | `landmarks <dump> <data>` | the Wikidata dump | the `landmarks` collection the index reads |
//! | `route ...` | a PBF file, or routing archives | routing archives, or a route |
//! | `wikidata <data>/places <archive>` | the places, and the Wikidata and Commons dumps | one items archive |
//! | `item <archive> <Q…>` | an items archive | one item as JSON on standard output |
//!
//! A map is a JSON document, or the JavaScript module that exports one (see [`document`]).
//!
//! Each command does one thing and exits, except `serve`. Each prints a one-line summary to
//! standard error and nothing else unless something failed, so that the output of `cat`
//! can be piped.
//!
//! A map that needs recipes of its own is its own program: it builds them and hands them to
//! [`run`], which adds the chains its document declares.
//!
//! ```no_run
//! use arpentry_pipeline::Recipes;
//!
//! fn main() -> std::process::ExitCode {
//!     let mut recipes = Recipes::new();
//!     recipes.map("water", "osm.areas", "1", |f| {
//!         (f.get("natural").and_then(|v| v.as_str()) == Some("water")).then(|| f.to_owned())
//!     });
//!     arpentry_cli::run(&recipes)
//! }
//! ```

// GeoJSON, MapLibre and PMTiles are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod cat;
mod compile;
mod degrees;
mod derive;
mod document;
mod dump;
mod export;
mod import;
mod index;
mod info;
mod landmarks;
mod route;
mod serve;
mod wikidata;

pub use dump::dump;
pub use export::export;

use std::process::ExitCode;

use arpentry_pipeline::Recipes;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "arpentry", version)]
/// Makes a vector tile map out of source data.
///
/// The stages in order: `import` reads files into collections in a data directory, `derive`
/// builds the collections a map draws, and `serve` or `export` renders its tiles.
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Reads a file into collections: an OpenStreetMap PBF file into osm.points, osm.lines
    /// and osm.areas, Overture Maps' files into overture.points, overture.lines and
    /// overture.areas, or a shapefile, a GeoParquet file, a raster or GeoJSON features, one
    /// per line, into one collection.
    Import(import::Import),
    /// Writes a collection as GeoJSON features, one per line, in degrees.
    Cat(cat::Cat),
    /// Prints the header of a collection.
    Info(info::Info),
    /// Builds a gazetteer archive from a places collection, to search the map by name, or
    /// writes one again with other landmarks.
    Index(index::Index),
    /// Reads the landmarks out of the Wikidata dump, for the index to find by name from
    /// anywhere.
    Landmarks(landmarks::Landmarks),
    /// Builds the collections the recipes and the map's chains describe, where they are
    /// stale.
    Derive(derive::Derive),
    /// Serves the tiles of a map, and its style, over HTTP.
    Serve(serve::Serve),
    /// Renders every tile of a map that holds data into a PMTiles archive.
    Export(export::Export),
    /// Prints what a map derives: its style, its tileset, its TileJSON or its chains.
    Compile(compile::Compile),
    /// Builds an items archive: what the places link to on Wikidata, for the card a reader
    /// opens, from the Wikidata and Commons dumps.
    Wikidata(wikidata::Build),
    /// Prints one item of an items archive.
    Item(wikidata::Item),
    /// Builds routing archives from a PBF file, and asks them for routes.
    Route(route::Command),
    /// Prints the version.
    Version,
}

/// Parses the command line, runs the command with these recipes, and reports how it went.
///
/// What the command did is one line on standard error; a failure is the chain of what went
/// wrong, on standard error, and an exit code of 1.
#[must_use]
pub fn run(recipes: &Recipes) -> ExitCode {
    let cli = Cli::parse();
    let outcome = match cli.command {
        Command::Import(command) => command.run(),
        Command::Cat(command) => command.run(),
        Command::Info(command) => command.run(),
        Command::Index(command) => command.run(),
        Command::Landmarks(command) => command.run(),
        Command::Derive(command) => command.run(recipes),
        Command::Serve(command) => command.run(recipes),
        Command::Export(command) => command.run(),
        Command::Compile(command) => command.run(),
        Command::Wikidata(command) => command.run(),
        Command::Item(command) => command.run(),
        Command::Route(command) => command.run(),
        Command::Version => {
            println!("{}", arpentry_pipeline::version());
            Ok(())
        }
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", explain(&error));
            ExitCode::FAILURE
        }
    }
}

/// What went wrong and why, in one line. Many an error ends with the text of its cause and
/// names it as its source too, and is not followed by it a second time.
fn explain(error: &anyhow::Error) -> String {
    let mut text = String::new();
    for cause in error.chain().map(ToString::to_string) {
        if text.is_empty() {
            text = cause;
        } else if !text.ends_with(&cause) {
            text = format!("{text}: {cause}");
        }
    }
    text
}
