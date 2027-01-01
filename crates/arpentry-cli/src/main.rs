//! The `arpentry` command: the pipeline with no recipes of its own. A map whose document
//! needs only filters, chains and zoom ranges needs nothing more.

use std::process::ExitCode;

fn main() -> ExitCode {
    arpentry_cli::run(&arpentry_pipeline::Recipes::new())
}
