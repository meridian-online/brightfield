//! Natural Earth's countries, bundled with the app and copied into a Protocol.
//!
//! The 1:110m countries and a table of the names people write for them ship
//! inside the binary, so a map draws with no network. A Protocol that wants
//! them gets its own copy under `data/boundaries/`, read by two SQL steps, so
//! it still runs wherever the folder goes.

use std::path::Path;

use brightfield_ossie::{DecidedBy, Evidence, Grade, Relationship, RelationshipMeta, Verified};
use brightfield_sql::lower::GeometryKey;
use indexmap::IndexMap;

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
/// not made yet gives no copy; that failure is said on stderr, and callers fall back to
/// [`bundled_backdrop_copy`] (`CountriesBackdrop::Bundled`).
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
            "warning: {}: could not read Protocol countries snapshot (falling back to the bundled backdrop): {e}",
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

/// Whether `dir`'s manifest holds a [`COUNTRIES`] step that reads the bundled
/// countries file ([`add_countries`]).
#[must_use]
pub fn has_bundled_countries(dir: &Path) -> bool {
    let Ok(steps) = existing_steps(dir) else {
        return false;
    };
    steps
        .iter()
        .find(|(name, _)| name == COUNTRIES)
        .is_some_and(|(_, model)| reads_bundled(dir, COUNTRIES, COUNTRIES_FILE, model.as_deref()))
}

/// Whether a generated portable chart spec (such as a four-square suggestion)
/// over `table` in `protocol` may include a `from: countries` backdrop layer.
///
/// - Never allowed when `table` is itself named `countries`.
/// - When `protocol` points to a saved Protocol folder (`arcform.yaml` exists),
///   allowed only when that Protocol already holds the bundled `countries` step
///   ([`has_bundled_countries`], pinned by
///   `backdrop_allowed_gates_saved_protocols_on_bundled_countries`), so saved
///   charts neither name a table the Protocol lacks nor collide with an
///   analyst's own `countries` table.
/// - For standalone / unsaved files (no `arcform.yaml` yet, or `protocol` is
///   `None`), allowed so first-hour previews and drafts render with borders.
#[must_use]
pub fn backdrop_allowed(protocol: Option<&Path>, table: &str) -> bool {
    if table.eq_ignore_ascii_case(COUNTRIES) {
        return false;
    }
    match protocol {
        Some(dir) if dir.join(arc::spec::MANIFEST_FILENAME).is_file() => has_bundled_countries(dir),
        _ => true,
    }
}

/// Resolve the user-owned cache directory for the bundled countries backdrop
/// (`~/Library/Caches/Brightfield/boundaries` on macOS,
/// `$XDG_CACHE_HOME/brightfield/boundaries` or `~/.cache/brightfield/boundaries`
/// on other Unix targets, `%LOCALAPPDATA%\Brightfield\boundaries` on Windows).
fn bundled_backdrop_cache_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(std::env::home_dir)?;
        Some(
            home.join("Library")
                .join("Caches")
                .join("Brightfield")
                .join("boundaries"),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            return Some(
                std::path::PathBuf::from(xdg)
                    .join("brightfield")
                    .join("boundaries"),
            );
        }
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(std::env::home_dir)?;
        Some(home.join(".cache").join("brightfield").join("boundaries"))
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)?;
        Some(base.join("Brightfield").join("boundaries"))
    }
}

/// Projection exported by [`export_bundled_backdrop`], hashed alongside
/// [`COUNTRIES_BYTES`] into the cache filename so schema or cast changes
/// invalidate older cached files automatically.
const BACKDROP_EXPORT_SELECT: &str = "SELECT iso_a3, name, geom::VARCHAR AS geom";

