//! Natural Earth's countries, bundled with the app and copied into a Protocol.
//!
//! The 1:110m countries and a table of the names people write for them ship
//! inside the binary, so a map draws with no network. A Protocol that wants
//! them gets its own copy under `data/boundaries/`, read by two SQL steps, so
//! it still runs wherever the folder goes.

use std::path::Path;

use crate::operation::record_sql;
use crate::run::Runner;

/// The step, and its table, holding one row per country with its outline.
pub const COUNTRIES: &str = "countries";
/// The step, and its table, mapping each lower-cased name or alias to a code.
pub const COUNTRY_NAMES: &str = "country_names";

const COUNTRIES_FILE: &str = "countries_110m.parquet";
const COUNTRY_NAMES_FILE: &str = "country_names.parquet";

const COUNTRIES_BYTES: &[u8] = include_bytes!("../assets/boundaries/countries_110m.parquet");
const COUNTRY_NAMES_BYTES: &[u8] = include_bytes!("../assets/boundaries/country_names.parquet");

/// What [`add_countries`] did to the Protocol.
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    /// Both steps were already in the Protocol, and nothing was written.
    AlreadyThere,
    /// The files were copied in and the steps recorded.
    Recorded,
}

/// Copy the bundled countries into `dir/data/boundaries/` and record the steps
/// [`COUNTRIES`] and [`COUNTRY_NAMES`] that read them, unless both are there.
///
/// # Errors
///
/// Why a file could not be written, or arc's refusal of a step.
pub fn add_countries(runner: &Runner, dir: &Path) -> Result<Added, String> {
    let have = existing_steps(dir);
    let missing = |name: &str| !have.iter().any(|h| h == name);
    if !missing(COUNTRIES) && !missing(COUNTRY_NAMES) {
        return Ok(Added::AlreadyThere);
    }
    let folder = dir.join("data").join("boundaries");
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for (file, bytes) in [
        (COUNTRIES_FILE, COUNTRIES_BYTES),
        (COUNTRY_NAMES_FILE, COUNTRY_NAMES_BYTES),
    ] {
        let path = folder.join(file);
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for (name, file) in [
        (COUNTRIES, COUNTRIES_FILE),
        (COUNTRY_NAMES, COUNTRY_NAMES_FILE),
    ] {
        if missing(name) {
            let sql = format!("SELECT * FROM read_parquet('data/boundaries/{file}')");
            record_sql(runner, dir, &sql, name)?;
        }
    }
    Ok(Added::Recorded)
}

/// The names of the steps in `dir`'s manifest; none when it does not read.
fn existing_steps(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("arcform.yaml"))
        .ok()
        .and_then(|text| brightfield_protocol::parse_manifest_str(&text).ok())
        .map(|m| m.steps.into_iter().map(|s| s.name).collect())
        .unwrap_or_default()
}
