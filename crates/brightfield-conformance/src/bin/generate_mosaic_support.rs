//! Writes `docs/mosaic-support.md`. Run it from the repository's root.

use std::path::Path;
use std::process::ExitCode;

use brightfield_conformance::{mosaic_support, observed_entries};

fn main() -> ExitCode {
    let write = || -> Result<(), String> {
        let schema =
            std::fs::read_to_string("crates/brightfield-spec/vendor/mosaic-schema/v0.36.0.json")
                .map_err(|e| e.to_string())?;
        let mut names: Vec<String> = observed_entries().into_iter().map(|e| e.name).collect();
        names.sort();
        let page = mosaic_support::render(
            &schema,
            &names,
            Path::new("crates/brightfield-conformance/vendor/mosaic-differences"),
            Path::new("crates/brightfield-conformance/vendor/mosaic-output"),
        )?;
        std::fs::write("docs/mosaic-support.md", page).map_err(|e| e.to_string())
    };
    match write() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