/// Export [`COUNTRIES_BYTES`] with `geom::VARCHAR` via DuckDB inside a private
/// `0700` staging directory under `parent`, and move the finished Parquet to
/// `target`.
fn export_bundled_backdrop(parent: &Path, target: &Path) -> Option<std::path::PathBuf> {
    let staging = tempfile::Builder::new()
        .prefix("brightfield-boundaries-")
        .tempdir_in(parent)
        .ok()?;
    let raw = staging.path().join("raw.parquet");
    let fresh = staging.path().join("export.parquet");
    std::fs::write(&raw, COUNTRIES_BYTES).ok()?;
    let conn = duckdb::Connection::open_in_memory().ok()?;
    let raw_sql = raw.to_string_lossy().replace('\'', "''");
    let fresh_sql = fresh.to_string_lossy().replace('\'', "''");
    if let Err(e) = conn.execute_batch(&format!(
        "COPY ({BACKDROP_EXPORT_SELECT} FROM read_parquet('{raw_sql}')) \
         TO '{fresh_sql}' (FORMAT PARQUET)"
    )) {
        eprintln!("warning: could not prepare bundled countries backdrop: {e}");
        return None;
    }
    if target.is_file() {
        return Some(target.to_path_buf());
    }
    match std::fs::rename(&fresh, target) {
        Ok(()) => Some(target.to_path_buf()),
        Err(_) if target.is_file() => Some(target.to_path_buf()),
        Err(e) => {
            eprintln!(
                "warning: {}: could not place bundled countries backdrop: {e}",
                target.display()
            );
            None
        }
    }
}

type BackdropCacheSlot = Option<(Option<tempfile::TempDir>, std::path::PathBuf)>;

fn bundled_backdrop_copy_in(
    cache_dir: Option<&Path>,
    slot: &std::sync::Mutex<BackdropCacheSlot>,
) -> Option<std::path::PathBuf> {
    use sha2::Digest;

    let mut guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, path)) = guard.as_ref() {
        if path.is_file() {
            return Some(path.clone());
        }
    }

    let mut hasher = sha2::Sha256::new();
    hasher.update(COUNTRIES_BYTES);
    hasher.update(b"\0");
    hasher.update(BACKDROP_EXPORT_SELECT.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let filename = format!("{BACKDROP_COPY}-{}.parquet", &digest[..16]);

    if let Some(cache_dir) = cache_dir {
        if std::fs::create_dir_all(cache_dir).is_ok() {
            let target = cache_dir.join(&filename);
            if target.is_file() {
                *guard = Some((None, target.clone()));
                return Some(target);
            }
            if let Some(path) = export_bundled_backdrop(cache_dir, &target) {
                *guard = Some((None, path.clone()));
                return Some(path);
            }
        }
    }

    let dir = tempfile::Builder::new()
        .prefix("brightfield-boundaries-")
        .tempdir()
        .ok()?;
    let target = dir.path().join(&filename);
    let path = export_bundled_backdrop(dir.path(), &target)?;
    *guard = Some((Some(dir), path.clone()));
    Some(path)
}

/// A Parquet copy of the bundled countries table with `geom` cast to `VARCHAR`,
/// built from the embedded `countries_110m.parquet` bytes without requiring a
/// Protocol folder or `arc` subprocess.
///
/// Stored at a content-addressed path (hashed over `COUNTRIES_BYTES` and
/// `BACKDROP_EXPORT_SELECT`) in the user's cache directory and staged via an
/// unpredictable `tempfile` directory before atomic rename, so repeated calls
/// and launches reuse the same immutable file without leaving per-process
/// directories in `/tmp` (`bundled_backdrop_copy_exports_varchar_geom_offline`).
/// Each call verifies the cached file is still present on disk and re-exports
/// it if a cache cleaner evicted it mid-session. Falls back to a private
/// `tempfile` directory when no user cache directory is writable.
#[must_use]
pub fn bundled_backdrop_copy() -> Option<std::path::PathBuf> {
    static BUNDLED: std::sync::OnceLock<std::sync::Mutex<BackdropCacheSlot>> =
        std::sync::OnceLock::new();
    let lock = BUNDLED.get_or_init(|| std::sync::Mutex::new(None));
    bundled_backdrop_copy_in(bundled_backdrop_cache_dir().as_deref(), lock)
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
        .in_run_order()
        .into_iter()
        .map(|s| (s.name.clone(), s.sql.clone()))
        .collect())
}

/// How a column names its countries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountryForm {
    /// Two-letter ISO codes, such as `FR`.
    Alpha2,
    /// Three-letter ISO codes, such as `FRA`.
    Alpha3,
    /// Names, in any of the spellings [`COUNTRY_NAMES`] holds, such as `France` or `UK`.
    Name,
}

