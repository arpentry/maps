//! The `arpentry-basemap` command: the pipeline, with the basemap's recipes.

use std::process::ExitCode;

use arpentry_basemap::Flavor;

fn main() -> ExitCode {
    // The flavor is chosen as the theme is, by the environment, which the document reads
    // too: the recipes and the map then agree on it without a command saying it twice.
    let flavor = match std::env::var(Flavor::VARIABLE) {
        Ok(name) => {
            let Some(flavor) = Flavor::named(&name) else {
                eprintln!(
                    "error: {} is {name}, which is no flavor: use openstreetmap or overture",
                    Flavor::VARIABLE
                );
                return ExitCode::FAILURE;
            };
            flavor
        }
        Err(_) => Flavor::default(),
    };
    arpentry_cli::run(&arpentry_basemap::recipes(flavor))
}
