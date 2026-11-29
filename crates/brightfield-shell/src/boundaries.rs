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

/// The statement a step records to read `file`. The countries' outlines are
/// cast to text, since the file stores them with a JSON type that nothing
/// downstream reads as such.
fn statement(name: &str, file: &str) -> String {
    let columns = if name == COUNTRIES {
        "* REPLACE (geom::VARCHAR AS geom)"
    } else {
        "*"
    };
    format!("SELECT {columns} FROM read_parquet('data/boundaries/{file}')")
}

/// Copy the bundled countries into `dir/data/boundaries/` and record the steps
/// [`COUNTRIES`] and [`COUNTRY_NAMES`] that read them, unless both are there.
///
/// A step of either name counts as the bundled one only when its model is the
/// statement this function records. One of the analyst's own with that name is
/// left alone and refused, with nothing written.
///
/// # Errors
///
/// The manifest cannot be read, a step of either name is the analyst's own, a
/// file cannot be written, or arc refuses a step.
pub fn add_countries(runner: &Runner, dir: &Path) -> Result<Added, String> {
    let steps = existing_steps(dir)?;
    let parts = [
        (COUNTRIES, COUNTRIES_FILE, COUNTRIES_BYTES),
        (COUNTRY_NAMES, COUNTRY_NAMES_FILE, COUNTRY_NAMES_BYTES),
    ];
    let mut missing = Vec::new();
    for (name, file, _) in parts {
        match steps.iter().find(|(step, _)| step == name) {
            None => missing.push(name),
            Some((_, model)) => {
                if !reads_bundled(dir, name, file, model.as_deref()) {
                    return Err(format!(
                        "this Protocol already has a step named {name} that does not read the bundled countries; rename it, or add the countries to another Protocol"
                    ));
                }
            }
        }
    }
    if missing.is_empty() {
        return Ok(Added::AlreadyThere);
    }
    let folder = dir.join("data").join("boundaries");
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for (_, file, bytes) in parts {
        let path = folder.join(file);
        std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for (name, file, _) in parts {
        if missing.contains(&name) {
            record_sql(runner, dir, &statement(name, file), name)?;
        }
    }
    Ok(Added::Recorded)
}

/// The name of the Parquet copy [`backdrop_copy`] writes, beside the grid's copies of the
/// Protocol's tables. Not a table's name, so it cannot be taken for the copy of one.
const BACKDROP_COPY: &str = "countries.backdrop";

/// The name the copy is first written under, beside [`BACKDROP_COPY`], so a copy a dashboard may
/// still be reading is replaced by a whole new one, when it differs
/// (`the_backdrop_copy_reads_the_bundled_step_and_is_not_rewritten_unchanged`).
const BACKDROP_FRESH: &str = "countries.backdrop.fresh";

/// A Parquet copy of the countries table of the Protocol in `dir`, for a map to draw behind its
/// points, or `None` when its manifest holds no [`COUNTRIES`] step that reads the bundled
/// countries. A step of the analyst's own by that name is theirs, and is not drawn.
///
/// The copy is made afresh and put in place only when its bytes differ from the copy already
/// there, so an open of an unchanged Protocol leaves the file as it was. A table the Protocol has
/// not made yet gives no copy; that failure is said on stderr, and the map then draws with nothing
/// behind it.
#[must_use]
pub fn backdrop_copy(dir: &Path) -> Option<std::path::PathBuf> {
    let steps = existing_steps(dir)
        .map_err(|e| eprintln!("warning: {e}"))
        .ok()?;
    let (_, model) = steps.iter().find(|(name, _)| name == COUNTRIES)?;
    if !reads_bundled(dir, COUNTRIES, COUNTRIES_FILE, model.as_deref()) {
        return None;
    }
    let warn = |e: String| {
        eprintln!(
            "warning: {}: the map draws no countries behind its points: {e}",
            dir.display()
        );
    };
    let fresh = crate::model_inspector::snapshot(
        dir,
        BACKDROP_FRESH,
        &format!("SELECT iso_a3, name, geom FROM \"{COUNTRIES}\""),
    )
    .map_err(warn)
    .ok()?;
    let copy = fresh.with_file_name(format!("{BACKDROP_COPY}.parquet"));
    let same = match (std::fs::read(&fresh), std::fs::read(&copy)) {
        (Ok(new), Ok(old)) => new == old,
        _ => false,
    };
    let placed = if same {
        std::fs::remove_file(&fresh)
    } else {
        std::fs::rename(&fresh, &copy)
    };
    placed
        .map_err(|e| warn(format!("{}: {e}", copy.display())))
        .ok()?;
    Some(copy)
}

/// Whether the step `name`, whose model file is `model`, is the one
/// [`add_countries`] records to read the bundled `file`.
fn reads_bundled(dir: &Path, name: &str, file: &str, model: Option<&str>) -> bool {
    let wanted = format!(
        "CREATE OR REPLACE TABLE \"{name}\" AS\n{}\n",
        statement(name, file)
    );
    model
        .and_then(|m| std::fs::read_to_string(dir.join(m)).ok())
        .is_some_and(|have| have == wanted)
}

/// Each step in `dir`'s manifest with the model file it names, if any.
fn existing_steps(dir: &Path) -> Result<Vec<(String, Option<String>)>, String> {
    let path = dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let manifest = brightfield_protocol::parse_manifest_str(&text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(manifest
        .steps
        .into_iter()
        .map(|s| (s.name, s.sql))
        .collect())
}