/// The column of [`COUNTRIES`] a join matches on, and the column of a joined table that holds it.
const KEY: &str = "iso_a3";
/// The column of [`COUNTRIES`] holding each country's outline. A joined table does not carry it:
/// a map over the join takes each outline from [`COUNTRIES`] through the key.
const GEOMETRY: &str = "geom";

/// `name` as a SQL identifier, any `"` in it doubled.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The query of the step that joins `column` of `table` to the bundled countries: every column
/// and every row of `table` (`every_row_survives_the_join`), with each row's `iso_a3`, null for a
/// row whose value matched no country. A code [`COUNTRIES`] holds no outline for is no match.
///
/// The outline itself is not carried over. A map over the join groups its rows by the code and
/// takes each outline from [`COUNTRIES`] through the relationship [`add_country_join`] records,
/// so no row holds a copy of its country's shape. [`add_country_join`] records this query as a
/// table, so a brush on the page reads the codes as stored rather than matching the rows again
/// (`geo_key_lowering_is_within_three_times_a_plain_group_by` in the engine's tests).
///
/// Codes match the value upper-cased and trimmed; names match it lower-cased, trimmed and with its
/// accents folded, as [`COUNTRY_NAMES`] folds its spellings. A blank value matches nothing. The
/// table is joined to one row per value it can match, so no row of it is repeated
/// (`every_row_survives_the_join`).
#[must_use]
pub fn country_join_sql(table: &str, column: &str, form: CountryForm) -> String {
    country_join_sql_as(table, column, form, KEY)
}

/// [`country_join_sql`], with the code added under the name `key`, for a table that already has
/// a column named `iso_a3`.
fn country_join_sql_as(table: &str, column: &str, form: CountryForm, key: &str) -> String {
    let added = if key == KEY {
        format!("k.{KEY}")
    } else {
        format!("k.{KEY} AS {}", quoted(key))
    };
    let value = format!("t.{}", quoted(column));
    let (matched, keys) = match form {
        CountryForm::Alpha2 | CountryForm::Alpha3 => {
            let code = if form == CountryForm::Alpha2 {
                "iso_a2"
            } else {
                KEY
            };
            (
                format!("upper(trim({value}))"),
                format!(
                    "SELECT {code} AS match_key, min({KEY}) AS {KEY} \
                     FROM {countries} WHERE {code} IS NOT NULL GROUP BY {code}",
                    countries = quoted(COUNTRIES)
                ),
            )
        }
        CountryForm::Name => (
            format!("strip_accents(lower(trim({value})))"),
            format!(
                "SELECT n.name_key AS match_key, n.{KEY} \
                 FROM (SELECT name_key, min({KEY}) AS {KEY} FROM {names} GROUP BY name_key) AS n \
                 JOIN (SELECT DISTINCT {KEY} FROM {countries}) AS c \
                 ON c.{KEY} = n.{KEY}",
                names = quoted(COUNTRY_NAMES),
                countries = quoted(COUNTRIES)
            ),
        ),
    };
    format!(
        "SELECT t.*, {added} FROM {} AS t LEFT JOIN ({keys}) AS k \
         ON k.match_key = NULLIF({matched}, '')",
        quoted(table)
    )
}

/// The name of the step [`add_country_join`] records for `table`.
pub(crate) fn join_step(table: &str) -> String {
    format!("{table}_{COUNTRIES}")
}

/// What [`add_country_join`] made: the step, and the name of the column it adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountryJoin {
    /// The step, `<table>_countries`.
    pub step: String,
    /// The column holding each row's matched three-letter code: `iso_a3`, unless the table has
    /// a column of that name already.
    pub key: String,
}

/// The statement [`add_country_join`] records for `join`: a table of what
/// [`country_join_sql_as`] states.
fn join_statement(join: &CountryJoin, table: &str, column: &str, form: CountryForm) -> String {
    format!(
        "CREATE OR REPLACE TABLE {} AS\n{}",
        quoted(&join.step),
        country_join_sql_as(table, column, form, &join.key)
    )
}

/// The statement [`add_country_join`] records to join `column` of `table`, a table with no
/// column of its own named `iso_a3`, to the countries: what [`country_join_sql`] states, made the
/// table `<table>_countries`. The step's model file holds it and a newline.
#[must_use]
pub fn country_join_statement(table: &str, column: &str, form: CountryForm) -> String {
    let join = CountryJoin {
        step: join_step(table),
        key: KEY.to_string(),
    };
    join_statement(&join, table, column, form)
}

/// Join `column` of `table`, a table of the Protocol in `dir`, to the bundled countries: add the
/// countries if they are not there ([`add_countries`]), record the step `<table>_countries`, a
/// table of what [`country_join_sql`] states ([`country_join_statement`]), and record in the
/// Protocol's model that the step takes its outlines from [`COUNTRIES`] through the code it adds,
/// so a map over it groups by the code ([`geometry_keys`]).
///
/// The table must have been made, since its columns are read first: a table with a column named
/// `iso_a3` of its own keeps it, and the join adds its column under a free name instead,
/// `iso_a3_matched` or the next free one
/// (`a_column_named_like_the_joins_own_keeps_its_name`).
///
/// A step of that name already in the Protocol is reused when it is the statement this function
/// records, and refused, with nothing written, when it is not
/// (`a_step_of_the_analysts_own_named_like_the_join_is_refused`). The relationship is written
/// once.
///
/// # Errors
///
/// The table's columns cannot be read, such as before the Protocol has run; as
/// [`add_countries`]; a step of the join's name that is not this join; the model file cannot be
/// read or written; or arc refuses the step.
pub fn add_country_join(
    runner: &Runner,
    dir: &Path,
    table: &str,
    column: &str,
    form: CountryForm,
) -> Result<CountryJoin, String> {
    let columns = columns_of(runner, dir, table)?;
    let free = |name: &str| {
        let taken = |n: &str| columns.iter().any(|c| c.eq_ignore_ascii_case(n));
        if !taken(name) {
            return name.to_string();
        }
        let matched = format!("{name}_matched");
        if !taken(&matched) {
            return matched;
        }
        (2..)
            .map(|n| format!("{matched}_{n}"))
            .find(|n| !taken(n))
            .expect("a table has finitely many columns")
    };
    let join = CountryJoin {
        step: join_step(table),
        key: free(KEY),
    };
    let statement = join_statement(&join, table, column, form);
    let steps = existing_steps(dir)?;
    let present = match steps.iter().find(|(name, _)| *name == join.step) {
        None => false,
        Some((_, model)) if records(dir, model.as_deref(), &statement) => true,
        Some(_) => {
            return Err(format!(
                "this Protocol already has a step named {} that is not the join of {table}'s {column} to the countries; rename it, or join another table",
                join.step
            ))
        }
    };
    add_countries(runner, dir)?;
    if !present {
        record_sql(runner, dir, &statement, &join.step)?;
    }
    record_relationship(dir, &join, column)?;
    Ok(join)
}

/// Whether the table `table` of the Protocol in `dir` has been made, so its columns can be read
/// and [`add_country_join`] can join it.
#[must_use]
pub fn table_is_made(runner: &Runner, dir: &Path, table: &str) -> bool {
    columns_of(runner, dir, table).is_ok()
}

/// Whether every value of `column` in the table `table` of the Protocol in `dir` is three
/// characters long once trimmed, over at least one value that is not null or blank: a column of
/// three-letter codes. `false` when the table cannot be read.
#[must_use]
pub fn values_are_three_long(runner: &Runner, dir: &Path, table: &str, column: &str) -> bool {
    let value = format!("trim({})", quoted(column));
    let sql = format!(
        "SELECT count(*) > 0 AND bool_and(length({value}) = 3) FROM {} WHERE {value} <> ''",
        quoted(table)
    );
    let out = crate::run::arc_with_args(runner, dir, &["sql", "query", &sql]);
    if !out.succeeded {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(&out.stdout)
        .ok()
        .and_then(|answer| answer["results"][0]["rows"][0][0].as_bool())
        .unwrap_or(false)
}

/// The columns of the table `table` of the Protocol in `dir`, as its database holds them.
fn columns_of(runner: &Runner, dir: &Path, table: &str) -> Result<Vec<String>, String> {
    let sql = format!(
        "SELECT column_name FROM (DESCRIBE SELECT * FROM {})",
        quoted(table)
    );
    let out = crate::run::arc_with_args(runner, dir, &["sql", "query", &sql]);
    let unread = |why: &str| {
        format!("the columns of {table} could not be read, so it cannot be joined to the countries; run the Protocol first: {why}")
    };
    if !out.succeeded {
        return Err(unread(out.stderr.trim()));
    }
    let answer: serde_json::Value =
        serde_json::from_str(&out.stdout).map_err(|e| unread(&e.to_string()))?;
    let rows = answer["results"][0]["rows"]
        .as_array()
        .ok_or_else(|| unread("arc answered no rows"))?;
    Ok(rows
        .iter()
        .filter_map(|row| row[0].as_str().map(str::to_string))
        .collect())
}

/// Whether the model file `model` of a step holds `statement`, as `arc sql record` writes a
/// statement it does not wrap: the statement and a newline.
fn records(dir: &Path, model: Option<&str>, statement: &str) -> bool {
    model
        .and_then(|m| std::fs::read_to_string(dir.join(m)).ok())
        .is_some_and(|have| have == format!("{statement}\n"))
}

/// The key the extras of a relationship's Meridian metadata name the geometry column of the
/// table of shapes under, the relationship's `to`, which marks the relationship as the one a
/// joined table takes its outlines through.
const GEOMETRY_EXTRA: &str = "geometry";
/// The key the extras name the analyst's own column under, the one the join matched.
const SOURCE_COLUMN_EXTRA: &str = "source_column";

/// Write into the model file of the Protocol in `dir` that the step of `join` takes its outlines
/// from [`COUNTRIES`] through its key column, matched from `column`, unless the model says so
/// already. A Protocol with no model file is given one holding that alone.
fn record_relationship(dir: &Path, join: &CountryJoin, column: &str) -> Result<(), String> {
    let step = join.step.as_str();
    let path = dir.join(crate::discovery::MODEL_FILE);
    let mut model = match std::fs::read_to_string(&path) {
        Ok(text) => {
            brightfield_ossie::read(&text).map_err(|e| format!("{}: {e}", path.display()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => empty_model(dir),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let from_columns = vec![join.key.clone()];
    let key = vec![KEY.to_string()];
    if model.relationships.iter().any(|r| {
        r.from == step
            && r.to == COUNTRIES
            && r.from_columns == from_columns
            && r.to_columns == key
            && r.meta.other.get(GEOMETRY_EXTRA).is_some()
    }) {
        return Ok(());
    }
    let mut name = format!("{step}_{COUNTRIES}");
    let taken = |n: &str| {
        model
            .relationships
            .iter()
            .chain(&model.meta.rejected)
            .any(|r| r.name == n)
    };
    if taken(&name) {
        let base = name.clone();
        let mut n = 2;
        while taken(&format!("{base}_{n}")) {
            n += 1;
        }
        name = format!("{base}_{n}");
    }
    let mut other = serde_json::Map::new();
    other.insert(GEOMETRY_EXTRA.to_string(), GEOMETRY.into());
    other.insert(SOURCE_COLUMN_EXTRA.to_string(), column.into());
    model.relationships.push(Relationship {
        name,
        from: step.to_string(),
        to: COUNTRIES.to_string(),
        from_columns,
        to_columns: key,
        meta: RelationshipMeta {
            grade: Grade::Likely,
            evidence: Evidence {
                value_overlap: 0.0,
                orphans: 0,
                child_rows: 0,
                child_type: None,
                parent_type: None,
                types_agree: false,
                name_similarity: 0.0,
                parent_duplicates: 0,
                other: serde_json::Map::new(),
            },
            cardinality: "N:1".to_string(),
            verified: Verified::Unmeasured,
            decided_by: DecidedBy::Analyst,
            warning: None,
            materialised_step: None,
            join_kind: None,
            prefix: None,
            left_clean_step: None,
            right_clean_step: None,
            key_cleaning: None,
            other,
        },
        extras: Default::default(),
        other_extensions: Vec::new(),
    });
    crate::discovery::write_model_file(dir, &brightfield_ossie::write(&model))?;
    brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
    Ok(())
}

/// A model with nothing in it, named for the Protocol folder `dir`.
fn empty_model(dir: &Path) -> brightfield_ossie::Model {
    brightfield_ossie::Model {
        name: dir.file_name().map_or_else(
            || "protocol".to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
        description: None,
        metrics: Vec::new(),
        extras: Default::default(),
        datasets: Vec::new(),
        relationships: Vec::new(),
        meta: brightfield_ossie::ModelMeta {
            generator: "brightfield".to_string(),
            pass: None,
            typing: None,
            sample_rows: None,
            rejected: Vec::new(),
            skipped_sources: Vec::new(),
            other: serde_json::Map::new(),
        },
        other_extensions: Vec::new(),
    }
}

/// The tables of `model` that take their outlines from another table through a key, each with
/// that key: one for each relationship whose Meridian metadata names a geometry column, as
/// [`add_country_join`] writes it, from the table it joins to the table of shapes.
#[must_use]
pub fn geometry_keys(model: &brightfield_ossie::Model) -> IndexMap<String, GeometryKey> {
    model
        .relationships
        .iter()
        .filter(|r| {
            r.meta
                .other
                .get(GEOMETRY_EXTRA)
                .is_some_and(serde_json::Value::is_string)
        })
        .filter_map(
            |r| match (r.from_columns.as_slice(), r.to_columns.as_slice()) {
                ([key], [shapes_key]) => Some((
                    r.from.clone(),
                    GeometryKey {
                        key: key.clone(),
                        shapes: r.to.clone(),
                        shapes_key: shapes_key.clone(),
                    },
                )),
                _ => None,
            },
        )
        .collect()
}

/// [`geometry_keys`] of the model file in `dir`, or an empty map when it holds no model file. One
/// that does not read gives an empty map too, said on stderr. A map over a country join then has
/// no outlines to draw, since the join holds none of its own, and says so
/// (`a_choropleth_whose_join_lost_its_relationship_says_so`).
#[must_use]
pub fn geometry_keys_in(dir: &Path) -> IndexMap<String, GeometryKey> {
    let path = dir.join(crate::discovery::MODEL_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return IndexMap::new();
    };
    match brightfield_ossie::read(&text) {
        Ok(model) => geometry_keys(&model),
        Err(e) => {
            eprintln!("warning: {}: {e}", path.display());
            IndexMap::new()
        }
    }
}

/// The analyst's own column each table of `model` that takes its outlines through a key was
/// matched from, keyed by that table: the column a click on one of its shapes selects rows by,
/// read from the Meridian metadata of the relationship [`add_country_join`] writes. A table
/// whose relationship names no such column is left out, and a click on its shapes selects
/// nothing.
#[must_use]
pub fn source_columns(model: &brightfield_ossie::Model) -> IndexMap<String, String> {
    let keyed = geometry_keys(model);
    model
        .relationships
        .iter()
        .filter(|r| keyed.contains_key(&r.from))
        .filter_map(|r| {
            let column = r.meta.other.get(SOURCE_COLUMN_EXTRA)?.as_str()?;
            Some((r.from.clone(), column.to_string()))
        })
        .collect()
}

/// [`source_columns`] of the model file in `dir`, or an empty map when there is no model file
/// or it does not read, as [`geometry_keys_in`] reads it.
#[must_use]
pub fn source_columns_in(dir: &Path) -> IndexMap<String, String> {
    std::fs::read_to_string(dir.join(crate::discovery::MODEL_FILE))
        .ok()
        .and_then(|text| brightfield_ossie::read(&text).ok())
        .map(|model| source_columns(&model))
        .unwrap_or_default()
}

/// The Protocol in `dir` as a choice found it: its steps, and the relationships its model holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Before {
    steps: Vec<String>,
    model: Option<Vec<String>>,
}

/// Read the Protocol in `dir` before a choice writes to it, so [`written_since`] can say what
/// the choice wrote.
///
/// # Errors
///
/// The manifest, or a model file that is there, cannot be read.
pub fn before(dir: &Path) -> Result<Before, String> {
    Ok(Before {
        steps: existing_steps(dir)?
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        model: read_model(dir)?
            .map(|model| model.relationships.into_iter().map(|r| r.name).collect()),
    })
}

/// The model file in `dir`, or `None` when the folder holds no model file.
fn read_model(dir: &Path) -> Result<Option<brightfield_ossie::Model>, String> {
    let path = dir.join(crate::discovery::MODEL_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => brightfield_ossie::read(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// What one choice wrote into a Protocol, which [`undo`] takes back whole.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Written {
    /// The steps the choice added, in the order they were recorded.
    pub steps: Vec<String>,
    /// The relationships the choice added to the model, by name.
    pub relationships: Vec<String>,
    /// Whether the choice made the model file, which held nothing before it.
    made_the_model: bool,
}

impl Written {
    /// Whether the choice wrote nothing, as a second choice of what is already there writes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.relationships.is_empty() && !self.made_the_model
    }
}

/// What has been written into the Protocol in `dir` since `before` was read: the steps and the
/// model's relationships added.
///
/// # Errors
///
/// As [`before`].
pub fn written_since(dir: &Path, before: &Before) -> Result<Written, String> {
    let now = self::before(dir)?;
    let had = before.model.clone().unwrap_or_default();
    Ok(Written {
        steps: now
            .steps
            .into_iter()
            .filter(|s| !before.steps.contains(s))
            .collect(),
        relationships: now
            .model
            .iter()
            .flatten()
            .filter(|r| !had.contains(r))
            .cloned()
            .collect(),
        made_the_model: before.model.is_none() && now.model.is_some(),
    })
}

/// **Take back what one choice wrote into the Protocol in `dir`**: each step it added is removed
/// through arc, last first, as a Save removes a step the analyst took back
/// ([`crate::operation::remove_step`]); each relationship it added is taken out of the model,
/// and the model file is removed when the choice made it and nothing else has been written to it
/// since; and when the choice added the countries, the copies of the bundled files it made are
/// deleted. The rest of the model, written by anyone meanwhile, stays as it is.
///
/// # Errors
///
/// arc refuses a removal, the manifest changed under one, or the model file cannot be read or
/// written. What came before the failure is taken back, and what follows is left.
pub fn undo(runner: &Runner, dir: &Path, written: &Written) -> Result<(), String> {
    use crate::operation::{remove_step, StepRemoval, CHANGED_MEANWHILE};
    for step in written.steps.iter().rev() {
        match remove_step(runner, dir, step)? {
            StepRemoval::NotPutBack { .. } => return Err(CHANGED_MEANWHILE.to_string()),
            StepRemoval::Removed {
                left_behind: Some(why),
            } => eprintln!("warning: the removed step's SQL file was left behind: {why}"),
            StepRemoval::Removed { left_behind: None } | StepRemoval::Gone => {}
        }
    }
    if !written.relationships.is_empty() || written.made_the_model {
        if let Some(mut model) = read_model(dir)? {
            model
                .relationships
                .retain(|r| !written.relationships.contains(&r.name));
            let text = brightfield_ossie::write(&model);
            if written.made_the_model && text == brightfield_ossie::write(&empty_model(dir)) {
                let path = dir.join(crate::discovery::MODEL_FILE);
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            } else {
                crate::discovery::write_model_file(dir, &text)?;
            }
            brightfield_protocol::HistoryStore::Arcform.refresh_latest_model(dir);
        }
    }
    let added = |name: &str| written.steps.iter().any(|s| s == name);
    let folder = dir.join("data").join("boundaries");
    for (name, file) in [
        (COUNTRIES, COUNTRIES_FILE),
        (COUNTRY_NAMES, COUNTRY_NAMES_FILE),
    ] {
        if added(name) {
            let _ = std::fs::remove_file(folder.join(file));
        }
    }
    // Only an empty folder goes; one holding anything else is the analyst's.
    let _ = std::fs::remove_dir(&folder);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        backdrop_allowed, bundled_backdrop_copy, has_bundled_countries, statement, COUNTRIES,
        COUNTRIES_FILE,
    };

    #[test]
    fn bundled_backdrop_copy_exports_varchar_geom_offline() {
        let path = bundled_backdrop_copy().expect("bundled countries backdrop writes");
        assert!(
            path.is_file(),
            "backdrop parquet exists at {}",
            path.display()
        );
        assert_eq!(
            bundled_backdrop_copy().as_deref(),
            Some(path.as_path()),
            "repeated calls reuse the same content-addressed copy"
        );
        let conn = duckdb::Connection::open_in_memory().expect("duckdb opens");
        let escaped = path.to_string_lossy().replace('\'', "''");
        let (geom_type, rows): (String, i64) = conn
            .query_row(
                &format!("SELECT typeof(geom), count(*) FROM read_parquet('{escaped}') GROUP BY 1"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("backdrop parquet reads");
        assert_eq!(geom_type, "VARCHAR");
        assert_eq!(rows, 177);

        // Exercise mid-session cache eviction inside a private temp directory
        // so parallel test processes sharing the user cache are never disturbed.
        let private_cache = tempfile::tempdir().expect("private cache dir");
        let slot = std::sync::Mutex::new(None);
        let first = super::bundled_backdrop_copy_in(Some(private_cache.path()), &slot)
            .expect("private bundled backdrop exports");
        assert!(first.is_file());
        std::fs::remove_file(&first).expect("simulate mid-session cache eviction");
        let recreated = super::bundled_backdrop_copy_in(Some(private_cache.path()), &slot)
            .expect("private bundled backdrop re-exports");
        assert_eq!(recreated, first);
        assert!(
            recreated.is_file(),
            "re-exported backdrop parquet exists at {}",
            recreated.display()
        );
    }

    #[test]
    fn backdrop_allowed_gates_saved_protocols_on_bundled_countries() {
        // Standalone / unsaved files allow the backdrop unless the table is
        // literally named `countries`.
        assert!(backdrop_allowed(None, "airports"));
        assert!(!backdrop_allowed(None, "countries"));
        assert!(!backdrop_allowed(None, "Countries"));

        // Unsaved folder (no arcform.yaml yet) allows the backdrop.
        let unsaved = tempfile::tempdir().expect("tempdir");
        assert!(backdrop_allowed(Some(unsaved.path()), "airports"));

        // Saved Protocol with no `countries` step disallows `from: countries`.
        let no_countries = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            no_countries.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("write manifest");
        assert!(!has_bundled_countries(no_countries.path()));
        assert!(!backdrop_allowed(Some(no_countries.path()), "airports"));

        // Saved Protocol with an analyst's own `countries` step disallows it.
        let custom_countries = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(custom_countries.path().join("models")).expect("models dir");
        std::fs::write(
            custom_countries.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: countries\n    sql: models/countries.sql\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("write manifest");
        std::fs::write(
            custom_countries.path().join("models/countries.sql"),
            "CREATE OR REPLACE TABLE \"countries\" AS\nSELECT 'AU' AS code, 26 AS pop\n",
        )
        .expect("write analyst model");
        assert!(!has_bundled_countries(custom_countries.path()));
        assert!(!backdrop_allowed(Some(custom_countries.path()), "airports"));

        // Saved Protocol with the bundled `countries` step allows it.
        let bundled = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(bundled.path().join("models")).expect("models dir");
        std::fs::write(
            bundled.path().join("arcform.yaml"),
            "name: demo\nsteps:\n  - name: countries\n    sql: models/countries.sql\n  - name: airports\n    sql: models/airports.sql\n",
        )
        .expect("write manifest");
        std::fs::write(
            bundled.path().join("models/countries.sql"),
            format!(
                "CREATE OR REPLACE TABLE \"{COUNTRIES}\" AS\n{}\n",
                statement(COUNTRIES, COUNTRIES_FILE)
            ),
        )
        .expect("write bundled model");
        assert!(has_bundled_countries(bundled.path()));
        assert!(backdrop_allowed(Some(bundled.path()), "airports"));
        assert!(!backdrop_allowed(Some(bundled.path()), "countries"));
    }
}
