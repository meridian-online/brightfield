//! What each of a Protocol's sources would do on another Mac.
//!
//! Before Share writes a Protocol archive, [`plan`] inspects the places the archive opener checks
//! (the manifest's database, dotenv list, and step SQL paths, `.sql` file literals,
//! `.sources.json`, and `datapackage.json` files, plus fetch operators) and classifies each source
//! into a [`Fate`]: a remote [`Fate::Reference`] travels unchanged, a file inside the folder up to
//! [`SEED_LIMIT`] [`Fate::Travels`], a small file outside the folder (or reached through an
//! absolute path, `..`, or a symlink that leaves the folder) is [`Fate::BringIn`], and any local
//! file larger than [`SEED_LIMIT`] is [`Fate::TooLarge`]. Paths the archive opener would refuse
//! (an outside `step.sql`, an outside `COPY ... TO` or `EXPORT DATABASE`, an outside glob, or a
//! missing local source) surface through [`SharePlan::blocker`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

use arc::spec::{MANIFEST_FILENAME, VERSIONS_FILENAME};
use brightfield_engine::file_pattern::{path_read_by, reader_path};
use brightfield_model::panel_capture::{CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_protocol::HistoryStore;

use crate::discovery::MODEL_FILE;
use crate::own_files::{relative_to, SOURCES_FILE};
use crate::protocol_archive::{
    absolute_local, check_archive, compares, escapes, file_literals, Limits, FILE_FUNCTIONS,
    MAX_CHECKED_TEXT,
};
use crate::protocol_panels::{
    panel_paths, parquet_name, protocol_tables, snapshot_tables, validate_report_chart_rel,
};
use crate::rename::{
    format_json, rewrite_model_text, rewrite_package_json, rewrite_sources_json,
    rewrite_sql_literals,
};

/// Folder inside a Protocol where Share copies brought-in outside source files.
const DATA_DIR: &str = "data";

/// A local file up to and including 10 MB travels with a shared Protocol; a larger one is refused.
pub const SEED_LIMIT: u64 = 10 * 1024 * 1024;

/// The file name of a Frictionless data package.
const PACKAGE_FILE: &str = "datapackage.json";

/// Folder inside an archived Protocol that carries its panels' Parquet results.
pub const RESULTS_DIR: &str = ".results";

/// Folder holding a Protocol's SQL models.
const MODELS_DIR: &str = "models";

/// Folder holding a Protocol's panel specs.
const PANELS_DIR: &str = "panels";

/// Folder holding a Protocol's Frictionless data package definitions.
const PACKAGES_DIR: &str = "packages";

/// The run summary written under `.results/` for pre-Trust bound report previews.
const RUN_SUMMARY_FILE: &str = "run-summary.json";

/// The legacy provenance log filename `arc` used before [`VERSIONS_FILENAME`].
/// `arc` keeps its `OLD_VERSIONS_FILENAME` private, still reads it from folders
/// not yet saved since the rename (and reads both when both exist), so Share
/// carries it alongside [`VERSIONS_FILENAME`].
const OLD_VERSIONS_FILENAME: &str = "arcform-log.txt";

/// The maximum symlink hops followed when resolving a dangling symlink target.
const MAX_SYMLINK_DEPTH: usize = 16;

/// The maximum directories visited while expanding a glob source pattern.
const MAX_GLOB_DIRS: usize = 4096;

/// SQL scalar functions whose arguments may contain `FROM` before a non-file string literal
/// (for example `TRIM(' ' FROM 'abc')` or `SUBSTRING('abc' FROM 'a')`).
const EXPRESSION_FROM_FUNCTIONS: [&str; 8] = [
    "trim",
    "btrim",
    "ltrim",
    "rtrim",
    "substring",
    "extract",
    "overlay",
    "position",
];

/// What happens to one source of a Protocol when it is shared to another Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// A remote location (a URL or remote catalog scheme) reached the same way from any Mac.
    Reference,
    /// A local file inside the Protocol's folder up to [`SEED_LIMIT`] that travels as-is.
    Travels,
    /// A local file up to [`SEED_LIMIT`] outside the folder (or named by an absolute path, `..`,
    /// or a symlink pointing outside) that must be brought into the folder first.
    BringIn,
    /// A local file over [`SEED_LIMIT`] that cannot travel.
    TooLarge,
}

/// One source discovered in a Protocol and its [`Fate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// How the source is shown to the analyst: the URL for a reference, the path relative to the
    /// Protocol folder for an inside file, or the file's name for an outside file.
    pub label: String,
    /// The resolved local path on disk; `None` for a [`Fate::Reference`].
    pub path: Option<PathBuf>,
    /// The source's size in bytes on disk; `None` for a [`Fate::Reference`].
    pub bytes: Option<u64>,
    /// What Share will do with this source.
    pub fate: Fate,
}

/// One credential item declared by the Protocol's manifest: a dotenv file or a logical secret
/// environment-variable name whose value stays in local Keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    /// Inside the Protocol's folder: stays on this Mac and is never written into the archive.
    Stays(String),
    /// Named by an absolute path or pointing outside the folder: the opener would refuse it.
    Refused(String),
    /// Declared secret env-var name in `arcform.yaml`: names travel while values stay in Keychain.
    KeychainDeclared { env_var: String },
}

/// The shareability plan for a Protocol folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharePlan {
    /// The Protocol's name from `arcform.yaml`.
    pub name: String,
    /// Every source the Protocol reads, deduplicated.
    pub sources: Vec<SourceEntry>,
    /// Every dotenv file and declared secret environment variable in `arcform.yaml`.
    pub credentials: Vec<Credential>,
    /// The size in bytes of the panels' tables written as Parquet from the last run's database.
    pub results_bytes: u64,
    /// Additional reasons the archive opener or Share refuses this Protocol (outside `step.sql`,
    /// outside SQL output paths, outside globs, missing local sources, or invalid report/chart
    /// paths).
    refused: Vec<String>,
    /// Lexical relative paths inside the Protocol folder paired with their resolved on-disk
    /// targets for travelling sources, so in-folder symlinks (and case-differing spellings) are
    /// archived under the path the Protocol actually reads.
    travel_paths: Vec<(PathBuf, PathBuf)>,
}

impl SharePlan {
    /// The first reason the Protocol cannot be shared, if any: a file over [`SEED_LIMIT`], a
    /// dotenv file outside the Protocol's folder, or another refused path (an outside `step.sql`,
    /// an outside SQL output path, an outside glob, a missing local source, or an invalid
    /// report/chart path).
    #[must_use]
    pub fn blocker(&self) -> Option<String> {
        if let Some(entry) = self.sources.iter().find(|s| s.fate == Fate::TooLarge) {
            return Some(format!("{} cannot travel.", entry.label));
        }
        if let Some(dotenv) = self.credentials.iter().find_map(|c| match c {
            Credential::Refused(path) => Some(path),
            Credential::Stays(_) | Credential::KeychainDeclared { .. } => None,
        }) {
            return Some(format!("{dotenv} is outside the Protocol's folder."));
        }
        self.refused.first().cloned()
    }

    /// The sources that must be brought into the Protocol's folder before sharing.
    #[must_use]
    pub fn to_bring_in(&self) -> Vec<&SourceEntry> {
        self.sources
            .iter()
            .filter(|s| s.fate == Fate::BringIn)
            .collect()
    }

    /// The total size in bytes of the sources in [`Self::to_bring_in`].
    #[must_use]
    pub fn bring_in_bytes(&self) -> u64 {
        self.sources
            .iter()
            .filter(|s| s.fate == Fate::BringIn)
            .filter_map(|s| s.bytes)
            .fold(0u64, u64::saturating_add)
    }
}

/// Deduplication key for discovered sources.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SourceKey {
    Remote(String),
    Local(PathBuf),
}

/// Accumulator that preserves discovery order while deduplicating sources and refused reasons.
struct PlanBuilder {
    entries: Vec<SourceEntry>,
    indices: HashMap<SourceKey, usize>,
    refused: Vec<String>,
    refused_seen: HashSet<String>,
    travel_paths: Vec<(PathBuf, PathBuf)>,
    travel_seen: HashSet<(PathBuf, PathBuf)>,
}

impl PlanBuilder {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            indices: HashMap::new(),
            refused: Vec::new(),
            refused_seen: HashSet::new(),
            travel_paths: Vec::new(),
            travel_seen: HashSet::new(),
        }
    }

    fn push_remote(&mut self, url: &str) {
        let key = SourceKey::Remote(url.to_string());
        if self.indices.contains_key(&key) {
            return;
        }
        let idx = self.entries.len();
        self.entries.push(SourceEntry {
            label: url.to_string(),
            path: None,
            bytes: None,
            fate: Fate::Reference,
        });
        self.indices.insert(key, idx);
    }

    fn push_local(&mut self, entry: SourceEntry) {
        let Some(path) = entry.path.clone() else {
            return;
        };
        let key = SourceKey::Local(path);
        if let Some(&idx) = self.indices.get(&key) {
            // If any reference to the same file requires bringing it in (for example an absolute
            // path alongside a relative one) or exceeds the limit, keep the stricter fate.
            let existing = &mut self.entries[idx];
            match (existing.fate, entry.fate) {
                (Fate::TooLarge, _) => {}
                (_, Fate::TooLarge) => {
                    existing.fate = Fate::TooLarge;
                    if existing.bytes.is_none() {
                        existing.bytes = entry.bytes;
                    }
                }
                (Fate::Travels, Fate::BringIn) => {
                    existing.fate = Fate::BringIn;
                }
                _ => {}
            }
            return;
        }
        let idx = self.entries.len();
        self.entries.push(entry);
        self.indices.insert(key, idx);
    }

    fn push_refused(&mut self, reason: String) {
        if self.refused_seen.insert(reason.clone()) {
            self.refused.push(reason);
        }
    }

    fn push_travel_path(&mut self, rel: PathBuf, resolved: PathBuf) {
        if self.travel_seen.insert((rel.clone(), resolved.clone())) {
            self.travel_paths.push((rel, resolved));
        }
    }
}

/// Intermediate files and folders written by earlier steps inside the Protocol.
///
/// - `files`: exact produced files (`contains_direct`).
/// - `whole_dirs`: folders whose whole contents are produced by an earlier step (such as
///   `archive_extract` without `members:` or `EXPORT DATABASE`), exempting both direct file reads
///   and globs beneath them (`an_unfiltered_archive_extract_covers_direct_reads_beneath_it`).
/// - `partial_dirs`: folders written partially by an earlier step (such as split
///   `COPY ... TO 'data' (PER_THREAD_OUTPUT)`), exempting the folder itself and globs reading
///   beneath it without hiding unrelated hand-placed seed files read directly from the same folder.
/// - `partitioned_dirs`: folders written by `COPY ... TO 'data' (PARTITION_BY ...)`, which write
///   into `<col>=<val>/` subdirectories and therefore leave sibling seed files directly inside
///   `data/` visible to both direct reads and `data/*.parquet` globs
///   (`a_folder_output_does_not_hide_a_seed_file_beside_it`).
struct Produced {
    files: HashSet<PathBuf>,
    whole_dirs: HashSet<PathBuf>,
    partial_dirs: HashSet<PathBuf>,
    partitioned_dirs: HashSet<PathBuf>,
    /// Glob patterns produced by `for_each` steps (each `{{column}}` replaced with `*`),
    /// stored as `(canonical_prefix, glob_parts)`.
    patterns: Vec<(PathBuf, Vec<String>)>,
}

impl Produced {
    fn new() -> Self {
        Self {
            files: HashSet::new(),
            whole_dirs: HashSet::new(),
            partial_dirs: HashSet::new(),
            partitioned_dirs: HashSet::new(),
            patterns: Vec::new(),
        }
    }

    fn insert_file(&mut self, path: PathBuf) {
        self.files.insert(path);
    }

    fn insert_whole_dir(&mut self, path: PathBuf) {
        self.whole_dirs.insert(path);
    }

    fn insert_partial_dir(&mut self, path: PathBuf) {
        self.partial_dirs.insert(path);
    }

    fn insert_partitioned_dir(&mut self, path: PathBuf) {
        self.partitioned_dirs.insert(path);
    }

    fn insert_pattern(&mut self, prefix: PathBuf, parts: Vec<String>) {
        self.patterns.push((prefix, parts));
    }

    fn matches_pattern(&self, resolved: &Path) -> bool {
        self.patterns.iter().any(|(prefix, pat_parts)| {
            let Ok(rel) = resolved.strip_prefix(prefix) else {
                return false;
            };
            let rel_parts: Vec<String> = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            !rel_parts.is_empty() && glob_parts_match(pat_parts, &rel_parts)
        })
    }

    /// Whether `resolved` is directly produced by an earlier step (exact file, exact partial or
    /// partitioned folder, a `for_each` output pattern, or any path beneath a whole-produced
    /// folder).
    fn contains_direct(&self, resolved: &Path) -> bool {
        self.files.contains(resolved)
            || self.partial_dirs.contains(resolved)
            || self.partitioned_dirs.contains(resolved)
            || self.whole_dirs.iter().any(|dir| resolved.starts_with(dir))
            || self.matches_pattern(resolved)
    }

    /// Whether a file expanded from a glob was written by an earlier step (an exact produced file,
    /// a `for_each` output pattern, a file beneath a whole or split folder, or a file inside a
    /// `key=value` subdirectory of a partitioned folder).
    fn contains_glob_match(&self, resolved: &Path) -> bool {
        self.files.contains(resolved)
            || self
                .whole_dirs
                .iter()
                .chain(self.partial_dirs.iter())
                .any(|dir| resolved.starts_with(dir))
            || self
                .partitioned_dirs
                .iter()
                .any(|dir| is_in_partition_subdir(dir, resolved))
            || self.matches_pattern(resolved)
    }

    /// Whether a produced path could satisfy the glob anchored at `prefix` with segments `parts`:
    /// either `prefix` sits inside a produced directory (`build/parts/**/*.parquet`), a produced
    /// file matches `parts` directly (`data/*.parquet` over `data/trips.parquet`), or a produced
    /// folder matches a strict leading prefix of `parts` (`build/ncen/2026q2` for
    /// `build/ncen/*/REGISTRANT.tsv`; `an_unrelated_produced_file_does_not_silence_an_empty_glob`).
    fn covers_glob(&self, prefix: &Path, parts: &[String]) -> bool {
        if parts.is_empty() {
            return false;
        }
        let file_matches = self.files.iter().any(|path| {
            let Ok(rel) = path.strip_prefix(prefix) else {
                return false;
            };
            let rel_parts: Vec<String> = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            !rel_parts.is_empty() && glob_parts_match(parts, &rel_parts)
        });
        if file_matches {
            return true;
        }
        let dir_matches = |dir: &Path, requires_subdir: bool| {
            if prefix.starts_with(dir) {
                if !requires_subdir || prefix != dir {
                    return true;
                }
                return parts.len() > 1 || parts[0] == "**";
            }
            let Ok(rel) = dir.strip_prefix(prefix) else {
                return false;
            };
            let rel_parts: Vec<String> = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect();
            if rel_parts.is_empty() {
                return !requires_subdir || parts.len() > 1 || parts[0] == "**";
            }
            if !requires_subdir && glob_parts_match(parts, &rel_parts) {
                return true;
            }
            let tail = if rel_parts.len() < parts.len() {
                &parts[rel_parts.len()..]
            } else {
                &[]
            };
            !tail.is_empty()
                && glob_parts_match(&parts[..rel_parts.len()], &rel_parts)
                && (!requires_subdir || tail.len() > 1 || tail[0] == "**")
        };
        if self.patterns.iter().any(|(pat_prefix, pat_parts)| {
            if pat_prefix == prefix {
                glob_parts_match(parts, pat_parts) || glob_parts_match(pat_parts, parts)
            } else if let Ok(rel) = pat_prefix.strip_prefix(prefix) {
                let mut combined: Vec<String> = rel
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                        _ => None,
                    })
                    .collect();
                combined.extend(pat_parts.iter().cloned());
                glob_parts_match(parts, &combined)
            } else if let Ok(rel) = prefix.strip_prefix(pat_prefix) {
                let mut combined: Vec<String> = rel
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
                        _ => None,
                    })
                    .collect();
                combined.extend(parts.iter().cloned());
                glob_parts_match(pat_parts, &combined)
            } else {
                false
            }
        }) {
            return true;
        }
        self.whole_dirs
            .iter()
            .chain(self.partial_dirs.iter())
            .any(|dir| dir_matches(dir, false))
            || self
                .partitioned_dirs
                .iter()
                .any(|dir| dir_matches(dir, true))
    }
}

/// Whether `resolved` sits inside a `key=value` Hive partition subdirectory beneath `dir`.
fn is_in_partition_subdir(dir: &Path, resolved: &Path) -> bool {
    let Ok(rel) = resolved.strip_prefix(dir) else {
        return false;
    };
    let Some(parent) = rel.parent() else {
        return false;
    };
    parent.components().any(|c| match c {
        Component::Normal(seg) => seg.to_string_lossy().contains('='),
        _ => false,
    })
}

/// Read up to `protocol_archive::MAX_CHECKED_TEXT` bytes of a SQL file, matching the archive
/// opener's check cap.
fn read_capped_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut text = String::new();
    file.take(MAX_CHECKED_TEXT)
        .read_to_string(&mut text)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text)
}

/// Inspect the Protocol in `dir` and classify each source, credential, and the size of its panels'
/// results.
///
/// # Errors
///
/// When `dir` is not a readable Protocol folder or its manifest, `.sources.json`, or a
/// `datapackage.json` cannot be read.
pub fn plan(dir: &Path) -> Result<SharePlan, String> {
    let manifest_path = dir.join(MANIFEST_FILENAME);
    if !manifest_path.is_file() {
        return Err(format!(
            "{} is not a Protocol: it has no {MANIFEST_FILENAME}",
            dir.display()
        ));
    }
    let canonical_dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = arc::spec::Manifest::load(&canonical_dir).map_err(|e| e.to_string())?;

    let mut credentials = classify_credentials(&canonical_dir, &manifest.dotenv);
    for env_var in collect_declared_secret_vars(&manifest) {
        credentials.push(Credential::KeychainDeclared { env_var });
    }
    let mut builder = PlanBuilder::new();
    let mut produced = Produced::new();

    if let Some(db) = &manifest.db {
        check_manifest_db(&canonical_dir, db, &mut produced, &mut builder);
    }

    // Read SQL files upfront (capped at `MAX_CHECKED_TEXT`) so cross-file writes to an attached
    // inside database are collected once and visible when classifying an `ATTACH` in an earlier
    // step (`a_writable_attached_inside_database_written_in_a_later_model_is_produced`).
    let steps = manifest.in_run_order();
    let mut sql_texts: HashMap<PathBuf, String> = HashMap::new();
    let mut step_sql_paths: Vec<Option<PathBuf>> = Vec::with_capacity(steps.len());
    let mut seen_sql = HashSet::new();
    for step in &steps {
        let resolved_sql =
            step_sql_file(step).and_then(|sql_rel| resolve_sql_file(&canonical_dir, sql_rel));
        if let Some(sql_path) = &resolved_sql {
            if seen_sql.insert(sql_path.clone()) {
                sql_texts.insert(sql_path.clone(), read_capped_text(sql_path)?);
            }
        }
        step_sql_paths.push(resolved_sql);
    }

    let mut extra_sql = Vec::new();
    collect_files_by_predicate(&canonical_dir, &canonical_dir, &mut extra_sql, |path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sql"))
    });
    extra_sql.sort();
    let mut remaining_sql = Vec::new();
    for sql_path in extra_sql {
        let canonical = sql_path.canonicalize().unwrap_or(sql_path);
        if seen_sql.insert(canonical.clone()) {
            sql_texts.insert(canonical.clone(), read_capped_text(&canonical)?);
            remaining_sql.push(canonical);
        }
    }

    let mut written_catalogs = HashSet::new();
    for text in sql_texts.values() {
        collect_written_catalogs(text, &mut written_catalogs);
    }

    // Walk manifest steps in execution order (blocks and inner steps alike): operator steps
    // declare remote URLs, local inputs, and intermediate outputs, and SQL steps name their model
    // files. Each step's `sql:` path, `for_each.file`, `wait.for.file`, and inline `only_if` /
    // `wait.for.query` file literals are also checked against the Protocol folder, as
    // `protocol_archive` checks them on unpack.
    let mut processed_sql: HashSet<(PathBuf, Option<String>)> = HashSet::new();
    for (step, sql_path) in steps.iter().zip(step_sql_paths) {
        let enclosing_block = manifest.block_of(&step.name);
        let enclosing_for_each = enclosing_block.and_then(|block| block.for_each.as_ref());
        let for_each_key = enclosing_block
            .filter(|block| block.for_each.is_some())
            .map(|block| block.name.clone());
        collect_operator_step(
            &canonical_dir,
            step,
            enclosing_for_each,
            &mut produced,
            &mut builder,
        );
        if let Some(sql_rel) = step_sql_file(step) {
            check_step_sql_path(&canonical_dir, sql_rel, &mut builder);
        }
        if let Some(file) = step.for_each.as_ref().and_then(|f| f.file.as_deref()) {
            check_inline_manifest_file(&canonical_dir, file, true, &produced, &mut builder);
        }
        if let Some(file) = step.wait.as_ref().and_then(|w| w.r#for.file.as_deref()) {
            check_inline_manifest_file(&canonical_dir, file, false, &produced, &mut builder);
        }
        if let Some(url) = step.wait.as_ref().and_then(|w| w.r#for.url.as_deref()) {
            if matches!(classify_uri(url), SourceKind::Remote(_)) {
                builder.push_remote(url);
            }
        }
        for inline_sql in [
            step.only_if.as_deref(),
            step.wait.as_ref().and_then(|w| w.r#for.query.as_deref()),
        ]
        .into_iter()
        .flatten()
        {
            check_inline_sql_paths(
                &canonical_dir,
                inline_sql,
                &written_catalogs,
                &mut produced,
                &mut builder,
            );
        }
        if let Some(sql_path) = sql_path {
            if processed_sql.insert((sql_path.clone(), for_each_key)) {
                if let Some(text) = sql_texts.get(&sql_path) {
                    collect_sql_text(
                        &canonical_dir,
                        text,
                        enclosing_for_each,
                        &written_catalogs,
                        &mut produced,
                        &mut builder,
                    );
                }
            }
        }
    }

    // Also scan any remaining `.sql` files in the folder that the archive opener would inspect.
    for sql_path in remaining_sql {
        if let Some(text) = sql_texts.get(&sql_path) {
            collect_sql_text(
                &canonical_dir,
                text,
                None,
                &written_catalogs,
                &mut produced,
                &mut builder,
            );
        }
    }

    collect_sources_json(&canonical_dir, &produced, &mut builder)?;
    collect_data_packages(&canonical_dir, &produced, &mut builder)?;

    if let Err(err) = arc::spec::report_path(&canonical_dir) {
        builder.push_refused(err.to_string());
    }

    let results_bytes = measure_results_bytes(&canonical_dir, &mut builder);

    Ok(SharePlan {
        name: manifest.name,
        sources: builder.entries,
        credentials,
        results_bytes,
        refused: builder.refused,
        travel_paths: builder.travel_paths,
    })
}

/// One Protocol file whose text will change during [`bring_in`].
struct PlannedEdit {
    path: PathBuf,
    before: String,
    after: String,
}

/// Bring the small outside files in `files` into the Protocol folder `dir` under `data/` and
/// rewrite every reference to them (and every absolute or escaping reference to a source already
/// inside `dir`) to clean relative paths.
///
/// Before any file is copied or modified, every file whose text will change (`.sql` files,
/// `.sources.json`, `datapackage.json` files, `model.ossie.yaml`, and operator inputs in
/// `arcform.yaml`) is snapshotted into arc's per-file local history (`$ARCFORM_HISTORY_DIR` or
/// `~/.arcform/history`), so each can be restored. Original files outside `dir` are never modified;
/// name clashes under `data/` take `-2`, `-3`, and so on before the extension. Returns the
/// canonical on-disk paths inside `dir` for the brought-in files in order.
///
/// # Errors
///
/// When `dir` is not a readable Protocol folder, any path in `files` cannot be found, names the
/// Protocol folder itself, or exceeds [`SEED_LIMIT`], `data/` exists as a non-directory, a
/// Protocol file cannot be read or parsed, arc's local history cannot record a pre-change
/// snapshot, or copying/writing fails.
pub fn bring_in(dir: &Path, files: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let manifest_path = dir.join(MANIFEST_FILENAME);
    if !manifest_path.is_file() {
        return Err(format!(
            "{} is not a Protocol: it has no {MANIFEST_FILENAME}",
            dir.display()
        ));
    }
    let canonical_dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = arc::spec::Manifest::load(&canonical_dir).map_err(|e| e.to_string())?;

    let data_dir = canonical_dir.join(DATA_DIR);
    if data_dir.exists() && !data_dir.is_dir() {
        return Err(format!(
            "{} already exists and is not a folder",
            data_dir.display()
        ));
    }

    // Validate every requested file and assign each outside file a free `data/<name>` path before
    // mutating anything on disk.
    let mut replacements: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut copies: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut result_paths: Vec<PathBuf> = Vec::new();
    let mut claimed_lower: HashSet<String> = HashSet::new();

    for file in files {
        let anchored = if file.is_absolute() {
            file.clone()
        } else {
            canonical_dir.join(file)
        };
        let resolved = resolve_with_symlinks(&anchored);
        if resolved == canonical_dir {
            return Err(format!(
                "{} is the Protocol folder itself and cannot be brought into {DATA_DIR}/.",
                file.display()
            ));
        }
        let (bytes, dir_escapes) = measure_local_path(&resolved, &canonical_dir);
        let Some(bytes) = bytes else {
            return Err(format!("{} cannot be found.", file.display()));
        };
        if bytes > SEED_LIMIT {
            let label = format_local_label(
                &resolved,
                &canonical_dir,
                false,
                &file.display().to_string(),
            );
            return Err(format!("{label} cannot travel."));
        }
        if let Some(existing_rel) = replacements.get(&resolved) {
            let dest = canonical_dir.join(existing_rel);
            if !result_paths.contains(&dest) {
                result_paths.push(dest);
            }
            continue;
        }
        if resolved.starts_with(&canonical_dir) && !dir_escapes {
            let rel = resolved
                .strip_prefix(&canonical_dir)
                .map_err(|e| format!("{}: {e}", resolved.display()))?
                .to_path_buf();
            replacements.insert(resolved.clone(), rel);
            result_paths.push(resolved);
        } else {
            let name = claim_data_name(&data_dir, &resolved, &mut claimed_lower)?;
            let rel = Path::new(DATA_DIR).join(&name);
            let dest = canonical_dir.join(&rel);
            replacements.insert(resolved.clone(), rel);
            copies.push((resolved, dest.clone()));
            result_paths.push(dest);
        }
    }

    let edits = plan_bring_in_edits(&canonical_dir, &manifest, &replacements)?;

    // Record a pre-change checkpoint for every file that will change before creating `data/`,
    // copying files, or overwriting any Protocol file.
    let history = if edits.is_empty() {
        None
    } else {
        let history = HistoryStore::Arcform.open().map_err(|e| e.to_string())?;
        for edit in &edits {
            history
                .record_checkpoint_for_file(&edit.path, &edit.before)
                .map_err(|e| {
                    format!("could not snapshot {} in history: {e}", edit.path.display())
                })?;
        }
        Some(history)
    };

    if !copies.is_empty() {
        copy_brought_in_files(&data_dir, &copies)?;
    }

    for edit in &edits {
        write_file_atomic(&edit.path, &edit.after)?;
        if let Some(history) = &history {
            history
                .record_save_unmerged_for_file(&edit.path, &edit.after)
                .map_err(|e| format!("could not record {} in history: {e}", edit.path.display()))?;
        }
    }

    Ok(result_paths)
}

/// Write the Protocol in `dir` as a shareable `.zip` archive at `out`, held to
/// [`Limits::ARCHIVE`].
///
/// Refuses without writing a file at `out` when [`SharePlan::blocker`] is `Some` or
/// [`SharePlan::to_bring_in`] is non-empty (`a_blocked_or_unbrought_protocol_writes_nothing`).
/// The archive is built from an allow-list (`arcform.yaml`, manifest-named SQL files, `models/`,
/// `charts/`, `dashboards/`, `panels/`, the configured report file from `report:` or `report.md`,
/// `packages/*/datapackage.json`, `.sources.json`, `model.ossie.yaml`, the provenance log,
/// travelling sources, and `.results/` including report-referenced Parquet snapshots and
/// `run-summary.json`, excluding dotenv files and the working database;
/// `an_archive_holds_only_what_the_allow_list_names`), wrapped in one top-level folder named after
/// the Protocol, holding regular files only (no link entries), and verified with
/// `protocol_archive::check_archive` before being moved to `out`.
///
/// # Errors
///
/// When `dir` is blocked or still has sources to bring in, exceeds the opener's entry or byte
/// limits, fails the opener's own archive checks, or cannot be read or written.
pub fn write_archive(dir: &Path, out: &Path) -> Result<PathBuf, String> {
    write_archive_within(dir, out, Limits::ARCHIVE)
}

/// [`write_archive`], held to `limits`.
///
/// # Errors
///
/// As [`write_archive`], using `limits` in place of [`Limits::ARCHIVE`].
pub fn write_archive_within(dir: &Path, out: &Path, limits: Limits) -> Result<PathBuf, String> {
    let share_plan = plan(dir)?;
    if let Some(reason) = share_plan.blocker() {
        return Err(reason);
    }
    let unbrought = share_plan.to_bring_in();
    if !unbrought.is_empty() {
        let count = unbrought.len();
        let noun = if count == 1 { "file" } else { "files" };
        return Err(format!(
            "Bring {count} outside {noun} into {} before sharing.",
            share_plan.name
        ));
    }

    let canonical_dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = arc::spec::Manifest::load(&canonical_dir).map_err(|e| e.to_string())?;
    let excluded = collect_excluded_paths(&canonical_dir, &manifest);

    let mut entries = ArchiveEntries::new();
    collect_archive_entries(
        &canonical_dir,
        &manifest,
        &share_plan,
        &excluded,
        &mut entries,
    )?;
    let _results_scratch = collect_results_entries(&canonical_dir, &mut entries)?;

    // Check the opener's entry and uncompressed byte caps before creating or writing any file.
    let named = out.file_name().map_or_else(
        || out.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    if entries.by_rel.len() > limits.entries {
        return Err(format!(
            "{named} would hold {} entries, more than the {} an archive may hold.",
            entries.by_rel.len(),
            limits.entries
        ));
    }
    let mut total_bytes: u64 = 0;
    for src in entries.by_rel.values() {
        let len = std::fs::metadata(src)
            .map_err(|e| format!("{}: {e}", src.display()))?
            .len();
        total_bytes = total_bytes.saturating_add(len);
        if total_bytes > limits.bytes {
            return Err(format!(
                "{named} would unpack to more than {}.",
                crate::protocol::human_bytes(limits.bytes)
            ));
        }
    }

    let top = archive_top_name(&manifest.name, &canonical_dir);
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;

    let mut temp = tempfile::Builder::new()
        .prefix(".share-archive-")
        .suffix(".zip")
        .tempfile_in(parent)
        .map_err(|e| {
            format!(
                "could not make a temporary archive in {}: {e}",
                parent.display()
            )
        })?;

    {
        let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(temp.as_file_mut()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        for (rel, src) in &entries.by_rel {
            let entry_name = format!("{top}/{}", display_forward_slash(rel));
            writer
                .start_file(&entry_name, options)
                .map_err(|e| format!("could not write {entry_name}: {e}"))?;
            let mut file =
                std::fs::File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
            std::io::copy(&mut file, &mut writer)
                .map_err(|e| format!("could not copy {} into archive: {e}", src.display()))?;
        }
        let mut buffered = writer
            .finish()
            .map_err(|e| format!("could not finish archive: {e}"))?;
        buffered
            .flush()
            .map_err(|e| format!("could not flush archive: {e}"))?;
    }

    // Verify with the opener's own checks before moving the archive to `out`.
    check_archive(temp.path(), &named, limits).map_err(|msg| {
        msg.strip_suffix(" Nothing was unpacked.")
            .map_or(msg.clone(), |prefix| {
                format!("{prefix} Nothing was written.")
            })
    })?;

    temp.persist(out)
        .map_err(|e| format!("{}: {}", out.display(), e.error))?;
    Ok(out.to_path_buf())
}

/// Top-level folder name inside the archive, keeping spaces and Unicode letters while stripping
/// path separators, leading dots (which Finder hides and the opener refuses), or a drive prefix.
fn archive_top_name(manifest_name: &str, canonical_dir: &Path) -> String {
    let sanitize = |raw: &str| -> String {
        let mut clean: String = raw
            .trim()
            .chars()
            .map(|c| match c {
                '/' | '\\' | '\0' => '-',
                other => other,
            })
            .collect();
        while clean.starts_with('.') {
            clean.remove(0);
        }
        if clean.as_bytes().get(1) == Some(&b':') {
            clean.replace_range(1..2, "-");
        }
        clean.trim().to_string()
    };
    let named = sanitize(manifest_name);
    if let Some(dir_name) = canonical_dir.file_name().and_then(|n| n.to_str()) {
        // arc requires `arcform.yaml`'s `name:` to match `[a-z][a-z0-9_]*`, so a
        // Protocol folder carrying spaces or non-ASCII letters stores the
        // normalised form in the manifest while keeping the human name on the
        // folder. Keep that folder name when it normalises to the manifest's.
        if !named.is_empty() && crate::one_step::protocol_name(dir_name) == manifest_name {
            let folder = sanitize(dir_name);
            if !folder.is_empty() {
                return folder;
            }
        }
    }
    if !named.is_empty() {
        return named;
    }
    if let Some(dir_name) = canonical_dir.file_name().and_then(|n| n.to_str()) {
        let fallback = sanitize(dir_name);
        if !fallback.is_empty() {
            return fallback;
        }
    }
    "protocol".to_string()
}

/// Paths inside `canonical_dir` excluded from archives
/// (`an_archive_holds_only_what_the_allow_list_names`): declared dotenv files (credentials stay
/// on this Mac) and local working databases (results travel as `.results/`).
fn collect_excluded_paths(
    canonical_dir: &Path,
    manifest: &arc::spec::Manifest,
) -> HashSet<PathBuf> {
    let mut excluded = HashSet::new();
    let mut insert_both = |candidate: PathBuf| {
        excluded.insert(fold_path(&candidate));
        excluded.insert(resolve_with_symlinks(&candidate));
    };
    for dotenv in &manifest.dotenv {
        let candidate = expand_local_path(dotenv, canonical_dir, Path::new(""));
        insert_both(candidate);
    }
    if let Some(db) = manifest.db.as_deref() {
        if let SourceKind::Local(local_raw) = classify_uri(db.trim()) {
            let candidate = expand_local_path(local_raw, canonical_dir, Path::new(""));
            let mut wal = candidate.as_os_str().to_os_string();
            wal.push(".wal");
            insert_both(candidate);
            insert_both(PathBuf::from(wal));
        }
    }
    if let Ok(db) = arc::spec::protocol_db_path(canonical_dir) {
        if db.starts_with(canonical_dir) {
            let mut wal = db.as_os_str().to_os_string();
            wal.push(".wal");
            insert_both(db);
            insert_both(PathBuf::from(wal));
        }
    }
    excluded
}

/// Deterministic archive file map with an O(1) lower-case index so case-colliding spellings of
/// the same canonical file collapse without scanning all entries, while distinct files whose paths
/// differ only in case are refused naming both.
struct ArchiveEntries {
    by_rel: BTreeMap<PathBuf, PathBuf>,
    by_lower: HashMap<String, PathBuf>,
}

impl ArchiveEntries {
    fn new() -> Self {
        Self {
            by_rel: BTreeMap::new(),
            by_lower: HashMap::new(),
        }
    }

    fn insert(&mut self, rel: PathBuf, canonical: PathBuf) -> Result<(), String> {
        let lower = display_forward_slash(&rel).to_lowercase();
        if let Some(existing_rel) = self.by_lower.get(&lower) {
            if self.by_rel.get(existing_rel) == Some(&canonical) {
                return Ok(());
            }
            return Err(format!(
                "{} and {} differ only in letter case, so both cannot be archived together.",
                existing_rel.display(),
                rel.display()
            ));
        }
        self.by_lower.insert(lower, rel.clone());
        self.by_rel.insert(rel, canonical);
        Ok(())
    }
}

/// Populate `entries` with every file on the share allow-list, excluding credentials and working
/// databases and refusing any symlink under an allow-listed path that points outside the folder.
fn collect_archive_entries(
    canonical_dir: &Path,
    manifest: &arc::spec::Manifest,
    share_plan: &SharePlan,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    // 1. `arcform.yaml`
    add_inside_file(
        canonical_dir,
        Path::new(MANIFEST_FILENAME),
        &canonical_dir.join(MANIFEST_FILENAME),
        excluded,
        entries,
    )?;

    // 2. Every SQL file named by the manifest (steps, inner block steps, and hooks) outside or
    //    inside `models/`.
    let all_steps = manifest
        .leaves()
        .into_iter()
        .chain(&manifest.hooks.on_init)
        .chain(&manifest.hooks.on_success)
        .chain(&manifest.hooks.on_failure)
        .chain(&manifest.hooks.on_exit);
    for step in all_steps {
        let Some(sql_rel) = step_sql_file(step) else {
            continue;
        };
        if matches!(classify_uri(sql_rel), SourceKind::Remote(_)) {
            continue;
        }
        let candidate = expand_local_path(sql_rel, canonical_dir, Path::new(""));
        if !candidate.exists() {
            continue;
        }
        let folded = fold_path(&candidate);
        let rel = folded
            .strip_prefix(canonical_dir)
            .map_err(|_| format!("{sql_rel} is outside the Protocol's folder."))?;
        add_inside_file(canonical_dir, rel, &candidate, excluded, entries)?;
    }

    // 3. `models/`, `charts/`, `dashboards/`, and `panels/`
    for folder in [MODELS_DIR, CHARTS_DIR, DASHBOARDS_DIR, PANELS_DIR] {
        let dir_path = canonical_dir.join(folder);
        if std::fs::symlink_metadata(&dir_path).is_ok() {
            add_inside_dir(canonical_dir, &dir_path, true, excluded, entries)?;
        }
    }

    // 4. Configured bound report file (`report:` in `arcform.yaml`, or `report.md` when present).
    if let Some(report_rel) = arc::spec::report_path(canonical_dir).map_err(|e| e.to_string())? {
        let report_path = canonical_dir.join(&report_rel);
        add_inside_file(canonical_dir, &report_rel, &report_path, excluded, entries)?;
    }

    // 5. `.sources.json`, `model.ossie.yaml`, and the provenance log
    // (both the current filename and the legacy name arc still reads).
    for file in [
        SOURCES_FILE,
        MODEL_FILE,
        VERSIONS_FILENAME,
        OLD_VERSIONS_FILENAME,
    ] {
        let path = canonical_dir.join(file);
        if std::fs::symlink_metadata(&path).is_ok() {
            add_inside_file(canonical_dir, Path::new(file), &path, excluded, entries)?;
        }
    }

    // 5. `packages/*/datapackage.json` (and a top-level `datapackage.json` if present).
    let root_pkg = canonical_dir.join(PACKAGE_FILE);
    if std::fs::symlink_metadata(&root_pkg).is_ok() {
        add_inside_file(
            canonical_dir,
            Path::new(PACKAGE_FILE),
            &root_pkg,
            excluded,
            entries,
        )?;
    }
    let packages_dir = canonical_dir.join(PACKAGES_DIR);
    if std::fs::symlink_metadata(&packages_dir).is_ok() {
        let mut visited = HashSet::new();
        collect_package_manifests(
            canonical_dir,
            &packages_dir,
            &mut visited,
            excluded,
            entries,
        )?;
    }

    // 6. Local sources that travel, stored under the lexical path the Protocol reads so an
    //    in-folder symlink (or case-differing spelling) unpacks where the SQL expects it
    //    (`an_in_folder_symlink_source_unpacks_and_runs_without_link_entries`).
    let travels_resolved: HashSet<&Path> = share_plan
        .sources
        .iter()
        .filter(|s| s.fate == Fate::Travels)
        .filter_map(|s| s.path.as_deref())
        .collect();
    for (rel, resolved) in &share_plan.travel_paths {
        if !travels_resolved.contains(resolved.as_path()) {
            continue;
        }
        let meta =
            std::fs::metadata(resolved).map_err(|e| format!("{}: {e}", resolved.display()))?;
        if meta.is_dir() {
            add_inside_dir_at(canonical_dir, rel, resolved, false, excluded, entries)?;
        } else if meta.is_file() {
            add_inside_file(canonical_dir, rel, resolved, excluded, entries)?;
        }
    }

    Ok(())
}

/// Add one file inside `canonical_dir` at archive-relative path `rel`, skipping excluded files and
/// refusing symlinks that point outside `canonical_dir`.
fn add_inside_file(
    canonical_dir: &Path,
    rel: &Path,
    on_disk: &Path,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let sym =
        std::fs::symlink_metadata(on_disk).map_err(|e| format!("{}: {e}", on_disk.display()))?;
    if sym.file_type().is_symlink() && !stays_inside_after_symlinks(canonical_dir, on_disk) {
        return Err(format!(
            "{} links outside the Protocol's folder.",
            rel.display()
        ));
    }
    let canonical = on_disk
        .canonicalize()
        .map_err(|e| format!("{}: {e}", on_disk.display()))?;
    if !canonical.starts_with(canonical_dir) {
        return Err(format!(
            "{} is outside the Protocol's folder.",
            rel.display()
        ));
    }
    if !canonical.is_file() {
        return Ok(());
    }
    let folded = fold_path(&canonical_dir.join(rel));
    if excluded.contains(&folded) || excluded.contains(&canonical) {
        return Ok(());
    }
    entries.insert(rel.to_path_buf(), canonical)
}

/// Recursively add files under `dir_path` inside `canonical_dir`, skipping excluded files and
/// refusing symlinks pointing outside `canonical_dir`.
fn add_inside_dir(
    canonical_dir: &Path,
    dir_path: &Path,
    skip_hidden: bool,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let rel_prefix = dir_path
        .strip_prefix(canonical_dir)
        .map_err(|_| format!("{} is outside the Protocol's folder.", dir_path.display()))?;
    add_inside_dir_at(
        canonical_dir,
        rel_prefix,
        dir_path,
        skip_hidden,
        excluded,
        entries,
    )
}

/// Recursively add files under `dir_path` inside `canonical_dir`, storing each entry under
/// `rel_prefix` in the archive so a symlinked in-folder directory unpacks at the path the Protocol
/// names.
fn add_inside_dir_at(
    canonical_dir: &Path,
    rel_prefix: &Path,
    dir_path: &Path,
    skip_hidden: bool,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let mut visited = HashSet::new();
    walk_inside_dir(
        canonical_dir,
        rel_prefix,
        dir_path,
        skip_hidden,
        &mut visited,
        excluded,
        entries,
    )
}

fn walk_inside_dir(
    canonical_dir: &Path,
    rel_prefix: &Path,
    dir_path: &Path,
    skip_hidden: bool,
    visited: &mut HashSet<PathBuf>,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let sym =
        std::fs::symlink_metadata(dir_path).map_err(|e| format!("{}: {e}", dir_path.display()))?;
    if sym.file_type().is_symlink() && !stays_inside_after_symlinks(canonical_dir, dir_path) {
        return Err(format!(
            "{} links outside the Protocol's folder.",
            dir_path.display()
        ));
    }
    let canonical = dir_path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir_path.display()))?;
    if !canonical.starts_with(canonical_dir) || !canonical.is_dir() {
        return Ok(());
    }
    if !visited.insert(canonical) {
        return Ok(());
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir_path)
        .map_err(|e| format!("{}: {e}", dir_path.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", dir_path.display()))?;
    children.sort();

    for child in children {
        let Some(file_name) = child.file_name() else {
            continue;
        };
        let name = file_name.to_string_lossy();
        if skip_hidden && name.starts_with('.') {
            continue;
        }
        let child_sym =
            std::fs::symlink_metadata(&child).map_err(|e| format!("{}: {e}", child.display()))?;
        if child_sym.file_type().is_symlink() && !stays_inside_after_symlinks(canonical_dir, &child)
        {
            return Err(format!(
                "{} links outside the Protocol's folder.",
                child.display()
            ));
        }
        let child_rel = rel_prefix.join(file_name);
        let child_meta =
            std::fs::metadata(&child).map_err(|e| format!("{}: {e}", child.display()))?;
        if child_meta.is_dir() {
            walk_inside_dir(
                canonical_dir,
                &child_rel,
                &child,
                skip_hidden,
                visited,
                excluded,
                entries,
            )?;
        } else if child_meta.is_file() {
            add_inside_file(canonical_dir, &child_rel, &child, excluded, entries)?;
        }
    }
    Ok(())
}

/// Collect `datapackage.json` files beneath `packages/`, skipping unrelated files in `packages/`.
fn collect_package_manifests(
    canonical_dir: &Path,
    dir_path: &Path,
    visited: &mut HashSet<PathBuf>,
    excluded: &HashSet<PathBuf>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let sym =
        std::fs::symlink_metadata(dir_path).map_err(|e| format!("{}: {e}", dir_path.display()))?;
    if sym.file_type().is_symlink() && !stays_inside_after_symlinks(canonical_dir, dir_path) {
        return Err(format!(
            "{} links outside the Protocol's folder.",
            dir_path.display()
        ));
    }
    let canonical = dir_path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir_path.display()))?;
    if !canonical.starts_with(canonical_dir) || !canonical.is_dir() || !visited.insert(canonical) {
        return Ok(());
    }
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir_path)
        .map_err(|e| format!("{}: {e}", dir_path.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", dir_path.display()))?;
    children.sort();

    for child in children {
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        let child_sym =
            std::fs::symlink_metadata(&child).map_err(|e| format!("{}: {e}", child.display()))?;
        if child_sym.file_type().is_symlink() && !stays_inside_after_symlinks(canonical_dir, &child)
        {
            return Err(format!(
                "{} links outside the Protocol's folder.",
                child.display()
            ));
        }
        let child_meta =
            std::fs::metadata(&child).map_err(|e| format!("{}: {e}", child.display()))?;
        if child_meta.is_dir() {
            collect_package_manifests(canonical_dir, &child, visited, excluded, entries)?;
        } else if child_meta.is_file() && name == PACKAGE_FILE {
            let rel = child
                .strip_prefix(canonical_dir)
                .map_err(|_| format!("{} is outside the Protocol's folder.", child.display()))?;
            add_inside_file(canonical_dir, rel, &child, excluded, entries)?;
        }
    }
    Ok(())
}

/// Snapshot the tables read by panels, charts, dashboards, and the bound report from the last
/// run's database into a scratch folder and add them under `.results/` in `entries`, along with
/// `.results/run-summary.json` when a run exists. When no database exists on disk yet, carries
/// forward wanted Parquet tables and `run-summary.json` already sitting in
/// `canonical_dir/.results/`. Returns the scratch directory so its files stay alive until the
/// archive is written.
fn collect_results_entries(
    canonical_dir: &Path,
    entries: &mut ArchiveEntries,
) -> Result<Option<tempfile::TempDir>, String> {
    let (wanted, chart_errors) = wanted_results_tables(canonical_dir);
    if let Some(err) = chart_errors.into_iter().next() {
        return Err(err);
    }
    let local_summary = arc::spec::run_summary(canonical_dir).ok();
    let db = arc::spec::protocol_db_path(canonical_dir)
        .ok()
        .filter(|p| p.is_file());

    let mut scratch: Option<tempfile::TempDir> = None;

    if !wanted.is_empty() {
        if let Some(db) = db.as_deref() {
            let scratch_dir = ensure_results_scratch(&mut scratch)?;
            // Confine DuckDB to the database file and scratch folder so a view in an untrusted
            // shipped database cannot read local files or the network while archiving
            // (`write_archive_confines_database_views_from_reading_outside_files`).
            let skipped = snapshot_tables(db, &wanted, scratch_dir, true)
                .map_err(|problem| problem.message())?;
            if let Some((table, reason)) = skipped.into_iter().next() {
                return Err(format!(
                    "Could not write shipped results for {table}: {reason}"
                ));
            }
            let mut files: Vec<PathBuf> = std::fs::read_dir(scratch_dir)
                .map_err(|e| format!("{}: {e}", scratch_dir.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("parquet"))
                })
                .collect();
            files.sort();
            for file in files {
                if let Some(name) = file.file_name() {
                    entries.insert(Path::new(RESULTS_DIR).join(name), file)?;
                }
            }
        } else {
            carry_forward_results_parquet(canonical_dir, &wanted, entries)?;
        }
    }

    if let Some(summary) = local_summary {
        let scratch_dir = ensure_results_scratch(&mut scratch)?;
        let summary_path = scratch_dir.join(RUN_SUMMARY_FILE);
        let json = serde_json::to_string_pretty(&summary)
            .map_err(|e| format!("could not serialise run summary: {e}"))?;
        std::fs::write(&summary_path, json)
            .map_err(|e| format!("could not write {}: {e}", summary_path.display()))?;
        entries.insert(Path::new(RESULTS_DIR).join(RUN_SUMMARY_FILE), summary_path)?;
    } else {
        carry_forward_run_summary(canonical_dir, entries)?;
    }

    Ok(scratch)
}

fn ensure_results_scratch(slot: &mut Option<tempfile::TempDir>) -> Result<&Path, String> {
    if slot.is_none() {
        let dir = tempfile::Builder::new()
            .prefix("brightfield-share-results-")
            .tempdir()
            .map_err(|e| format!("could not make a scratch folder for results: {e}"))?;
        *slot = Some(dir);
    }
    Ok(slot.as_ref().expect("populated above").path())
}

fn carry_forward_results_parquet(
    canonical_dir: &Path,
    wanted: &BTreeSet<String>,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let existing_results = canonical_dir.join(RESULTS_DIR);
    if std::fs::symlink_metadata(&existing_results).is_ok() {
        if let Ok(canon_results) = existing_results.canonicalize() {
            if canon_results.starts_with(canonical_dir) && canon_results.is_dir() {
                let mut seen = HashSet::new();
                for table in wanted {
                    let name = parquet_name(&table.to_lowercase());
                    if !seen.insert(name.clone()) {
                        continue;
                    }
                    let src = canon_results.join(&name);
                    if std::fs::symlink_metadata(&src).is_ok() {
                        add_inside_file(
                            canonical_dir,
                            &Path::new(RESULTS_DIR).join(&name),
                            &src,
                            &HashSet::new(),
                            entries,
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn carry_forward_run_summary(
    canonical_dir: &Path,
    entries: &mut ArchiveEntries,
) -> Result<(), String> {
    let existing_results = canonical_dir.join(RESULTS_DIR);
    if std::fs::symlink_metadata(&existing_results).is_err() {
        return Ok(());
    }
    let Ok(canon_results) = existing_results.canonicalize() else {
        return Ok(());
    };
    if !canon_results.starts_with(canonical_dir) || !canon_results.is_dir() {
        return Ok(());
    }
    let src = canon_results.join(RUN_SUMMARY_FILE);
    if std::fs::symlink_metadata(&src).is_ok() {
        add_inside_file(
            canonical_dir,
            &Path::new(RESULTS_DIR).join(RUN_SUMMARY_FILE),
            &src,
            &HashSet::new(),
            entries,
        )?;
    }
    Ok(())
}

fn step_sql_file(step: &arc::spec::Step) -> Option<&str> {
    step.sql
        .as_deref()
        .or(step.check.as_deref())
        .or(step.measure.as_deref())
}

fn wanted_results_tables(canonical_dir: &Path) -> (BTreeSet<String>, Vec<String>) {
    let mut raw = BTreeSet::new();
    let mut refused = Vec::new();
    let charts_dir = canonical_dir.join(CHARTS_DIR);

    for path in panel_paths(canonical_dir) {
        if let Ok(canon) = path.canonicalize() {
            if canon.starts_with(canonical_dir) && canon.is_file() {
                if let Ok(text) = std::fs::read_to_string(&canon) {
                    raw.extend(protocol_tables(&text));
                }
            }
        }
    }

    for (folder, resolve_dashboard) in [(CHARTS_DIR, false), (DASHBOARDS_DIR, true)] {
        let dir_path = canonical_dir.join(folder);
        let Ok(canon_folder) = dir_path.canonicalize() else {
            continue;
        };
        if !canon_folder.starts_with(canonical_dir) || !canon_folder.is_dir() {
            continue;
        }
        let mut yaml_files = Vec::new();
        collect_files_by_predicate(canonical_dir, &canon_folder, &mut yaml_files, |p| {
            p.extension().is_some_and(|e| e == "yaml")
        });
        yaml_files.sort();
        for file in yaml_files {
            if let Ok(canon) = file.canonicalize() {
                if canon.starts_with(canonical_dir) && canon.is_file() {
                    if let Ok(text) = std::fs::read_to_string(&canon) {
                        let source = if resolve_dashboard {
                            let rel_display = file.strip_prefix(&canon_folder).map_or_else(
                                |_| {
                                    format!(
                                        "{folder}/{}",
                                        file.file_name().unwrap_or_default().to_string_lossy()
                                    )
                                },
                                |rel| format!("{folder}/{}", display_forward_slash(rel)),
                            );
                            if let Err(err) =
                                crate::protocol_panels::ensure_dashboard_charts_contained(
                                    canonical_dir,
                                    canonical_dir,
                                    &text,
                                    &rel_display,
                                )
                            {
                                refused.push(err);
                                continue;
                            }
                            crate::dashboard_file::resolve(&text, &charts_dir)
                                .map_or(text, |r| r.text)
                        } else {
                            text
                        };
                        raw.extend(protocol_tables(&source));
                    }
                }
            }
        }
    }

    if let Ok(Some(rel)) = arc::spec::report_path(canonical_dir) {
        let full = canonical_dir.join(&rel);
        if let Ok(canon) = full.canonicalize() {
            if canon.starts_with(canonical_dir) && canon.is_file() {
                if let Ok(markdown) = std::fs::read_to_string(&canon) {
                    if let Ok(parsed) = arc::spec::parse_report(&markdown) {
                        let deps = arc::spec::report_dependencies(&parsed);
                        raw.extend(deps.tables);
                        for chart_rel in deps.charts {
                            let Ok(rel_path) = validate_report_chart_rel(&chart_rel) else {
                                continue;
                            };
                            let Ok(canon_chart) = canonical_dir.join(rel_path).canonicalize()
                            else {
                                continue;
                            };
                            if !canon_chart.starts_with(canonical_dir) || !canon_chart.is_file() {
                                continue;
                            }
                            if let Ok(text) = std::fs::read_to_string(&canon_chart) {
                                if let Err(err) =
                                    crate::protocol_panels::ensure_dashboard_charts_contained(
                                        canonical_dir,
                                        canonical_dir,
                                        &text,
                                        &chart_rel,
                                    )
                                {
                                    refused.push(err);
                                    continue;
                                }
                                let source = crate::dashboard_file::resolve(&text, &charts_dir)
                                    .map_or(text, |r| r.text);
                                raw.extend(protocol_tables(&source));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut seen_lower = HashSet::new();
    let mut wanted = BTreeSet::new();
    for table in raw {
        if seen_lower.insert(table.to_lowercase()) {
            wanted.insert(table);
        }
    }
    (wanted, refused)
}

/// Claim a free filename inside `data_dir` for `source`, adding `-2`, `-3`, and so on before the
/// extension when a file or directory of that name already exists on disk or was already claimed
/// in this batch (compared case-insensitively for case-insensitive filesystems).
fn claim_data_name(
    data_dir: &Path,
    source: &Path,
    claimed_lower: &mut HashSet<String>,
) -> Result<String, String> {
    let file_name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{} has no file name", source.display()))?;
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.clone());
    let ext = source.extension().map(|e| e.to_string_lossy().into_owned());

    let mut n = 1u64;
    loop {
        let candidate = if n == 1 {
            file_name.clone()
        } else if let Some(ext) = &ext {
            format!("{stem}-{n}.{ext}")
        } else {
            format!("{stem}-{n}")
        };
        let lower = candidate.to_ascii_lowercase();
        let taken = claimed_lower.contains(&lower)
            || std::fs::symlink_metadata(data_dir.join(&candidate)).is_ok();
        if !taken {
            claimed_lower.insert(lower);
            return Ok(candidate);
        }
        n = n.saturating_add(1);
    }
}

/// Copy each `(source, dest)` into `data_dir`, leaving originals unchanged. If a copy fails,
/// remove the files created in this call (and `data_dir` itself if created here and empty) before
/// returning the error.
fn copy_brought_in_files(data_dir: &Path, copies: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let created_data_dir = !data_dir.exists();
    std::fs::create_dir_all(data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
    let mut created: Vec<PathBuf> = Vec::new();
    for (src, dest) in copies {
        let copied = if src.is_dir() {
            let mut visited = HashSet::new();
            copy_dir_deref(src, dest, &mut visited)
        } else {
            std::fs::copy(src, dest)
                .map(|_| ())
                .map_err(|e| format!("{} -> {}: {e}", src.display(), dest.display()))
        };
        if let Err(err) = copied {
            for path in created.iter().rev() {
                if path.is_dir() {
                    let _ = std::fs::remove_dir_all(path);
                } else {
                    let _ = std::fs::remove_file(path);
                }
            }
            if dest.is_dir() {
                let _ = std::fs::remove_dir_all(dest);
            } else {
                let _ = std::fs::remove_file(dest);
            }
            if created_data_dir {
                let _ = std::fs::remove_dir(data_dir);
            }
            return Err(err);
        }
        created.push(dest.clone());
    }
    Ok(())
}

/// Recursively copy a directory source into `dest`, dereferencing symlinks so no link entries land
/// inside the Protocol's `data/` folder.
fn copy_dir_deref(src: &Path, dest: &Path, visited: &mut HashSet<PathBuf>) -> Result<(), String> {
    let canonical = src
        .canonicalize()
        .map_err(|e| format!("{}: {e}", src.display()))?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let entries = std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", src.display()))?;
        let child_src = entry.path();
        let child_dest = dest.join(entry.file_name());
        let meta =
            std::fs::metadata(&child_src).map_err(|e| format!("{}: {e}", child_src.display()))?;
        if meta.is_dir() {
            copy_dir_deref(&child_src, &child_dest, visited)?;
        } else if meta.is_file() {
            std::fs::copy(&child_src, &child_dest)
                .map_err(|e| format!("{} -> {}: {e}", child_src.display(), child_dest.display()))?;
        }
    }
    Ok(())
}

/// Atomically replace `path` with `content` via a sibling temporary file, preserving existing
/// file permissions when `path` is already present.
fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let existing_perms = std::fs::metadata(path).ok().map(|m| m.permissions());
    let mut temp = tempfile::Builder::new()
        .prefix(".bring-in-")
        .tempfile_in(parent)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    temp.write_all(content.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    temp.flush()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(perms) = existing_perms {
        let _ = std::fs::set_permissions(temp.path(), perms);
    }
    temp.persist(path)
        .map_err(|e| format!("{}: {}", path.display(), e.error))?;
    Ok(())
}

/// Compute the Protocol file edits needed to point brought-in sources and absolute or escaping
/// inside sources at their clean relative paths inside `canonical_dir`.
fn plan_bring_in_edits(
    canonical_dir: &Path,
    manifest: &arc::spec::Manifest,
    replacements: &HashMap<PathBuf, PathBuf>,
) -> Result<Vec<PlannedEdit>, String> {
    let mut edits = Vec::new();

    // 1. Every SQL file inside the Protocol folder (manifest step `sql:` paths, including steps
    //    inside blocks, + any other `.sql` files in the folder).
    let mut sql_paths: Vec<PathBuf> = Vec::new();
    let mut seen_sql: HashSet<PathBuf> = HashSet::new();
    for step in manifest.leaves() {
        if let Some(sql_rel) = step_sql_file(step) {
            if let Some(sql_path) = resolve_sql_file(canonical_dir, sql_rel) {
                if sql_path.starts_with(canonical_dir) && seen_sql.insert(sql_path.clone()) {
                    sql_paths.push(sql_path);
                }
            }
        }
    }
    let mut extra_sql = Vec::new();
    collect_files_by_predicate(canonical_dir, canonical_dir, &mut extra_sql, |path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sql"))
    });
    extra_sql.sort();
    for sql_path in extra_sql {
        let canonical = sql_path.canonicalize().unwrap_or(sql_path);
        if canonical.starts_with(canonical_dir) && seen_sql.insert(canonical.clone()) {
            sql_paths.push(canonical);
        }
    }
    for sql_path in sql_paths {
        let before = std::fs::read_to_string(&sql_path)
            .map_err(|e| format!("{}: {e}", sql_path.display()))?;
        let (after, changed) = rewrite_sql_literals(&before, |literal| {
            rewrite_source_ref(literal, canonical_dir, Path::new(""), replacements)
        });
        if changed > 0 && after != before {
            edits.push(PlannedEdit {
                path: sql_path,
                before,
                after,
            });
        }
    }

    // 2. `.sources.json`
    let sources_path = canonical_dir.join(SOURCES_FILE);
    if sources_path.is_file() {
        let before = std::fs::read_to_string(&sources_path)
            .map_err(|e| format!("{}: {e}", sources_path.display()))?;
        let (updated, _) = rewrite_sources_json(&before, &[("tables", "file")], |raw| {
            rewrite_source_ref(raw, canonical_dir, Path::new(""), replacements)
        })
        .map_err(|e| format!("{}: {e}", sources_path.display()))?;
        if let Some(value) = updated {
            let after = format_json(&value)?;
            if after != before {
                edits.push(PlannedEdit {
                    path: sources_path,
                    before,
                    after,
                });
            }
        }
    }

    // 3. Every `datapackage.json` inside the Protocol folder.
    let mut packages = Vec::new();
    collect_files_by_predicate(canonical_dir, canonical_dir, &mut packages, |path| {
        path.file_name().is_some_and(|n| n == PACKAGE_FILE)
    });
    packages.sort();
    for package_path in packages {
        let canonical = package_path.canonicalize().unwrap_or(package_path);
        let before = std::fs::read_to_string(&canonical)
            .map_err(|e| format!("{}: {e}", canonical.display()))?;
        let rel_package = canonical.strip_prefix(canonical_dir).unwrap_or(&canonical);
        let base = rel_package.parent().unwrap_or_else(|| Path::new(""));
        let (updated, _) = rewrite_package_json(&before, |raw| {
            rewrite_source_ref(raw, canonical_dir, base, replacements)
        })
        .map_err(|e| format!("{}: {e}", canonical.display()))?;
        if let Some(value) = updated {
            let after = format_json(&value)?;
            if after != before {
                edits.push(PlannedEdit {
                    path: canonical,
                    before,
                    after,
                });
            }
        }
    }

    // 4. `model.ossie.yaml`
    let model_path = canonical_dir.join(MODEL_FILE);
    if model_path.is_file() {
        let before = std::fs::read_to_string(&model_path)
            .map_err(|e| format!("{}: {e}", model_path.display()))?;
        let (updated, _) = rewrite_model_text(&before, |raw| {
            rewrite_source_ref(raw, canonical_dir, Path::new(""), replacements)
        })
        .map_err(|e| format!("{}: {e}", model_path.display()))?;
        if let Some(after) = updated {
            if after != before {
                edits.push(PlannedEdit {
                    path: model_path,
                    before,
                    after,
                });
            }
        }
    }

    // 5. Operator step input paths in `arcform.yaml` (only touched when an operator step names a
    //    path that needs rewriting).
    let manifest_path = canonical_dir.join(MANIFEST_FILENAME);
    if let Some(edit) = plan_manifest_operator_edit(&manifest_path, canonical_dir, replacements)? {
        edits.push(edit);
    }

    Ok(edits)
}

/// Whether the operator `op_base` takes a table of the Protocol under `input:`, and not a file.
///
/// arc holds each of these to a table's name, bare or with its schema (`silver.orders`), which
/// would otherwise read as a file with an extension and be looked for in the folder.
fn input_names_a_table(op_base: &str) -> bool {
    matches!(
        op_base,
        "parquet_export"
            | "describe_write"
            | "analyse_text"
            | "image_embed"
            | "standardise_contact"
            | "parse_international_address"
            | "reconcile"
            | "convert_charset"
            | "encrypt_column"
            | "stata_write"
            | "google_sheets_write"
    )
}

/// Whether the operator `op_base` writes its `model:` key instead of reading it as an input.
fn operator_model_is_output(op_base: &str) -> bool {
    matches!(
        op_base,
        "statsforecast" | "sklearn_linear" | "sklearn_mlp" | "ydf"
    )
}

/// Extra file/directory input keys in `with:` beyond the shared key list, keyed by base operator
/// name. Shared by [`plan_manifest_operator_edit`] and [`collect_operator_step`].
fn operator_extra_inputs(op_base: &str) -> &'static [&'static str] {
    match op_base {
        "surprise" => &["ratings", "pairs"],
        "ydf" | "sklearn_mlp" => &["train", "score"],
        "ydf_apply" => &["score"],
        "highs" => &["variables", "constraints", "coefficients", "quadratic"],
        "model_store" => &["from"],
        _ => &[],
    }
}

/// Whether `input:` for `op_base` names a file even without an extension check.
fn operator_input_is_file(op_base: &str) -> bool {
    matches!(
        op_base,
        "umap_project" | "statsforecast" | "find_topics" | "hmmlearn" | "rules" | "reduce_columns"
    )
}

/// Rewrite operator step input paths in `arcform.yaml` when any match `replacements` or name an
/// inside source by an absolute or escaping path. Returns `None` when no operator input changes.
fn plan_manifest_operator_edit(
    manifest_path: &Path,
    canonical_dir: &Path,
    replacements: &HashMap<PathBuf, PathBuf>,
) -> Result<Option<PlannedEdit>, String> {
    let before = std::fs::read_to_string(manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let mut doc: serde_yaml::Value =
        serde_yaml::from_str(&before).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let Some(steps) = doc
        .get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
    else {
        return Ok(None);
    };

    let mut changed = 0usize;
    let rewrite_str = |val: &mut serde_yaml::Value| -> bool {
        let Some(raw) = val.as_str() else {
            return false;
        };
        if let Some(fixed) = rewrite_source_ref(raw, canonical_dir, Path::new(""), replacements) {
            if fixed != raw {
                *val = serde_yaml::Value::String(fixed);
                return true;
            }
        }
        false
    };

    let mut rewrite_step = |step: &mut serde_yaml::Value| {
        let op = step
            .get("op")
            .and_then(serde_yaml::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let op_base = op.split('@').next().unwrap_or(&op);
        let Some(with) = step
            .get_mut("with")
            .and_then(serde_yaml::Value::as_mapping_mut)
        else {
            return;
        };

        for key in [
            "archive",
            "model",
            "parquet",
            "schema",
            "overrides",
            "extension",
            "path",
        ] {
            if (key == "schema" && op_base == "describe_write")
                || (key == "model" && operator_model_is_output(op_base))
            {
                continue;
            }
            if let Some(val) = with.get_mut(serde_yaml::Value::String(key.to_string())) {
                if rewrite_str(val) {
                    changed += 1;
                }
            }
        }

        for key in operator_extra_inputs(op_base) {
            if let Some(val) = with.get_mut(serde_yaml::Value::String((*key).to_string())) {
                if rewrite_str(val) {
                    changed += 1;
                }
            }
        }

        if !input_names_a_table(op_base) {
            if let Some(val) = with.get_mut(serde_yaml::Value::String("input".to_string())) {
                let should_check = val.as_str().is_some_and(|input| {
                    operator_input_is_file(op_base)
                        || looks_like_operator_file(canonical_dir, input)
                });
                if should_check && rewrite_str(val) {
                    changed += 1;
                }
            }
        }

        if let Some(reads) = with.get_mut(serde_yaml::Value::String("reads".to_string())) {
            if let serde_yaml::Value::Sequence(items) = reads {
                for item in items {
                    if rewrite_str(item) {
                        changed += 1;
                    }
                }
            } else if rewrite_str(reads) {
                changed += 1;
            }
        }

        if let Some(serde_yaml::Value::Sequence(inputs)) =
            with.get_mut(serde_yaml::Value::String("inputs".to_string()))
        {
            for input in inputs {
                if let Some(path_val) = input.get_mut("path") {
                    if rewrite_str(path_val) {
                        changed += 1;
                    }
                }
            }
        }
    };

    for step in steps {
        if let Some(inner) = step
            .get_mut("steps")
            .and_then(serde_yaml::Value::as_sequence_mut)
        {
            for child in inner {
                rewrite_step(child);
            }
        } else {
            rewrite_step(step);
        }
    }

    if changed == 0 {
        return Ok(None);
    }
    let after = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
    if after == before {
        return Ok(None);
    }
    Ok(Some(PlannedEdit {
        path: manifest_path.to_path_buf(),
        before,
        after,
    }))
}

/// Rewrite one raw source reference `raw` (anchored at `base` inside `canonical_dir`) if it names
/// a file in `replacements` or names an existing source inside `canonical_dir` through an absolute
/// or escaping path.
fn rewrite_source_ref(
    raw: &str,
    canonical_dir: &Path,
    base: &Path,
    replacements: &HashMap<PathBuf, PathBuf>,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let local_raw = match classify_uri(trimmed) {
        SourceKind::Remote(_) | SourceKind::InMemory => return None,
        SourceKind::Local(path) => path,
    };
    let catalog_prefix = &trimmed[..trimmed.len() - local_raw.len()];
    let one_file = one_file_named(local_raw, canonical_dir, base);
    let local_raw = one_file.as_deref().unwrap_or(local_raw);
    let candidate = expand_local_path(local_raw, canonical_dir, base);
    if !candidate.exists() && is_glob_pattern(local_raw) {
        return None;
    }
    let resolved = resolve_with_symlinks(&candidate);

    let target_rel = if let Some(rel_in_dir) = replacements.get(&resolved) {
        format_relative_from_base(canonical_dir, base, rel_in_dir)?
    } else {
        let named_outside = absolute_local(local_raw) || escapes(base, local_raw);
        if named_outside
            && resolved != canonical_dir
            && resolved.starts_with(canonical_dir)
            && resolved.exists()
        {
            let rel_in_dir = resolved.strip_prefix(canonical_dir).ok()?;
            format_relative_from_base(canonical_dir, base, rel_in_dir)?
        } else {
            return None;
        }
    };

    // A path written as a pattern is an argument to a file reader, and stays one.
    let target_rel = if one_file.is_some() {
        reader_path(&target_rel).unwrap_or(target_rel)
    } else {
        target_rel
    };
    let rewritten = format!("{catalog_prefix}{target_rel}");
    (rewritten != raw).then_some(rewritten)
}

/// Format `rel_in_dir` (relative to `canonical_dir`) as a forward-slash relative path from `base`
/// inside `canonical_dir`.
fn format_relative_from_base(
    canonical_dir: &Path,
    base: &Path,
    rel_in_dir: &Path,
) -> Option<String> {
    if base.as_os_str().is_empty() {
        Some(display_forward_slash(rel_in_dir))
    } else {
        relative_to(&canonical_dir.join(rel_in_dir), &canonical_dir.join(base)).ok()
    }
}

/// Check the manifest's `db:` path (the Protocol's working database).
///
/// Remote catalog URIs travel as [`Fate::Reference`]; an absolute, escaping, or symlink-escaping
/// path is refused as `protocol_archive` refuses it; an inside path is recorded in [`Produced`]
/// because the working database is run output rather than a seed source
/// (`an_inside_working_database_over_seed_limit_does_not_block_and_an_outside_one_does`).
fn check_manifest_db(
    canonical_dir: &Path,
    db: &str,
    produced: &mut Produced,
    builder: &mut PlanBuilder,
) {
    let db = db.trim();
    if db.is_empty() {
        return;
    }
    let local_raw = match classify_uri(db) {
        SourceKind::Remote(url) => {
            builder.push_remote(url);
            return;
        }
        SourceKind::InMemory => return,
        SourceKind::Local(path) => path,
    };
    let candidate = expand_local_path(local_raw, canonical_dir, Path::new(""));
    let outside = absolute_local(local_raw)
        || escapes(Path::new(""), local_raw)
        || !stays_inside_after_symlinks(canonical_dir, &candidate);
    if outside {
        builder.push_refused(format!("{db} is outside the Protocol's folder."));
    } else {
        produced.insert_file(resolve_with_symlinks(&candidate));
    }
}

/// Refuse a step's `sql:` path that points outside the Protocol folder, as the archive opener does.
fn check_step_sql_path(canonical_dir: &Path, sql_rel: &str, builder: &mut PlanBuilder) {
    let outside = absolute_local(sql_rel)
        || escapes(Path::new(""), sql_rel)
        || !stays_inside_after_symlinks(canonical_dir, &canonical_dir.join(sql_rel));
    if outside {
        builder.push_refused(format!("{sql_rel} is outside the Protocol's folder."));
    }
}

/// Classify each dotenv entry declared in the manifest.
fn classify_credentials(canonical_dir: &Path, dotenvs: &[String]) -> Vec<Credential> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dotenv in dotenvs {
        if !seen.insert(dotenv.as_str()) {
            continue;
        }
        let outside = absolute_local(dotenv)
            || escapes(Path::new(""), dotenv)
            || !stays_inside_after_symlinks(canonical_dir, &canonical_dir.join(dotenv));
        if outside {
            out.push(Credential::Refused(dotenv.clone()));
        } else {
            out.push(Credential::Stays(dotenv.clone()));
        }
    }
    out
}

/// Collect declared secret environment-variable names from `manifest` for the Share dialog notice.
///
/// Uses `arc::spec::required_secrets` when every operator step resolves cleanly; if
/// `arc::spec::required_secrets` returns an error on a manifest, falls back to top-level
/// `secrets:`, step/hook `secrets:`, and `connections` declarations
/// (`collect_declared_secret_vars_falls_back_when_operator_discovery_errors`).
fn collect_declared_secret_vars(manifest: &arc::spec::Manifest) -> Vec<String> {
    if let Ok(declared) = arc::spec::required_secrets(manifest) {
        return declared.into_iter().map(|s| s.env_var).collect();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |var: &str| {
        if seen.insert(var.to_string()) {
            out.push(var.to_string());
        }
    };
    for service in manifest.secrets.values() {
        for var in service.env.values() {
            push(var);
        }
    }
    let all_steps = manifest
        .in_run_order()
        .into_iter()
        .chain(&manifest.hooks.on_init)
        .chain(&manifest.hooks.on_success)
        .chain(&manifest.hooks.on_failure)
        .chain(&manifest.hooks.on_exit);
    for step in all_steps {
        if let Some(wait) = &step.wait {
            for val in wait.r#for.headers_env.values() {
                if let Some(var) = val.as_str() {
                    push(var);
                } else if let Some(var) = val.get("env").and_then(serde_yaml::Value::as_str) {
                    push(var);
                }
            }
        }
        if step_sql_file(step).is_some() {
            continue;
        }
        for var in &step.secrets {
            push(var);
        }
    }
    for conn in manifest.connections.values() {
        for var in conn.credentials.values() {
            push(var);
        }
    }
    out
}

/// Check a file path declared inline in `arcform.yaml` (`for_each.file` or `wait.for.file`).
/// Paths outside the Protocol folder are refused as blockers because the archive opener refuses
/// them and `bring_in` does not rewrite block/wait YAML fields.
fn check_inline_manifest_file(
    canonical_dir: &Path,
    file: &str,
    classify_inside: bool,
    produced: &Produced,
    builder: &mut PlanBuilder,
) {
    if matches!(classify_uri(file), SourceKind::Remote(_)) {
        builder.push_remote(file);
        return;
    }
    let candidate = expand_local_path(file, canonical_dir, Path::new(""));
    let outside = absolute_local(file)
        || escapes(Path::new(""), file)
        || !stays_inside_after_symlinks(canonical_dir, &candidate);
    if outside {
        builder.push_refused(format!("{file} is outside the Protocol's folder."));
    } else if classify_inside {
        classify_source(canonical_dir, Path::new(""), file, produced, builder);
    }
}

/// Check file literals read inside inline manifest SQL (`only_if:` or `wait.for.query:`).
/// Local paths outside the Protocol folder are refused as blockers (matching the archive opener),
/// while inside paths are classified through `collect_sql_text`.
fn check_inline_sql_paths(
    canonical_dir: &Path,
    sql: &str,
    written_catalogs: &HashSet<String>,
    produced: &mut Produced,
    builder: &mut PlanBuilder,
) {
    let mut has_outside = false;
    for literal in file_literals(sql) {
        if matches!(classify_uri(&literal), SourceKind::Remote(_)) {
            continue;
        }
        let candidate = expand_local_path(&literal, canonical_dir, Path::new(""));
        let outside = absolute_local(&literal)
            || escapes(Path::new(""), &literal)
            || !stays_inside_after_symlinks(canonical_dir, &candidate);
        if outside {
            builder.push_refused(format!("{literal} is outside the Protocol's folder."));
            has_outside = true;
        }
    }
    if !has_outside {
        collect_sql_text(
            canonical_dir,
            sql,
            None,
            written_catalogs,
            produced,
            builder,
        );
    }
}

/// Render `path` against one inline `for_each.values` item, replacing each `{{column}}`
/// placeholder from `item` (using `key` for scalar items).
fn expand_inline_for_each_item(path: &str, item: &serde_yaml::Value, key: &str) -> Option<String> {
    let mut rendered = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find("{{") {
        rendered.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        let close = after_open.find("}}")?;
        let col = after_open[..close].trim();
        if col.is_empty() {
            return None;
        }
        let val = match item {
            serde_yaml::Value::Mapping(map) => {
                map.get(serde_yaml::Value::String(col.to_string()))?
            }
            scalar if col == key => scalar,
            _ => return None,
        };
        let piece = match val {
            serde_yaml::Value::String(s) => s.clone(),
            serde_yaml::Value::Number(n) => n.to_string(),
            serde_yaml::Value::Bool(b) => b.to_string(),
            _ => return None,
        };
        rendered.push_str(&piece);
        rest = &after_open[close + 2..];
    }
    rendered.push_str(rest);
    Some(rendered)
}

/// Substitute inline `for_each.values` into a path holding `{{column}}` placeholders.
///
/// Returns `Some(paths)` when `for_each.values` is present and non-empty and each item resolves
/// each placeholder in `path`, or `None` when values come from a table/file or a placeholder
/// cannot be resolved inline.
pub(crate) fn expand_inline_for_each(
    path: &str,
    for_each: &arc::spec::ForEach,
) -> Option<Vec<String>> {
    let items = for_each.values.as_deref()?;
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for item in items {
        let rendered = expand_inline_for_each_item(path, item, &for_each.key)?;
        if seen.insert(rendered.clone()) {
            out.push(rendered);
        }
    }
    Some(out)
}

/// Whether a glob pattern from template expansion has no folder or fixed stem (such as `*` or
/// `./*`), which would match unrelated top-level files like `arcform.yaml`.
pub(crate) fn is_bare_top_level_wildcard(pattern: &str) -> bool {
    let trimmed = pattern.trim_start_matches("./");
    !trimmed.is_empty() && trimmed.chars().all(|c| c == '*')
}

/// Replace `{{column}}` template placeholders in a `for_each` path with `*` so Share and
/// previews treat per-item paths as patterns matching arc's `block::as_pattern`.
pub(crate) fn expand_template_placeholders(
    path: &str,
    in_for_each: bool,
) -> std::borrow::Cow<'_, str> {
    if !in_for_each || !path.contains("{{") {
        return std::borrow::Cow::Borrowed(path);
    }
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        if let Some(close) = after_open.find("}}") {
            if close > 0 {
                out.push('*');
                rest = &after_open[close + 2..];
                continue;
            }
        }
        out.push_str("{{");
        rest = after_open;
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Whether `candidate` names a local path outside the Protocol's folder (absolute, escaping via
/// `..`, or resolving outside through symlinks). Remote URIs and `:memory:` return `false`.
fn template_path_leaves_folder(canonical_dir: &Path, candidate: &str) -> bool {
    let SourceKind::Local(local) = classify_uri(candidate) else {
        return false;
    };
    absolute_local(local)
        || escapes(Path::new(""), local)
        || !stays_inside_after_symlinks(
            canonical_dir,
            &expand_local_path(local, canonical_dir, Path::new("")),
        )
}

/// Classify a source path from inside an optional `for_each` block: inline `values:` are
/// substituted into concrete paths; otherwise `{{column}}` becomes `*`, refusing a bare
/// top-level wildcard that cannot identify which files are read. Any templated source that
/// points outside the Protocol's folder is refused rather than marked to bring in, because
/// `bring_in` cannot rewrite a `{{column}}` template literal.
fn classify_for_each_source(
    canonical_dir: &Path,
    raw: &str,
    for_each: Option<&arc::spec::ForEach>,
    produced: &Produced,
    builder: &mut PlanBuilder,
) {
    let Some(fe) = for_each.filter(|_| raw.contains("{{")) else {
        classify_source(canonical_dir, Path::new(""), raw, produced, builder);
        return;
    };
    if template_path_leaves_folder(canonical_dir, raw) {
        builder.push_refused(format!("{raw} is outside the Protocol's folder."));
        return;
    }
    if let Some(paths) = expand_inline_for_each(raw, fe) {
        if paths
            .iter()
            .any(|path| template_path_leaves_folder(canonical_dir, path))
        {
            builder.push_refused(format!("{raw} is outside the Protocol's folder."));
            return;
        }
        for path in paths {
            classify_source(canonical_dir, Path::new(""), &path, produced, builder);
        }
        return;
    }
    let expanded = expand_template_placeholders(raw, true);
    if is_bare_top_level_wildcard(&expanded) {
        builder.push_refused(format!(
            "{raw} in a for_each block is a bare placeholder, so Share cannot tell which files it reads."
        ));
    } else {
        classify_source(canonical_dir, Path::new(""), &expanded, produced, builder);
    }
}

/// Record a produced output target from inside an optional `for_each` block: inline `values:`
/// record concrete targets (so sibling hand-placed seed files are not hidden); table- or
/// file-backed lists fall back to a non-bare wildcard pattern.
fn record_for_each_output(
    canonical_dir: &Path,
    raw: &str,
    force_dir: bool,
    for_each: Option<&arc::spec::ForEach>,
    produced: &mut Produced,
) {
    let Some(fe) = for_each.filter(|_| raw.contains("{{")) else {
        record_produced_target(canonical_dir, raw, force_dir, produced);
        return;
    };
    if let Some(paths) = expand_inline_for_each(raw, fe) {
        for path in paths {
            record_produced_target(canonical_dir, &path, force_dir, produced);
        }
        return;
    }
    let expanded = expand_template_placeholders(raw, true);
    if !is_bare_top_level_wildcard(&expanded) {
        record_produced_target(canonical_dir, &expanded, force_dir, produced);
    }
}

/// Record remote URLs, local inputs, and local intermediate outputs declared by an operator step's
/// `with:` (`operator_inputs_and_produces_are_classified`).
fn collect_operator_step(
    canonical_dir: &Path,
    step: &arc::spec::Step,
    for_each: Option<&arc::spec::ForEach>,
    produced: &mut Produced,
    builder: &mut PlanBuilder,
) {
    let Some(with) = step.with.as_ref() else {
        return;
    };
    let op = step.op.as_deref().unwrap_or_default();
    let op_base = op.split('@').next().unwrap_or(op);
    let classify_input = |raw: &str, produced: &Produced, builder: &mut PlanBuilder| {
        classify_for_each_source(canonical_dir, raw, for_each, produced, builder);
    };
    let record_output = |raw: &str, force_dir: bool, produced: &mut Produced| {
        record_for_each_output(canonical_dir, raw, force_dir, for_each, produced);
    };

    for key in ["url", "from"] {
        if let Some(value) = with.get(key).and_then(serde_yaml::Value::as_str) {
            if matches!(classify_uri(value), SourceKind::Remote(_)) {
                builder.push_remote(value);
            }
        }
    }
    if let Some(base_url) = with
        .get("source")
        .and_then(|s| s.get("client"))
        .and_then(|c| c.get("base_url"))
        .and_then(serde_yaml::Value::as_str)
    {
        if matches!(classify_uri(base_url), SourceKind::Remote(_)) {
            builder.push_remote(base_url);
        }
    }

    // Operator script paths live in `arcform.yaml` rather than SQL, so an outside script cannot
    // be brought into `data/` and is refused as a blocker.
    if let Some(script) = with.get("script").and_then(serde_yaml::Value::as_str) {
        let candidate = expand_local_path(script, canonical_dir, Path::new(""));
        let outside = absolute_local(script)
            || escapes(Path::new(""), script)
            || !stays_inside_after_symlinks(canonical_dir, &candidate);
        if outside {
            builder.push_refused(format!("{script} is outside the Protocol's folder."));
        } else {
            classify_source(canonical_dir, Path::new(""), script, produced, builder);
        }
    }

    for key in [
        "archive",
        "model",
        "parquet",
        "schema",
        "overrides",
        "extension",
        "path",
    ] {
        if (key == "schema" && op_base == "describe_write")
            || (key == "model" && operator_model_is_output(op_base))
        {
            continue;
        }
        if let Some(path) = with.get(key).and_then(serde_yaml::Value::as_str) {
            classify_input(path, produced, builder);
        }
    }

    for key in operator_extra_inputs(op_base) {
        if let Some(path) = with.get(key).and_then(serde_yaml::Value::as_str) {
            classify_input(path, produced, builder);
        }
    }

    // `input:` names a Parquet file for operators such as `umap_project`, while
    // `parquet_export` and `describe_write` take a SQL table or view name
    // (including schema-qualified `silver.orders`).
    if !input_names_a_table(op_base) {
        if let Some(input) = with.get("input").and_then(serde_yaml::Value::as_str) {
            if operator_input_is_file(op_base) || looks_like_operator_file(canonical_dir, input) {
                classify_input(input, produced, builder);
            }
        }
    }

    if let Some(reads) = with.get("reads") {
        match reads {
            serde_yaml::Value::String(path) => {
                classify_input(path, produced, builder);
            }
            serde_yaml::Value::Sequence(items) => {
                for path in items.iter().filter_map(serde_yaml::Value::as_str) {
                    classify_input(path, produced, builder);
                }
            }
            _ => {}
        }
    }

    if let Some(inputs) = with.get("inputs").and_then(serde_yaml::Value::as_sequence) {
        for input in inputs {
            if let Some(path) = input.get("path").and_then(serde_yaml::Value::as_str) {
                classify_input(path, produced, builder);
            }
        }
    }

    for key in ["out", "to", "dest"] {
        if let Some(target) = with.get(key).and_then(serde_yaml::Value::as_str) {
            let is_extract_dest = key == "dest" && op_base == "archive_extract";
            if is_extract_dest {
                let members: Vec<&str> = with
                    .get("members")
                    .and_then(serde_yaml::Value::as_sequence)
                    .into_iter()
                    .flatten()
                    .filter_map(serde_yaml::Value::as_str)
                    .collect();
                if !members.is_empty() {
                    for member in members {
                        let member_path = format!("{target}/{member}");
                        record_output(&member_path, false, produced);
                    }
                    continue;
                }
            }
            record_output(target, is_extract_dest, produced);
        }
    }

    if op_base == "describe_write" {
        for key in ["dictionary", "schema", "lineage"] {
            if let Some(target) = with.get(key).and_then(serde_yaml::Value::as_str) {
                record_output(target, false, produced);
            }
        }
    }
    if op_base == "surprise" {
        if let Some(target) = with.get("predictions").and_then(serde_yaml::Value::as_str) {
            record_output(target, false, produced);
        }
    }
    if op_base == "find_topics" {
        if let Some(target) = with.get("weights").and_then(serde_yaml::Value::as_str) {
            record_output(target, false, produced);
        }
    }
    if matches!(op_base, "sklearn_mlp" | "ydf") {
        if let Some(target) = with.get("model").and_then(serde_yaml::Value::as_str) {
            record_output(target, true, produced);
        }
    }
    if op_base == "model_store" {
        if let Some(target) = with.get("store").and_then(serde_yaml::Value::as_str) {
            record_output(target, true, produced);
        }
    }
    if op_base == "hmmlearn" {
        for key in ["parameters", "log_likelihoods"] {
            if let Some(target) = with.get(key).and_then(serde_yaml::Value::as_str) {
                record_output(target, false, produced);
            }
        }
    }
    if op_base == "highs" {
        if let Some(target) = with.get("summary").and_then(serde_yaml::Value::as_str) {
            record_output(target, false, produced);
        }
    }
    if op_base == "reduce_columns" {
        if let Some(target) = with.get("fit").and_then(serde_yaml::Value::as_str) {
            record_output(target, false, produced);
        }
    }

    if let Some(produces) = with.get("produces") {
        match produces {
            serde_yaml::Value::String(target) => {
                record_output(target, false, produced);
            }
            serde_yaml::Value::Sequence(items) => {
                for target in items.iter().filter_map(serde_yaml::Value::as_str) {
                    record_output(target, false, produced);
                }
            }
            _ => {}
        }
    }
}

/// Whether an operator `input:` string looks like a file path or URI rather than a SQL table name.
fn looks_like_operator_file(canonical_dir: &Path, text: &str) -> bool {
    text.contains(['/', '\\'])
        || Path::new(text).extension().is_some()
        || url_scheme(text).is_some()
        || canonical_dir.join(text).exists()
}

/// Add an inside, non-remote operator output path (or `for_each` glob pattern) to `produced`.
fn record_produced_target(
    canonical_dir: &Path,
    target: &str,
    force_dir: bool,
    produced: &mut Produced,
) {
    if matches!(classify_uri(target), SourceKind::Remote(_))
        || absolute_local(target)
        || escapes(Path::new(""), target)
    {
        return;
    }
    if target.contains('*') {
        let mut prefix_rel = PathBuf::new();
        let mut parts = Vec::new();
        let mut saw_glob = false;
        for component in Path::new(target).components() {
            if let Component::Normal(seg) = component {
                let s = seg.to_string_lossy();
                if saw_glob || s.contains('*') || s.contains('?') || s.contains('[') {
                    saw_glob = true;
                    parts.push(s.into_owned());
                } else {
                    prefix_rel.push(seg);
                }
            }
        }
        if force_dir || target.ends_with('/') {
            parts.push("**".to_string());
        }
        let prefix = resolve_with_symlinks(&canonical_dir.join(prefix_rel));
        if prefix.starts_with(canonical_dir) && !parts.is_empty() {
            produced.insert_pattern(prefix, parts);
        }
        return;
    }
    let resolved = resolve_with_symlinks(&canonical_dir.join(target));
    if !resolved.starts_with(canonical_dir) {
        return;
    }
    if force_dir {
        produced.insert_whole_dir(resolved);
    } else if resolved.is_dir() {
        produced.insert_partial_dir(resolved);
    } else {
        produced.insert_file(resolved);
    }
}

/// Resolve a step's `sql:` path to a readable file on disk, if it exists.
fn resolve_sql_file(canonical_dir: &Path, sql_rel: &str) -> Option<PathBuf> {
    if matches!(classify_uri(sql_rel), SourceKind::Remote(_)) {
        return None;
    }
    let path = expand_local_path(sql_rel, canonical_dir, Path::new(""));
    if path.is_file() {
        Some(path.canonicalize().unwrap_or(path))
    } else {
        None
    }
}

/// Scan one SQL file in statement order: record inside `COPY ... TO` / `EXPORT DATABASE` targets
/// and writable inside `ATTACH` databases in `produced`, classify input sources, and check
/// literals `protocol_archive::file_literals` finds (such as outside `COPY ... TO`,
/// `EXPORT DATABASE`, or named options carrying an outside path;
/// `an_outside_copy_output_or_step_sql_is_a_blocker`) so Share refuses a Protocol the archive
/// opener would refuse.
fn collect_sql_text(
    canonical_dir: &Path,
    text: &str,
    for_each: Option<&arc::spec::ForEach>,
    written_catalogs: &HashSet<String>,
    produced: &mut Produced,
    builder: &mut PlanBuilder,
) {
    let refs = sql_file_refs(text);
    let mut handled: HashSet<String> = HashSet::new();

    for file_ref in refs {
        match file_ref {
            SqlFileRef::Output { path, kind } => {
                let record_one = |candidate: &str, produced: &mut Produced| {
                    if matches!(
                        classify_uri(candidate),
                        SourceKind::Remote(_) | SourceKind::InMemory
                    ) {
                        return;
                    }
                    if absolute_local(candidate) || escapes(Path::new(""), candidate) {
                        return;
                    }
                    if candidate.contains('*') {
                        if !is_bare_top_level_wildcard(candidate) {
                            record_produced_target(
                                canonical_dir,
                                candidate,
                                !matches!(kind, OutputKind::File),
                                produced,
                            );
                        }
                        return;
                    }
                    let resolved = resolve_with_symlinks(&canonical_dir.join(candidate));
                    if resolved.starts_with(canonical_dir) {
                        match kind {
                            OutputKind::WholeDir => produced.insert_whole_dir(resolved),
                            OutputKind::PartitionedDir => produced.insert_partitioned_dir(resolved),
                            OutputKind::PartialDir => produced.insert_partial_dir(resolved),
                            OutputKind::File if resolved.is_dir() => {
                                produced.insert_partial_dir(resolved);
                            }
                            OutputKind::File => produced.insert_file(resolved),
                        }
                    }
                };
                if let Some(fe) = for_each.filter(|_| path.contains("{{")) {
                    if let Some(paths) = expand_inline_for_each(&path, fe) {
                        for p in paths {
                            record_one(&p, produced);
                        }
                    } else {
                        let expanded = expand_template_placeholders(&path, true);
                        record_one(&expanded, produced);
                    }
                } else {
                    record_one(&path, produced);
                }
            }
            SqlFileRef::Source(literal) => {
                handled.insert(literal.clone());
                classify_for_each_source(canonical_dir, &literal, for_each, produced, builder);
            }
            SqlFileRef::Attach {
                path,
                read_only,
                alias,
                data_path,
                attach_type,
            } => {
                handled.insert(path.clone());
                if let Some(dp) = &data_path {
                    handled.insert(dp.clone());
                }
                let has_template =
                    path.contains("{{") || data_path.as_deref().is_some_and(|dp| dp.contains("{{"));
                if let Some(fe) = for_each.filter(|_| has_template) {
                    if template_path_leaves_folder(canonical_dir, &path) {
                        builder.push_refused(format!("{path} is outside the Protocol's folder."));
                        continue;
                    }
                    if let Some(dp) = data_path
                        .as_deref()
                        .filter(|dp| template_path_leaves_folder(canonical_dir, dp))
                    {
                        builder.push_refused(format!("{dp} is outside the Protocol's folder."));
                        continue;
                    }
                    if let Some(items) = fe.values.as_deref().filter(|items| !items.is_empty()) {
                        let pairs: Option<Vec<(String, Option<String>)>> = items
                            .iter()
                            .map(|item| {
                                let p = expand_inline_for_each_item(&path, item, &fe.key)?;
                                let dp = match data_path.as_deref() {
                                    Some(raw_dp) => {
                                        Some(expand_inline_for_each_item(raw_dp, item, &fe.key)?)
                                    }
                                    None => None,
                                };
                                Some((p, dp))
                            })
                            .collect();
                        if let Some(pairs) = pairs {
                            if pairs
                                .iter()
                                .any(|(p, _)| template_path_leaves_folder(canonical_dir, p))
                            {
                                builder.push_refused(format!(
                                    "{path} is outside the Protocol's folder."
                                ));
                                continue;
                            }
                            if let Some(dp_raw) = data_path.as_deref() {
                                if pairs.iter().any(|(_, dp)| {
                                    dp.as_deref().is_some_and(|d| {
                                        template_path_leaves_folder(canonical_dir, d)
                                    })
                                }) {
                                    builder.push_refused(format!(
                                        "{dp_raw} is outside the Protocol's folder."
                                    ));
                                    continue;
                                }
                            }
                            let mut seen_pairs = HashSet::new();
                            for (p, dp) in pairs {
                                if !seen_pairs.insert((p.clone(), dp.clone())) {
                                    continue;
                                }
                                classify_attach(
                                    canonical_dir,
                                    AttachTarget {
                                        raw: &p,
                                        read_only,
                                        alias: alias.as_deref(),
                                        data_path: dp.as_deref(),
                                        attach_type: attach_type.as_deref(),
                                    },
                                    written_catalogs,
                                    produced,
                                    builder,
                                );
                            }
                            continue;
                        }
                    }
                    let expanded_path = expand_template_placeholders(&path, true);
                    let expanded_dp = data_path
                        .as_deref()
                        .map(|dp| expand_template_placeholders(dp, true));
                    if is_bare_top_level_wildcard(&expanded_path)
                        || expanded_dp
                            .as_deref()
                            .is_some_and(is_bare_top_level_wildcard)
                    {
                        builder.push_refused(format!(
                            "{path} in a for_each block is a bare placeholder, so Share cannot tell which files it attaches."
                        ));
                        continue;
                    }
                    classify_attach(
                        canonical_dir,
                        AttachTarget {
                            raw: &expanded_path,
                            read_only,
                            alias: alias.as_deref(),
                            data_path: expanded_dp.as_deref(),
                            attach_type: attach_type.as_deref(),
                        },
                        written_catalogs,
                        produced,
                        builder,
                    );
                } else {
                    classify_attach(
                        canonical_dir,
                        AttachTarget {
                            raw: &path,
                            read_only,
                            alias: alias.as_deref(),
                            data_path: data_path.as_deref(),
                            attach_type: attach_type.as_deref(),
                        },
                        written_catalogs,
                        produced,
                        builder,
                    );
                }
            }
        }
    }

    for literal in file_literals(text) {
        if handled.contains(literal.as_str()) {
            continue;
        }
        if matches!(
            classify_uri(&literal),
            SourceKind::Remote(_) | SourceKind::InMemory
        ) {
            continue;
        }
        let outside = absolute_local(&literal)
            || escapes(Path::new(""), &literal)
            || !stays_inside_after_symlinks(canonical_dir, &canonical_dir.join(&literal));
        if outside {
            builder.push_refused(format!("{literal} is outside the Protocol's folder."));
        }
    }
}

/// Borrowed fields of a parsed `ATTACH` statement passed to [`classify_attach`].
struct AttachTarget<'a> {
    raw: &'a str,
    read_only: bool,
    alias: Option<&'a str>,
    data_path: Option<&'a str>,
    attach_type: Option<&'a str>,
}

/// Classify an `ATTACH` target: a non-file engine type (such as `TYPE postgres` or `TYPE mysql`)
/// travels as a [`Fate::Reference`] (`a_remote_type_attach_connection_string_travels_as_a_reference`),
/// a writable inside database that does not yet exist or is written to by `sql` is treated as run
/// output (`Produced`), and an outside, `READ_ONLY`, or read-only-used existing database is
/// classified as a source (`a_writable_attached_inside_database_is_treated_as_produced`). For a
/// read local `ducklake:` catalog, also classifies its `DATA_PATH` option (or an existing
/// `<catalog>.files` directory beside the catalog; `a_local_ducklake_attach_checks_its_data_path`).
fn classify_attach(
    canonical_dir: &Path,
    attach: AttachTarget<'_>,
    written_catalogs: &HashSet<String>,
    produced: &mut Produced,
    builder: &mut PlanBuilder,
) {
    let AttachTarget {
        raw,
        read_only,
        alias,
        data_path,
        attach_type,
    } = attach;
    let trimmed = raw.trim();
    if let Some(ty) = attach_type {
        let lower = ty.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "postgres"
                | "postgresql"
                | "mysql"
                | "motherduck"
                | "md"
                | "bigquery"
                | "snowflake"
                | "odbc"
        ) {
            if absolute_local(trimmed) || escapes(Path::new(""), trimmed) {
                builder.push_refused(format!("{trimmed} is outside the Protocol's folder."));
            } else if trimmed.is_empty() {
                builder.push_remote(&format!("{lower} (from environment)"));
            } else {
                builder.push_remote(trimmed);
            }
            return;
        }
    }

    let is_local_ducklake = (url_scheme(trimmed)
        .is_some_and(|s| s.eq_ignore_ascii_case("ducklake"))
        || attach_type.is_some_and(|t| t.eq_ignore_ascii_case("ducklake")))
        && matches!(classify_uri(trimmed), SourceKind::Local(_));

    if let SourceKind::Local(local_raw) = classify_uri(trimmed) {
        let named_outside = absolute_local(local_raw) || escapes(Path::new(""), local_raw);
        if !named_outside && !read_only {
            let candidate = expand_local_path(local_raw, canonical_dir, Path::new(""));
            let resolved = resolve_with_symlinks(&candidate);
            if resolved.starts_with(canonical_dir) {
                let default_alias = resolved
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string);
                let effective_alias = alias.or(default_alias.as_deref());
                if !resolved.exists()
                    || effective_alias
                        .is_some_and(|name| written_catalogs.contains(&name.to_ascii_lowercase()))
                {
                    produced.insert_file(resolved);
                    if let Some(dp) = data_path {
                        if !matches!(
                            classify_uri(dp),
                            SourceKind::Remote(_) | SourceKind::InMemory
                        ) {
                            let dp_candidate = expand_local_path(dp, canonical_dir, Path::new(""));
                            let dp_outside = absolute_local(dp)
                                || escapes(Path::new(""), dp)
                                || !stays_inside_after_symlinks(canonical_dir, &dp_candidate);
                            if dp_outside {
                                builder.push_refused(format!(
                                    "{dp} is outside the Protocol's folder."
                                ));
                            } else {
                                produced.insert_whole_dir(resolve_with_symlinks(&dp_candidate));
                            }
                        }
                    }
                    return;
                }
            }
        }
    }

    classify_source(canonical_dir, Path::new(""), raw, produced, builder);

    if is_local_ducklake {
        if let Some(dp) = data_path {
            classify_source(canonical_dir, Path::new(""), dp, produced, builder);
        } else if let SourceKind::Local(local_raw) = classify_uri(trimmed) {
            let default_files = format!("{local_raw}.files");
            let candidate = expand_local_path(&default_files, canonical_dir, Path::new(""));
            if candidate.exists() {
                classify_source(
                    canonical_dir,
                    Path::new(""),
                    &default_files,
                    produced,
                    builder,
                );
            }
        }
    }
}

/// Read `.sources.json`, if present, and classify each recorded table's source file.
fn collect_sources_json(
    canonical_dir: &Path,
    produced: &Produced,
    builder: &mut PlanBuilder,
) -> Result<(), String> {
    let path = canonical_dir.join(SOURCES_FILE);
    if !path.is_file() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{SOURCES_FILE} cannot be read: {e}"))?;
    for table in value
        .get("tables")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(file) = table.get("file").and_then(serde_json::Value::as_str) {
            classify_source(canonical_dir, Path::new(""), file, produced, builder);
        }
    }
    Ok(())
}

/// Read every `datapackage.json` in the Protocol folder and classify each resource's path(s).
fn collect_data_packages(
    canonical_dir: &Path,
    produced: &Produced,
    builder: &mut PlanBuilder,
) -> Result<(), String> {
    let mut packages = Vec::new();
    collect_files_by_predicate(canonical_dir, canonical_dir, &mut packages, |path| {
        path.file_name().is_some_and(|n| n == PACKAGE_FILE)
    });
    packages.sort();

    for package in packages {
        let text =
            std::fs::read_to_string(&package).map_err(|e| format!("{}: {e}", package.display()))?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("{} cannot be read: {e}", package.display()))?;
        let rel_package = package.strip_prefix(canonical_dir).unwrap_or(&package);
        let base = rel_package.parent().unwrap_or_else(|| Path::new(""));
        for resource in value
            .get("resources")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let paths: Vec<&str> = match resource.get("path") {
                Some(serde_json::Value::String(p)) => vec![p.as_str()],
                Some(serde_json::Value::Array(arr)) => {
                    arr.iter().filter_map(serde_json::Value::as_str).collect()
                }
                _ => Vec::new(),
            };
            for raw in paths {
                classify_source(canonical_dir, base, raw, produced, builder);
            }
        }
    }
    Ok(())
}

/// How a raw source string resolves at the scheme level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind<'a> {
    /// A network or remote catalog location reached the same way from any Mac.
    Remote(&'a str),
    /// A local filesystem path (after stripping any local catalog prefix such as `ducklake:`,
    /// `sqlite:`, or `duckdb:`).
    Local(&'a str),
    /// An in-memory database (such as `:memory:` or `sqlite::memory:`) with no file on disk.
    InMemory,
}

/// Classify a source string as remote, local, or in-memory.
///
/// Network URLs (`scheme://...` other than `file://`) and remote catalog schemes (`md:`,
/// `postgres:`, `mysql:`, etc.) are [`SourceKind::Remote`]. DuckDB's local-file attach prefixes
/// (`ducklake:`, `sqlite:`, `sqlite3:`, `duckdb:`) are unwrapped: `ducklake:https://...` stays
/// remote, while `ducklake:metadata.ducklake` and `sqlite:/Users/me/app.db` are classified as
/// local files.
fn classify_uri(raw: &str) -> SourceKind<'_> {
    if raw.eq_ignore_ascii_case(":memory:") {
        return SourceKind::InMemory;
    }
    let Some(scheme) = url_scheme(raw) else {
        return SourceKind::Local(raw);
    };
    let rest = &raw[scheme.len() + 1..];
    if scheme.eq_ignore_ascii_case("file") {
        return SourceKind::Local(raw);
    }
    if scheme.eq_ignore_ascii_case("ducklake") {
        return match classify_uri(rest) {
            SourceKind::Remote(_) => SourceKind::Remote(raw),
            SourceKind::InMemory => SourceKind::InMemory,
            SourceKind::Local(inner) => SourceKind::Local(inner),
        };
    }
    if scheme.eq_ignore_ascii_case("sqlite")
        || scheme.eq_ignore_ascii_case("sqlite3")
        || scheme.eq_ignore_ascii_case("duckdb")
    {
        if rest.eq_ignore_ascii_case(":memory:") {
            return SourceKind::InMemory;
        }
        if matches!(classify_uri(rest), SourceKind::Remote(_)) {
            return SourceKind::Remote(raw);
        }
        return SourceKind::Local(rest);
    }
    if rest.starts_with("//") {
        return SourceKind::Remote(raw);
    }
    let lower = scheme.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "md" | "motherduck"
            | "postgres"
            | "postgresql"
            | "mysql"
            | "bigquery"
            | "snowflake"
            | "odbc"
    ) {
        return SourceKind::Remote(raw);
    }
    SourceKind::Local(raw)
}

/// Classify a single source string `raw`, interpreted relative to `base` inside `canonical_dir`.
fn classify_source(
    canonical_dir: &Path,
    base: &Path,
    raw: &str,
    produced: &Produced,
    builder: &mut PlanBuilder,
) {
    let raw = raw.trim();
    if raw.is_empty() {
        return;
    }
    let local_raw = match classify_uri(raw) {
        SourceKind::Remote(url) => {
            builder.push_remote(url);
            return;
        }
        SourceKind::InMemory => return,
        SourceKind::Local(path) => path,
    };
    let one_file = one_file_named(local_raw, canonical_dir, base);
    let local_raw = one_file.as_deref().unwrap_or(local_raw);

    let named_outside = absolute_local(local_raw) || escapes(base, local_raw);
    let candidate = expand_local_path(local_raw, canonical_dir, base);

    if !candidate.exists() && is_glob_pattern(local_raw) {
        classify_glob_source(
            canonical_dir,
            base,
            raw,
            local_raw,
            named_outside,
            produced,
            builder,
        );
        return;
    }

    let resolved = resolve_with_symlinks(&candidate);

    // An intermediate file written by an earlier step inside the Protocol is rebuilt on arrival
    // rather than carried as a separate source.
    if !named_outside && produced.contains_direct(&resolved) {
        return;
    }

    let (bytes, dir_escapes) = measure_local_path(&resolved, canonical_dir);
    let inside = !named_outside && !dir_escapes && resolved.starts_with(canonical_dir);
    let label = format_local_label(&resolved, canonical_dir, inside, local_raw);

    let Some(bytes) = bytes else {
        if !inside {
            builder.push_refused(format!("{label} is outside the Protocol's folder."));
        } else {
            builder.push_refused(format!("{label} cannot be found."));
        }
        return;
    };

    let fate = if bytes > SEED_LIMIT {
        Fate::TooLarge
    } else if inside {
        Fate::Travels
    } else {
        Fate::BringIn
    };

    if fate == Fate::Travels {
        if let Some(rel) = fold_path(&candidate)
            .strip_prefix(canonical_dir)
            .ok()
            .or_else(|| resolved.strip_prefix(canonical_dir).ok())
            .filter(|p| !p.as_os_str().is_empty())
        {
            builder.push_travel_path(rel.to_path_buf(), resolved.clone());
        }
    }

    builder.push_local(SourceEntry {
        label,
        path: Some(resolved),
        bytes: Some(bytes),
        fate,
    });
}

/// Expand a glob source pattern and classify each matched file so [`SEED_LIMIT`] applies to it.
/// An outside glob or a glob that matches no files (outside produced outputs) is refused as a
/// blocker, since Share cannot rewrite or bundle an unmatched or outside glob expression.
fn classify_glob_source(
    canonical_dir: &Path,
    base: &Path,
    raw: &str,
    local_raw: &str,
    named_outside: bool,
    produced: &Produced,
    builder: &mut PlanBuilder,
) {
    let (prefix, anchored_prefix, parts, matches) = expand_glob(canonical_dir, base, local_raw);
    let lexical_prefix = fold_path(&anchored_prefix)
        .strip_prefix(canonical_dir)
        .ok()
        .map(Path::to_path_buf);
    let mut kept = Vec::new();
    let mut dropped_produced = false;
    for matched in matches {
        let resolved = resolve_with_symlinks(&matched);
        if !named_outside && produced.contains_glob_match(&resolved) {
            dropped_produced = true;
            continue;
        }
        let lexical_rel = lexical_prefix
            .as_ref()
            .and_then(|lp| matched.strip_prefix(&prefix).ok().map(|tail| lp.join(tail)))
            .or_else(|| {
                resolved
                    .strip_prefix(canonical_dir)
                    .ok()
                    .map(Path::to_path_buf)
            });
        kept.push((lexical_rel, resolved));
    }

    if kept.is_empty() {
        if !named_outside && (dropped_produced || produced.covers_glob(&prefix, &parts)) {
            return;
        }
        if named_outside || !prefix.starts_with(canonical_dir) {
            builder.push_refused(format!("{raw} is outside the Protocol's folder."));
        } else {
            builder.push_refused(format!("{raw} matches no files."));
        }
        return;
    }

    let mut any_outside = named_outside;
    for (lexical_rel, resolved) in kept {
        let (Some(bytes), dir_escapes) = measure_local_path(&resolved, canonical_dir) else {
            continue;
        };
        let inside = !named_outside && !dir_escapes && resolved.starts_with(canonical_dir);
        if !inside {
            any_outside = true;
        }
        let label = format_local_label(&resolved, canonical_dir, inside, raw);
        let fate = if bytes > SEED_LIMIT {
            Fate::TooLarge
        } else if inside {
            Fate::Travels
        } else {
            Fate::BringIn
        };
        if fate == Fate::Travels {
            if let Some(rel) = lexical_rel.filter(|p| !p.as_os_str().is_empty()) {
                builder.push_travel_path(rel, resolved.clone());
            }
        }
        builder.push_local(SourceEntry {
            label,
            path: Some(resolved),
            bytes: Some(bytes),
            fate,
        });
    }
    if any_outside {
        builder.push_refused(format!("{raw} is outside the Protocol's folder."));
    }
}

/// Display label for a local source: relative path inside the folder, or the file name when outside.
fn format_local_label(
    resolved: &Path,
    canonical_dir: &Path,
    inside: bool,
    fallback: &str,
) -> String {
    if inside {
        resolved
            .strip_prefix(canonical_dir)
            .map(display_forward_slash)
            .unwrap_or_else(|_| fallback.to_string())
    } else {
        resolved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| fallback.to_string())
    }
}

/// Compute the byte size of the tables and run summary written under `.results/`. Returns `0`
/// when the Protocol has no results, has not run, or its database cannot currently be read (for
/// example while a run holds the database lock), so source and credential checks still succeed.
fn measure_results_bytes(canonical_dir: &Path, builder: &mut PlanBuilder) -> u64 {
    let (wanted, chart_errors) = wanted_results_tables(canonical_dir);
    for err in chart_errors {
        builder.push_refused(err);
    }
    let local_summary = arc::spec::run_summary(canonical_dir).ok();
    let summary_bytes = if let Some(summary) = local_summary.as_ref() {
        serde_json::to_string_pretty(summary).map_or(0, |s| s.len() as u64)
    } else {
        let summary_path = canonical_dir.join(RESULTS_DIR).join(RUN_SUMMARY_FILE);
        match summary_path.canonicalize() {
            Ok(canon) if canon.starts_with(canonical_dir) && canon.is_file() => {
                std::fs::metadata(canon).map_or(0, |m| m.len())
            }
            _ => 0,
        }
    };

    if wanted.is_empty() {
        return summary_bytes;
    }

    let db = arc::spec::protocol_db_path(canonical_dir).ok();
    if let Some(db) = db.filter(|p| p.is_file()) {
        let Ok(scratch) = tempfile::Builder::new()
            .prefix("brightfield-share-results-")
            .tempdir()
        else {
            return summary_bytes;
        };
        // Confine DuckDB to the database file and scratch folder so a view in an untrusted
        // shipped database cannot touch outside files or the network during planning
        // (`write_archive_confines_database_views_from_reading_outside_files`).
        if snapshot_tables(&db, &wanted, scratch.path(), true).is_ok() {
            return sum_parquet_files(scratch.path()).saturating_add(summary_bytes);
        }
        return summary_bytes;
    }

    // If the Protocol has not been run locally yet but carries shipped `.results/` Parquet files,
    // measure the wanted tables already there.
    let results_dir = canonical_dir.join(RESULTS_DIR);
    if results_dir.is_dir() {
        let mut seen = HashSet::new();
        let mut total = 0u64;
        for table in &wanted {
            let name = parquet_name(&table.to_lowercase());
            if seen.insert(name.clone()) {
                if let Ok(meta) = std::fs::metadata(results_dir.join(&name)) {
                    if meta.is_file() {
                        total = total.saturating_add(meta.len());
                    }
                }
            }
        }
        return total.saturating_add(summary_bytes);
    }

    summary_bytes
}

/// Sum the byte lengths of all `.parquet` files directly inside `dir`.
fn sum_parquet_files(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("parquet"))
        })
        .filter_map(|e| e.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|m| m.len())
        .fold(0u64, u64::saturating_add)
}

/// The RFC 3986 scheme at the start of `text`, requiring at least two characters so a Windows
/// drive letter is never misread as a scheme.
fn url_scheme(text: &str) -> Option<&str> {
    let colon = text.find(':')?;
    let scheme = &text[..colon];
    if scheme.len() < 2 {
        return None;
    }
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
        return None;
    }
    Some(scheme)
}

/// Parse a local path string (including `file:` URIs and `~/...`) into an un-anchored [`PathBuf`].
fn parse_local_path(raw: &str) -> PathBuf {
    if url_scheme(raw).is_some_and(|s| s.eq_ignore_ascii_case("file")) {
        if let Ok(url) = url::Url::parse(raw) {
            if let Ok(path) = url.to_file_path() {
                path
            } else {
                PathBuf::from(strip_file_scheme(raw))
            }
        } else {
            PathBuf::from(strip_file_scheme(raw))
        }
    } else if raw == "~" {
        std::env::home_dir().unwrap_or_else(|| PathBuf::from(raw))
    } else if let Some(rest) = raw.strip_prefix("~/") {
        std::env::home_dir().map_or_else(|| PathBuf::from(raw), |home| home.join(rest))
    } else {
        PathBuf::from(raw)
    }
}

/// Convert a local path string (including `file:` URIs and `~/...`) into an un-canonicalised
/// [`PathBuf`] anchored at `canonical_dir.join(base)` when relative.
fn expand_local_path(raw: &str, canonical_dir: &Path, base: &Path) -> PathBuf {
    let parsed = parse_local_path(raw);
    if parsed.is_absolute() {
        parsed
    } else {
        canonical_dir.join(base).join(parsed)
    }
}

/// Strip a leading `file://` or `file:` prefix case-insensitively.
fn strip_file_scheme(raw: &str) -> &str {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("file://") {
        &raw["file://".len()..]
    } else if lower.starts_with("file:") {
        &raw["file:".len()..]
    } else {
        raw
    }
}

/// The plain path of the one file `raw` names when `raw` is a path written as a pattern, as a load
/// step writes a source in a folder named like `data [2024]`
/// ([`brightfield_engine::file_pattern`]), and that file is there. `None` otherwise: `raw` is then
/// a plain path or a pattern as it stands.
fn one_file_named(raw: &str, canonical_dir: &Path, base: &Path) -> Option<String> {
    path_read_by(raw).filter(|plain| expand_local_path(plain, canonical_dir, base).is_file())
}

/// Whether `text` contains any DuckDB glob wildcard characters.
fn is_glob_pattern(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

/// Expand a filesystem glob pattern from `local_raw` relative to `base` inside `canonical_dir`.
///
/// Only `local_raw` itself is scanned for wildcards, so wildcard characters in the Protocol
/// folder's own path (such as `Sales [2026]`) are treated literally
/// (`a_glob_inside_a_folder_with_brackets_in_its_name_travels`). Returns the resolved static
/// prefix before the first wildcard component, the pattern segments after it, and matched regular
/// files sorted deterministically.
fn expand_glob(
    canonical_dir: &Path,
    base: &Path,
    local_raw: &str,
) -> (PathBuf, PathBuf, Vec<String>, Vec<PathBuf>) {
    let parsed = parse_local_path(local_raw);
    let mut rel_prefix = PathBuf::new();
    let mut parts = Vec::new();
    let mut saw_glob = false;

    for component in parsed.components() {
        if !saw_glob {
            if let Component::Normal(os) = component {
                if is_glob_pattern(&os.to_string_lossy()) {
                    saw_glob = true;
                    parts.push(os.to_string_lossy().into_owned());
                    continue;
                }
            }
            rel_prefix.push(component.as_os_str());
        } else {
            parts.push(component.as_os_str().to_string_lossy().into_owned());
        }
    }

    let anchored_prefix = if parsed.is_absolute() {
        rel_prefix
    } else {
        canonical_dir.join(base).join(rel_prefix)
    };
    let resolved_prefix = resolve_with_symlinks(&anchored_prefix);
    if parts.is_empty() || !resolved_prefix.is_dir() {
        return (resolved_prefix, anchored_prefix, parts, Vec::new());
    }

    let mut matches = Vec::new();
    let mut dirs_read = 0usize;
    let mut visited = HashSet::new();
    walk_glob(
        &resolved_prefix,
        &parts,
        &mut dirs_read,
        &mut visited,
        &mut matches,
    );
    matches.sort();
    matches.dedup();
    (resolved_prefix, anchored_prefix, parts, matches)
}

/// Whether the relative path segments `path_parts` match the glob segments `pattern_parts`,
/// where `**` crosses zero or more directory levels.
pub(crate) fn glob_parts_match<P: AsRef<str>, S: AsRef<str>>(
    pattern_parts: &[P],
    path_parts: &[S],
) -> bool {
    let mut prev = vec![false; path_parts.len() + 1];
    prev[0] = true;
    for pat in pattern_parts {
        let pat = pat.as_ref();
        let mut next = vec![false; path_parts.len() + 1];
        if pat == "**" {
            let mut any = false;
            for i in 0..=path_parts.len() {
                if prev[i] {
                    any = true;
                }
                next[i] = any;
            }
        } else {
            for i in 0..path_parts.len() {
                if prev[i] && glob_part_matches(pat, path_parts[i].as_ref()) {
                    next[i + 1] = true;
                }
            }
        }
        prev = next;
    }
    prev[path_parts.len()]
}

fn walk_glob(
    current: &Path,
    parts: &[String],
    dirs_read: &mut usize,
    visited: &mut HashSet<(PathBuf, usize)>,
    out: &mut Vec<PathBuf>,
) {
    let Some((first, rest)) = parts.split_first() else {
        if current.is_file() {
            out.push(current.to_path_buf());
        }
        return;
    };

    if *dirs_read >= MAX_GLOB_DIRS {
        return;
    }
    let key_dir = current
        .canonicalize()
        .unwrap_or_else(|_| current.to_path_buf());
    if !visited.insert((key_dir, parts.len())) {
        return;
    }

    if first == "**" {
        // Match zero directories with `**`.
        walk_glob(current, rest, dirs_read, visited, out);
        // Match one or more subdirectories with `**`.
        *dirs_read += 1;
        let Ok(entries) = std::fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk_glob(&path, parts, dirs_read, visited, out);
            }
        }
        return;
    }

    *dirs_read += 1;
    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !glob_part_matches(first, &name.to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        if rest.is_empty() {
            if path.is_file() {
                out.push(path);
            }
        } else if path.is_dir() {
            walk_glob(&path, rest, dirs_read, visited, out);
        }
    }
}

/// Match a single path segment against a glob segment supporting `*`, `?`, and `[...]` classes.
fn glob_part_matches(pattern: &str, name: &str) -> bool {
    let pat: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = name.chars().collect();
    let mut prev = vec![false; text.len() + 1];
    prev[0] = true;

    let mut pi = 0;
    while pi < pat.len() {
        let mut next = vec![false; text.len() + 1];
        match pat[pi] {
            '*' => {
                let mut any = false;
                for ti in 0..=text.len() {
                    if prev[ti] {
                        any = true;
                    }
                    next[ti] = any;
                }
                pi += 1;
            }
            '?' => {
                next[1..=text.len()].copy_from_slice(&prev[..text.len()]);
                pi += 1;
            }
            '[' => {
                if let Some(class) = parse_char_class(&pat, pi) {
                    for ti in 0..text.len() {
                        if prev[ti] && class.matches(text[ti]) {
                            next[ti + 1] = true;
                        }
                    }
                    pi = class.end + 1;
                } else {
                    for ti in 0..text.len() {
                        if prev[ti] && text[ti] == '[' {
                            next[ti + 1] = true;
                        }
                    }
                    pi += 1;
                }
            }
            ch => {
                for ti in 0..text.len() {
                    if prev[ti] && text[ti] == ch {
                        next[ti + 1] = true;
                    }
                }
                pi += 1;
            }
        }
        prev = next;
    }

    prev[text.len()]
}

struct CharClass {
    end: usize,
    negated: bool,
    ranges: Vec<(char, char)>,
}

impl CharClass {
    fn matches(&self, ch: char) -> bool {
        let matched = self.ranges.iter().any(|&(lo, hi)| ch >= lo && ch <= hi);
        if self.negated {
            !matched
        } else {
            matched
        }
    }
}

fn parse_char_class(pat: &[char], start: usize) -> Option<CharClass> {
    let mut i = start + 1;
    let negated = matches!(pat.get(i), Some('!' | '^'));
    if negated {
        i += 1;
    }
    let mut ranges = Vec::new();
    while i < pat.len() {
        if pat[i] == ']' && !ranges.is_empty() {
            return Some(CharClass {
                end: i,
                negated,
                ranges,
            });
        }
        let lo = pat[i];
        if i + 2 < pat.len() && pat[i + 1] == '-' && pat[i + 2] != ']' {
            ranges.push((lo, pat[i + 2]));
            i += 3;
        } else {
            ranges.push((lo, lo));
            i += 1;
        }
    }
    None
}

/// Whether `path` stays inside `canonical_dir` once symlinks are followed (including dangling
/// symlinks and symlinked parent folders).
fn stays_inside_after_symlinks(canonical_dir: &Path, path: &Path) -> bool {
    resolve_with_symlinks(path).starts_with(canonical_dir)
}

/// Resolve `path` through symlinks as far as the filesystem allows, falling back to lexically
/// folding any non-existent tail or dangling symlink target onto the deepest existing ancestor.
fn resolve_with_symlinks(path: &Path) -> PathBuf {
    resolve_with_symlinks_depth(path, 0)
}

fn resolve_with_symlinks_depth(path: &Path, depth: usize) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    if depth < MAX_SYMLINK_DEPTH {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                if let Ok(target) = std::fs::read_link(path) {
                    let next = if target.is_absolute() {
                        target
                    } else {
                        path.parent().map_or(target.clone(), |p| p.join(&target))
                    };
                    return resolve_with_symlinks_depth(&next, depth + 1);
                }
            }
        }
    }

    // Walk up until an existing ancestor can be canonicalised, then fold the remaining tail.
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if let Ok(canonical_parent) = parent.canonicalize() {
            let mut joined = canonical_parent;
            for part in tail.into_iter().rev() {
                joined.push(part);
            }
            return fold_path(&joined);
        }
        cur = parent;
    }
    fold_path(path)
}

/// Lexically collapse `.` and `..` components without touching the filesystem.
fn fold_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Measure a resolved file or directory on disk. Returns `(bytes, escapes_via_symlink)`, where
/// `escapes_via_symlink` is `true` if a directory source contains a symlink pointing outside
/// `canonical_dir`.
fn measure_local_path(resolved: &Path, canonical_dir: &Path) -> (Option<u64>, bool) {
    let Ok(meta) = std::fs::metadata(resolved) else {
        return (None, false);
    };
    if meta.is_file() {
        return (Some(meta.len()), false);
    }
    if meta.is_dir() {
        let mut total = 0u64;
        let mut escapes_dir = false;
        let mut visited = HashSet::new();
        walk_dir_size(
            resolved,
            canonical_dir,
            &mut visited,
            &mut total,
            &mut escapes_dir,
        );
        return (Some(total), escapes_dir);
    }
    (None, false)
}

fn walk_dir_size(
    dir: &Path,
    canonical_dir: &Path,
    visited: &mut HashSet<PathBuf>,
    total: &mut u64,
    escapes_dir: &mut bool,
) {
    if *total > SEED_LIMIT {
        return;
    }
    if visited.len() >= MAX_GLOB_DIRS {
        // A directory tree larger than the walk cap cannot safely travel as a seed.
        *total = SEED_LIMIT.saturating_add(1);
        return;
    }
    let Ok(canonical) = dir.canonicalize() else {
        return;
    };
    if !visited.insert(canonical) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *total > SEED_LIMIT {
            return;
        }
        let path = entry.path();
        if let Ok(sym_meta) = std::fs::symlink_metadata(&path) {
            if sym_meta.file_type().is_symlink()
                && !stays_inside_after_symlinks(canonical_dir, &path)
            {
                *escapes_dir = true;
            }
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            *total = total.saturating_add(meta.len());
            if *total > SEED_LIMIT {
                return;
            }
        } else if meta.is_dir() {
            walk_dir_size(&path, canonical_dir, visited, total, escapes_dir);
        }
    }
}

/// Collect regular files under `dir` matching `predicate`, skipping hidden directories and
/// `exports/` (neither of which is part of a Protocol's authored files).
fn collect_files_by_predicate(
    root: &Path,
    dir: &Path,
    out: &mut Vec<PathBuf>,
    predicate: impl Fn(&Path) -> bool + Copy,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name_str.starts_with('.') || (dir == root && name_str == "exports") {
                continue;
            }
            collect_files_by_predicate(root, &path, out, predicate);
        } else if file_type.is_file() && predicate(&path) {
            out.push(path);
        }
    }
}

/// Format a relative path with forward slashes for consistent labels across platforms.
fn display_forward_slash(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// State tracked for each open parenthesis while scanning SQL for source file literals.
#[derive(Debug, Clone, Copy)]
struct CallFrame {
    /// Whether this parenthesis belongs to a `read_*` or `protocol_archive::FILE_FUNCTIONS` call.
    is_file_fn: bool,
    /// Whether this parenthesis belongs to a scalar expression function whose `FROM` does not name
    /// a table or file (for example `TRIM(' ' FROM 'abc')`).
    is_expression_from_fn: bool,
    /// Zero-based positional argument index at top-level bracket depth inside this call.
    arg_index: usize,
    /// Nesting depth of `[...]` or `{...}` inside the current argument.
    bracket_depth: usize,
}

/// How a SQL output path relates to files beneath it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputKind {
    File,
    PartitionedDir,
    PartialDir,
    WholeDir,
}

/// A file reference discovered in a SQL file, in statement order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SqlFileRef {
    Source(String),
    Attach {
        path: String,
        read_only: bool,
        alias: Option<String>,
        data_path: Option<String>,
        attach_type: Option<String>,
    },
    Output {
        path: String,
        kind: OutputKind,
    },
}

/// Extract file references (input sources, `ATTACH` targets, and `COPY ... TO` / `EXPORT DATABASE`
/// outputs) from `sql` in statement order.
///
/// Captures the first argument (a string or list of strings) of `read_*` and
/// `protocol_archive::FILE_FUNCTIONS` calls, literals straight after `FROM`, `JOIN`, `ATTACH`,
/// `ATTACH IF NOT EXISTS`, `IMPORT DATABASE`, `ATTACH DATABASE`, path-like `LOAD` targets, and
/// outputs after `COPY ... TO` or `EXPORT DATABASE`, skipping named options (such as `delim = ','`
/// or `sheet = 'Sheet1'`), bare extension names after `LOAD` (such as `LOAD 'spatial'`),
/// comments, double-quoted identifiers, and comparison operators (`SIMILAR TO`,
/// `IS [NOT] DISTINCT FROM`).
fn sql_file_refs(sql: &str) -> Vec<SqlFileRef> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut calls: Vec<CallFrame> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut stmt_first_word: Option<String> = None;
    let mut in_word = false;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_alphanumeric() || c == '_' {
            if !in_word {
                words.push(String::new());
            }
            if let Some(word) = words.last_mut() {
                word.extend(c.to_lowercase());
            }
            in_word = true;
            i += 1;
            continue;
        }
        if in_word && stmt_first_word.is_none() {
            stmt_first_word = words.last().cloned();
        }
        in_word = false;
        let last = words.last().map_or("", String::as_str);

        match c {
            '-' if chars.get(i + 1) == Some(&'-') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i = (i + 2).min(chars.len());
                continue;
            }
            c if c.is_whitespace() => {
                i += 1;
                continue;
            }
            '\'' | '"' => {
                let mut text = String::new();
                i += 1;
                while i < chars.len() {
                    if chars[i] == c {
                        if chars.get(i + 1) == Some(&c) {
                            text.push(c);
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    text.push(chars[i]);
                    i += 1;
                }
                if c == '\'' {
                    let in_first_file_arg = calls
                        .last()
                        .is_some_and(|f| f.is_file_fn && f.arg_index == 0);
                    let in_expression_from = calls.last().is_some_and(|f| f.is_expression_from_fn);
                    if in_first_file_arg {
                        out.push(SqlFileRef::Source(text));
                    } else if !in_expression_from && !compares(&words) {
                        classify_keyword_literal(
                            stmt_first_word.as_deref(),
                            &words,
                            text,
                            &chars,
                            i + 1,
                            &mut out,
                        );
                    }
                }
            }
            ';' => {
                stmt_first_word = None;
            }
            '(' => {
                calls.push(CallFrame {
                    is_file_fn: last.starts_with("read_") || FILE_FUNCTIONS.contains(&last),
                    is_expression_from_fn: EXPRESSION_FROM_FUNCTIONS.contains(&last),
                    arg_index: 0,
                    bracket_depth: 0,
                });
            }
            ')' => {
                calls.pop();
            }
            '[' | '{' => {
                if let Some(top) = calls.last_mut() {
                    top.bracket_depth += 1;
                }
            }
            ']' | '}' => {
                if let Some(top) = calls.last_mut() {
                    top.bracket_depth = top.bracket_depth.saturating_sub(1);
                }
            }
            ',' => {
                if let Some(top) = calls.last_mut() {
                    if top.bracket_depth == 0 {
                        top.arg_index += 1;
                    }
                }
            }
            _ => {}
        }

        words.clear();
        i += 1;
    }

    out
}

/// Classify a single-quoted literal appearing straight after `words` outside a file function call.
fn classify_keyword_literal(
    stmt_first_word: Option<&str>,
    words: &[String],
    text: String,
    chars: &[char],
    after_quote: usize,
    out: &mut Vec<SqlFileRef>,
) {
    let Some(last) = words.last().map(String::as_str) else {
        return;
    };
    let before = words
        .len()
        .checked_sub(2)
        .and_then(|idx| words.get(idx))
        .map(String::as_str);

    match last {
        "from" | "join" => out.push(SqlFileRef::Source(text)),
        "load" if looks_like_file_path(&text) => out.push(SqlFileRef::Source(text)),
        "attach" | "exists" => {
            if last == "attach" || words.iter().any(|w| w == "attach") {
                let tail = parse_attach_tail(chars, after_quote);
                out.push(SqlFileRef::Attach {
                    path: text,
                    read_only: tail.read_only,
                    alias: tail.alias,
                    data_path: tail.data_path,
                    attach_type: tail.attach_type,
                });
            } else {
                out.push(SqlFileRef::Source(text));
            }
        }
        "database" => {
            if before == Some("export") {
                out.push(SqlFileRef::Output {
                    path: text,
                    kind: OutputKind::WholeDir,
                });
            } else if before == Some("attach") {
                let tail = parse_attach_tail(chars, after_quote);
                out.push(SqlFileRef::Attach {
                    path: text,
                    read_only: tail.read_only,
                    alias: tail.alias,
                    data_path: tail.data_path,
                    attach_type: tail.attach_type,
                });
            } else {
                out.push(SqlFileRef::Source(text));
            }
        }
        "to" if stmt_first_word == Some("copy") => out.push(SqlFileRef::Output {
            path: text,
            kind: copy_tail_output_kind(chars, after_quote),
        }),
        "to" if stmt_first_word == Some("export") => out.push(SqlFileRef::Output {
            path: text,
            kind: OutputKind::WholeDir,
        }),
        _ => {}
    }
}

/// Whether a `LOAD '...'` literal looks like a filesystem or remote extension path rather than a
/// bare DuckDB extension name such as `'spatial'` or `'httpfs'`.
fn looks_like_file_path(text: &str) -> bool {
    text.contains(['/', '\\'])
        || text.to_ascii_lowercase().ends_with(".duckdb_extension")
        || url_scheme(text).is_some()
}

/// Options parsed from the tail of an `ATTACH` statement.
struct AttachTail {
    alias: Option<String>,
    read_only: bool,
    data_path: Option<String>,
    attach_type: Option<String>,
}

/// Inspect the rest of an `ATTACH` statement (up to `;`) for `AS <alias>`, `READ_ONLY`,
/// `DATA_PATH '<path>'`, and `TYPE <engine>`.
fn parse_attach_tail(chars: &[char], start: usize) -> AttachTail {
    let mut i = start;
    let mut alias = None;
    let mut read_only = false;
    let mut data_path = None;
    let mut attach_type = None;
    let mut expect_alias = false;
    let mut expect_data_path = false;
    let mut expect_type = false;

    while i < chars.len() {
        let c = chars[i];
        if c == ';' {
            break;
        }
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            let mut quoted = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        quoted.push(c);
                        i += 2;
                        continue;
                    }
                    break;
                }
                quoted.push(chars[i]);
                i += 1;
            }
            i += 1;
            if expect_alias && c == '"' {
                alias = Some(quoted);
                expect_alias = false;
            } else if expect_data_path && c == '\'' {
                data_path = Some(quoted);
                expect_data_path = false;
            } else if expect_type {
                attach_type = Some(quoted);
                expect_type = false;
            }
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start_word = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start_word..i].iter().collect();
            let lower = word.to_ascii_lowercase();
            if expect_alias {
                alias = Some(word);
                expect_alias = false;
            } else if expect_type {
                attach_type = Some(word);
                expect_type = false;
            } else if lower == "as" {
                expect_alias = true;
            } else if lower == "read_only" {
                read_only = true;
            } else if lower == "type" {
                expect_type = true;
                expect_data_path = false;
            } else {
                expect_data_path = lower == "data_path";
            }
            continue;
        }
        expect_alias = false;
        if c != '=' {
            expect_data_path = false;
            expect_type = false;
        }
        i += 1;
    }

    AttachTail {
        alias,
        read_only,
        data_path,
        attach_type,
    }
}

/// Classify the target of a `COPY ... TO '<target>'` statement from its option tail:
/// `PARTITION_BY` writes into `key=value/` subdirectories (`OutputKind::PartitionedDir`), split
/// options such as `PER_THREAD_OUTPUT` / `FILE_SIZE_BYTES` / `ROW_GROUPS_PER_FILE` write files
/// directly into the folder (`OutputKind::PartialDir`), and otherwise it writes a single file.
fn copy_tail_output_kind(chars: &[char], start: usize) -> OutputKind {
    let mut i = start;
    let mut has_split_dir = false;
    while i < chars.len() {
        let c = chars[i];
        if c == ';' {
            break;
        }
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '\'' || c == '"' {
            i += 1;
            while i < chars.len() {
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let word_start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[word_start..i]
                .iter()
                .flat_map(|ch| ch.to_lowercase())
                .collect();
            if word == "partition_by" {
                return OutputKind::PartitionedDir;
            }
            if matches!(
                word.as_str(),
                "per_thread_output" | "file_size_bytes" | "row_groups_per_file"
            ) {
                has_split_dir = true;
            }
            continue;
        }
        i += 1;
    }
    if has_split_dir {
        OutputKind::PartialDir
    } else {
        OutputKind::File
    }
}

/// Record every catalog name written to by `sql` (such as `CREATE TABLE catalog.t`,
/// `INSERT INTO catalog.t`, `UPDATE catalog.t`, `DELETE FROM catalog.t`, `COPY catalog.t FROM ...`,
/// or `USE catalog`) into `out` in lower case.
fn collect_written_catalogs(sql: &str, out: &mut HashSet<String>) {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '\'' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            i += 1;
            tokens.push(String::new());
            continue;
        }
        if c == '"' {
            let mut ident = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        ident.push('"');
                        i += 2;
                        continue;
                    }
                    break;
                }
                ident.push(chars[i]);
                i += 1;
            }
            i += 1;
            tokens.push(ident.to_ascii_lowercase());
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            tokens.push(word.to_ascii_lowercase());
            continue;
        }
        if c == '.' || c == ';' {
            tokens.push(c.to_string());
        }
        i += 1;
    }

    for (idx, tok) in tokens.iter().enumerate() {
        if tok == "use" {
            if let Some(next) = tokens.get(idx + 1).filter(|t| !t.is_empty() && *t != ";") {
                out.insert(next.clone());
            }
            continue;
        }
        if tok.is_empty() || tok == "." || tok == ";" {
            continue;
        }
        if tokens.get(idx + 1).is_some_and(|next| next == ".") {
            let prev = idx
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .map(String::as_str);
            if matches!(
                prev,
                Some(
                    "table"
                        | "view"
                        | "schema"
                        | "index"
                        | "macro"
                        | "sequence"
                        | "exists"
                        | "into"
                        | "update"
                )
            ) {
                out.insert(tok.clone());
                continue;
            }
            if prev == Some("from")
                && idx
                    .checked_sub(2)
                    .and_then(|p| tokens.get(p))
                    .is_some_and(|w| w == "delete")
            {
                out.insert(tok.clone());
                continue;
            }
            if prev == Some("copy") {
                let mut j = idx + 1;
                while j < tokens.len() && tokens[j] != ";" {
                    if tokens[j] == "from" {
                        out.insert(tok.clone());
                        break;
                    }
                    if tokens[j] == "to" {
                        break;
                    }
                    j += 1;
                }
            }
        }
    }
}

/// Convenience helper for tests: extract input source paths (sources and `ATTACH` paths) from `sql`.
#[cfg(test)]
fn sql_source_literals(sql: &str) -> Vec<String> {
    sql_file_refs(sql)
        .into_iter()
        .filter_map(|r| match r {
            SqlFileRef::Source(path) | SqlFileRef::Attach { path, .. } => Some(path),
            SqlFileRef::Output { .. } => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(path, bytes).expect("write fixture file");
    }

    fn write_sized_file(path: &Path, size: u64) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        let file = std::fs::File::create(path).expect("create sized file");
        file.set_len(size).expect("set file length");
    }

    fn make_protocol(root: &Path, name: &str, manifest_extra: &str, sql_files: &[(&str, &str)]) {
        let mut manifest = format!("name: {name}\nengine: duckdb\n{manifest_extra}steps:\n");
        for (index, (rel, content)) in sql_files.iter().enumerate() {
            write_file(&root.join(rel), content.as_bytes());
            manifest.push_str(&format!("  - name: step_{index}\n    sql: {rel}\n"));
        }
        write_file(&root.join("arcform.yaml"), manifest.as_bytes());
    }

    #[test]
    fn a_url_source_travels_as_a_reference() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("remote_proto");
        make_protocol(
            &dir,
            "remote_proto",
            "",
            &[
                (
                    "models/01_https.sql",
                    "SELECT * FROM read_csv('https://example.com/sales.csv', delim = ',');",
                ),
                (
                    "models/02_s3.sql",
                    "SELECT * FROM read_parquet('s3://my-bucket/events.parquet');",
                ),
                (
                    "models/03_lake.sql",
                    "ATTACH 'ducklake:https://example.com/catalog.ducklake' AS lake;",
                ),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.name, "remote_proto");
        assert_eq!(result.blocker(), None);
        assert!(result.to_bring_in().is_empty());
        assert_eq!(result.sources.len(), 3, "sources: {:?}", result.sources);
        for (entry, expected) in result.sources.iter().zip([
            "https://example.com/sales.csv",
            "s3://my-bucket/events.parquet",
            "ducklake:https://example.com/catalog.ducklake",
        ]) {
            assert_eq!(entry.label, expected);
            assert_eq!(entry.path, None);
            assert_eq!(entry.bytes, None);
            assert_eq!(entry.fate, Fate::Reference);
        }
    }

    #[test]
    fn a_small_file_inside_the_folder_travels() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("small_proto");
        write_file(&dir.join("data/orders.csv"), b"id,amount\n1,42\n");
        make_protocol(
            &dir,
            "small_proto",
            "",
            &[(
                "models/01_load.sql",
                "SELECT * FROM read_csv('data/orders.csv', delim = ',');",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert!(result.to_bring_in().is_empty());
        assert_eq!(result.sources.len(), 1, "sources: {:?}", result.sources);
        let entry = &result.sources[0];
        assert_eq!(entry.label, "data/orders.csv");
        assert_eq!(
            entry.path,
            Some(dir.join("data/orders.csv").canonicalize().unwrap())
        );
        assert_eq!(entry.bytes, Some(15));
        assert_eq!(entry.fate, Fate::Travels);
    }

    #[test]
    fn a_small_file_outside_the_folder_is_brought_in() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside = temp.path().join("outside/orders.csv");
        write_file(&outside, b"id,amount\n1,99\n");
        let outside_canonical = outside.canonicalize().unwrap();

        let dir = temp.path().join("own_proto");
        let sql = format!("SELECT * FROM read_csv('{}');", outside_canonical.display());
        make_protocol(&dir, "own_proto", "", &[("models/01_load.sql", &sql)]);
        write_file(
            &dir.join(".sources.json"),
            serde_json::json!({
                "tables": [{ "name": "orders", "file": outside_canonical.to_string_lossy() }]
            })
            .to_string()
            .as_bytes(),
        );
        write_file(
            &dir.join("packages/orders/datapackage.json"),
            serde_json::json!({
                "resources": [{ "name": "orders", "path": "../../../outside/orders.csv" }]
            })
            .to_string()
            .as_bytes(),
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(
            result.sources.len(),
            1,
            "deduplicated across SQL, .sources.json and datapackage.json: {:?}",
            result.sources
        );
        let entry = &result.sources[0];
        assert_eq!(entry.label, "orders.csv");
        assert_eq!(entry.path, Some(outside_canonical));
        assert_eq!(entry.bytes, Some(15));
        assert_eq!(entry.fate, Fate::BringIn);
        assert_eq!(result.to_bring_in().len(), 1);
        assert_eq!(result.bring_in_bytes(), 15);
    }

    #[test]
    fn a_file_of_exactly_the_seed_limit_travels_and_one_byte_more_is_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("limit_proto");
        write_sized_file(&dir.join("data/exact.bin"), SEED_LIMIT);
        write_sized_file(&dir.join("data/over.bin"), SEED_LIMIT + 1);
        make_protocol(
            &dir,
            "limit_proto",
            "",
            &[
                (
                    "models/01_exact.sql",
                    "SELECT * FROM read_parquet('data/exact.bin');",
                ),
                (
                    "models/02_over.sql",
                    "SELECT * FROM read_parquet('data/over.bin');",
                ),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].fate, Fate::Travels);
        assert_eq!(result.sources[0].bytes, Some(SEED_LIMIT));
        assert_eq!(result.sources[1].fate, Fate::TooLarge);
        assert_eq!(result.sources[1].bytes, Some(SEED_LIMIT + 1));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_dotdot_or_a_symlink_that_leaves_the_folder_is_outside() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside_a = temp.path().join("sibling_a.csv");
        let outside_b = temp.path().join("sibling_b.csv");
        write_file(&outside_a, b"a\n1\n");
        write_file(&outside_b, b"b\n2\n");

        let dir = temp.path().join("escape_proto");
        std::fs::create_dir_all(dir.join("data")).expect("create data dir");
        std::os::unix::fs::symlink(&outside_b, dir.join("data/link.csv")).expect("create symlink");

        make_protocol(
            &dir,
            "escape_proto",
            "",
            &[
                (
                    "models/01_dotdot.sql",
                    "SELECT * FROM read_csv('../sibling_a.csv');",
                ),
                (
                    "models/02_symlink.sql",
                    "SELECT * FROM read_csv('data/link.csv');",
                ),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].fate, Fate::BringIn);
        assert_eq!(
            result.sources[0].path,
            Some(outside_a.canonicalize().unwrap())
        );
        assert_eq!(result.sources[1].fate, Fate::BringIn);
        assert_eq!(
            result.sources[1].path,
            Some(outside_b.canonicalize().unwrap())
        );
    }

    #[test]
    fn a_dotenv_inside_stays_and_one_outside_is_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("creds_proto");
        write_file(&dir.join(".env"), b"API_KEY=secret\n");
        make_protocol(
            &dir,
            "creds_proto",
            "dotenv:\n  - .env\n  - ../.secret.env\n",
            &[("models/01_step.sql", "SELECT 1;")],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(
            result.credentials,
            vec![
                Credential::Stays(".env".to_string()),
                Credential::Refused("../.secret.env".to_string()),
            ]
        );
        assert_eq!(
            result.blocker(),
            Some("../.secret.env is outside the Protocol's folder.".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dotenv_symlinked_outside_the_folder_is_refused() {
        let temp = tempfile::tempdir().expect("tempdir");
        let secret = temp.path().join("secret.env");
        write_file(&secret, b"TOKEN=abc\n");
        let dir = temp.path().join("sym_cred_proto");
        std::fs::create_dir_all(&dir).expect("create dir");
        std::os::unix::fs::symlink(&secret, dir.join(".env")).expect("create dotenv symlink");
        make_protocol(
            &dir,
            "sym_cred_proto",
            "dotenv:\n  - .env\n",
            &[("models/01_step.sql", "SELECT 1;")],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(
            result.credentials,
            vec![Credential::Refused(".env".to_string())]
        );
        assert_eq!(
            result.blocker(),
            Some(".env is outside the Protocol's folder.".to_string())
        );
    }

    #[test]
    fn a_refused_file_is_the_blocker_and_names_itself() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside = temp.path().join("ledger.parquet");
        write_sized_file(&outside, SEED_LIMIT + 1);

        let dir = temp.path().join("blocked_proto");
        let sql = format!("SELECT * FROM read_parquet('{}');", outside.display());
        make_protocol(
            &dir,
            "blocked_proto",
            "dotenv:\n  - ../.env\n",
            &[("models/01_load.sql", &sql)],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.sources.len(), 1);
        assert_eq!(result.sources[0].fate, Fate::TooLarge);
        assert_eq!(
            result.blocker(),
            Some("ledger.parquet cannot travel.".to_string())
        );
    }

    #[test]
    fn a_fetched_file_travels_as_its_url_reference_even_when_large_on_disk() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("fetched_proto");
        write_sized_file(&dir.join("data/trips.parquet"), SEED_LIMIT + 1024);
        write_file(
            &dir.join("models/01_raw.sql"),
            b"SELECT * FROM read_parquet('data/trips.parquet');",
        );
        write_file(
            &dir.join("arcform.yaml"),
            b"name: fetched_proto\nengine: duckdb\nsteps:\n  - name: fetch\n    op: http_fetch\n    with:\n      url: https://example.com/trips.parquet\n      out: data/trips.parquet\n  - name: raw\n    sql: models/01_raw.sql\n",
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 1, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].label, "https://example.com/trips.parquet");
        assert_eq!(result.sources[0].fate, Fate::Reference);
    }

    #[test]
    fn attached_database_and_file_uri_are_classified_by_the_same_rules() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside_db = temp.path().join("ref.duckdb");
        write_file(&outside_db, b"small");
        let outside_csv = temp.path().join("items.csv");
        write_file(&outside_csv, b"id\n1\n");
        let file_uri = url::Url::from_file_path(&outside_csv).unwrap().to_string();

        let dir = temp.path().join("db_proto");
        let attach_sql = format!("ATTACH '{}' AS ref_db;", outside_db.display());
        let csv_sql = format!("SELECT * FROM read_csv('{file_uri}');");
        make_protocol(
            &dir,
            "db_proto",
            "",
            &[
                ("models/01_attach.sql", &attach_sql),
                ("models/02_load.sql", &csv_sql),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
        assert!(result.sources.iter().all(|s| s.fate == Fate::BringIn));
        assert_eq!(result.bring_in_bytes(), 5 + 5);
    }

    #[test]
    fn an_inside_working_database_over_seed_limit_does_not_block_and_an_outside_one_does() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("working_db_proto");
        write_sized_file(&dir.join("build/out.duckdb"), SEED_LIMIT + 1024);
        write_sized_file(&dir.join("build/mid.parquet"), SEED_LIMIT + 1024);
        make_protocol(
            &dir,
            "working_db_proto",
            "db: build/out.duckdb\n",
            &[
                (
                    "models/01_write.sql",
                    "COPY (SELECT 1 AS a) TO 'build/mid.parquet';",
                ),
                (
                    "models/02_read.sql",
                    "SELECT * FROM read_parquet('build/mid.parquet');",
                ),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert!(result.sources.is_empty(), "sources: {:?}", result.sources);

        let outside_dir = temp.path().join("outside_db_proto");
        make_protocol(
            &outside_dir,
            "outside_db_proto",
            "db: ../outside.duckdb\n",
            &[("models/01_step.sql", "SELECT 1;")],
        );
        let outside_plan = plan(&outside_dir).expect("plan succeeds");
        assert_eq!(
            outside_plan.blocker(),
            Some("../outside.duckdb is outside the Protocol's folder.".to_string())
        );
    }

    #[test]
    fn a_glob_reading_fetched_files_does_not_block() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("fetched_glob_proto");
        write_file(
            &dir.join("models/01_raw.sql"),
            b"SELECT * FROM read_parquet('data/*.parquet');",
        );
        write_file(
            &dir.join("arcform.yaml"),
            b"name: fetched_glob_proto\nengine: duckdb\nsteps:\n  - name: fetch\n    op: http_fetch\n    with:\n      url: https://example.com/trips.parquet\n      out: data/trips.parquet\n  - name: raw\n    sql: models/01_raw.sql\n",
        );

        // Before the first run: the fetched file is not on disk yet.
        let before_run = plan(&dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert_eq!(before_run.sources.len(), 1);
        assert_eq!(before_run.sources[0].fate, Fate::Reference);

        // After a run: the fetched file is on disk and exceeds SEED_LIMIT.
        write_sized_file(&dir.join("data/trips.parquet"), SEED_LIMIT + 1024);
        let after_run = plan(&dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert_eq!(after_run.sources.len(), 1);
        assert_eq!(after_run.sources[0].fate, Fate::Reference);
    }

    #[test]
    fn results_bytes_measures_the_panels_parquet_snapshot() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("panel_proto");
        let db = dir.join("build/out.duckdb");
        std::fs::create_dir_all(db.parent().unwrap()).expect("create build dir");
        {
            let conn = duckdb::Connection::open(&db).expect("open duckdb");
            conn.execute_batch(
                "CREATE TABLE metrics AS SELECT i AS x, i * 2 AS y FROM range(100) t(i);",
            )
            .expect("create table");
        }
        make_protocol(
            &dir,
            "panel_proto",
            "db: build/out.duckdb\n",
            &[("models/01_step.sql", "SELECT 1;")],
        );
        write_file(
            &dir.join("panels/chart.yaml"),
            b"plot:\n  - mark: dot\n    data: { from: metrics }\n    x: x\n    y: y\n",
        );

        let result = plan(&dir).expect("plan succeeds");
        assert!(
            result.results_bytes > 0,
            "expected non-zero Parquet size for panel table, got {}",
            result.results_bytes
        );
    }

    #[test]
    fn an_outside_copy_output_or_step_sql_is_a_blocker() {
        let temp = tempfile::tempdir().expect("tempdir");

        let copy_dir = temp.path().join("copy_proto");
        make_protocol(
            &copy_dir,
            "copy_proto",
            "",
            &[(
                "models/01_export.sql",
                "COPY results TO '/Users/me/Desktop/out.csv';",
            )],
        );
        let copy_plan = plan(&copy_dir).expect("plan succeeds");
        assert_eq!(
            copy_plan.blocker(),
            Some("/Users/me/Desktop/out.csv is outside the Protocol's folder.".to_string())
        );

        let export_dir = temp.path().join("export_db_proto");
        make_protocol(
            &export_dir,
            "export_db_proto",
            "",
            &[("models/01_export.sql", "EXPORT DATABASE '../dump';")],
        );
        let export_plan = plan(&export_dir).expect("plan succeeds");
        assert_eq!(
            export_plan.blocker(),
            Some("../dump is outside the Protocol's folder.".to_string())
        );

        let shared_sql = temp.path().join("shared/model.sql");
        write_file(&shared_sql, b"SELECT 1;");
        let step_dir = temp.path().join("step_escape_proto");
        write_file(
            &step_dir.join("arcform.yaml"),
            b"name: step_escape_proto\nengine: duckdb\nsteps:\n  - name: external\n    sql: ../shared/model.sql\n",
        );
        let step_plan = plan(&step_dir).expect("plan succeeds");
        assert_eq!(
            step_plan.blocker(),
            Some("../shared/model.sql is outside the Protocol's folder.".to_string())
        );
    }

    #[test]
    fn local_ducklake_and_sqlite_prefixes_are_classified_as_local_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let outside_sqlite = temp.path().join("app.db");
        write_file(&outside_sqlite, b"sqlite-bytes");
        let dir = temp.path().join("attach_proto");
        write_file(&dir.join("metadata.ducklake"), b"lake-bytes");

        let sqlite_sql = format!("ATTACH 'sqlite:{}' AS app;", outside_sqlite.display());
        make_protocol(
            &dir,
            "attach_proto",
            "",
            &[
                (
                    "models/01_lake.sql",
                    "ATTACH 'ducklake:metadata.ducklake' AS lake;",
                ),
                ("models/02_sqlite.sql", &sqlite_sql),
                ("models/03_mem.sql", "ATTACH 'sqlite::memory:' AS mem;"),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].label, "metadata.ducklake");
        assert_eq!(result.sources[0].fate, Fate::Travels);
        assert_eq!(result.sources[0].bytes, Some(10));
        assert_eq!(result.sources[1].label, "app.db");
        assert_eq!(result.sources[1].fate, Fate::BringIn);
        assert_eq!(result.sources[1].bytes, Some(12));
    }

    #[test]
    fn glob_sources_are_expanded_against_seed_limit_and_missing_files_block() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("glob_proto");
        write_file(&dir.join("data/part_a.parquet"), b"small");
        write_sized_file(&dir.join("data/part_b.parquet"), SEED_LIMIT + 1);
        make_protocol(
            &dir,
            "glob_proto",
            "",
            &[(
                "models/01_load.sql",
                "SELECT * FROM read_parquet('data/*.parquet');",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].fate, Fate::Travels);
        assert_eq!(result.sources[1].fate, Fate::TooLarge);
        assert_eq!(
            result.blocker(),
            Some("data/part_b.parquet cannot travel.".to_string())
        );

        let missing_dir = temp.path().join("missing_proto");
        make_protocol(
            &missing_dir,
            "missing_proto",
            "",
            &[(
                "models/01_load.sql",
                "SELECT * FROM read_csv('data/absent.csv');",
            )],
        );
        let missing = plan(&missing_dir).expect("plan succeeds");
        assert!(missing.sources.is_empty());
        assert_eq!(
            missing.blocker(),
            Some("data/absent.csv cannot be found.".to_string())
        );
    }

    #[test]
    fn a_file_written_and_read_in_the_same_sql_model_does_not_block() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("same_model_proto");
        make_protocol(
            &dir,
            "same_model_proto",
            "",
            &[(
                "models/01_both.sql",
                "COPY (SELECT 1 AS a) TO 'build/mid.parquet';\n\
                 SELECT * FROM read_parquet('build/mid.parquet');",
            )],
        );

        let before_run = plan(&dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert!(before_run.sources.is_empty());

        write_sized_file(&dir.join("build/mid.parquet"), SEED_LIMIT + 1024);
        let after_run = plan(&dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert!(after_run.sources.is_empty());
    }

    #[test]
    fn a_writable_attached_inside_database_is_treated_as_produced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("side_db_proto");
        make_protocol(
            &dir,
            "side_db_proto",
            "",
            &[(
                "models/01_side.sql",
                "ATTACH 'build/side.duckdb' AS side;\n\
                 CREATE TABLE side.items AS SELECT 1 AS id;",
            )],
        );

        let before_run = plan(&dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert!(before_run.sources.is_empty());

        write_sized_file(&dir.join("build/side.duckdb"), SEED_LIMIT + 1024);
        let after_run = plan(&dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert!(after_run.sources.is_empty());

        let ro_dir = temp.path().join("ro_missing_proto");
        make_protocol(
            &ro_dir,
            "ro_missing_proto",
            "",
            &[(
                "models/01_ro.sql",
                "ATTACH 'data/missing.duckdb' AS src (READ_ONLY);",
            )],
        );
        let ro_plan = plan(&ro_dir).expect("plan succeeds");
        assert_eq!(
            ro_plan.blocker(),
            Some("data/missing.duckdb cannot be found.".to_string())
        );
    }

    #[test]
    fn operator_inputs_and_produces_are_classified() {
        let temp = tempfile::tempdir().expect("tempdir");

        // `uv@1` producing a Parquet file read by a later SQL step.
        let prod_dir = temp.path().join("uv_produces_proto");
        write_file(&prod_dir.join("scripts/build.py"), b"print('ok')\n");
        write_file(&prod_dir.join("data/in.csv"), b"x\n1\n");
        write_file(
            &prod_dir.join("models/01_read.sql"),
            b"SELECT * FROM read_parquet('build/summary.parquet');",
        );
        write_file(
            &prod_dir.join("arcform.yaml"),
            b"name: uv_produces_proto\nengine: duckdb\nsteps:\n  - name: run_uv\n    op: uv@1\n    with:\n      script: scripts/build.py\n      sha256: \"0000000000000000000000000000000000000000000000000000000000000000\"\n      reads:\n        - data/in.csv\n      produces:\n        - build/summary.parquet\n  - name: read_out\n    sql: models/01_read.sql\n",
        );

        let before_run = plan(&prod_dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert_eq!(before_run.sources.len(), 2);
        assert_eq!(before_run.sources[0].label, "scripts/build.py");
        assert_eq!(before_run.sources[0].fate, Fate::Travels);
        assert_eq!(before_run.sources[1].label, "data/in.csv");
        assert_eq!(before_run.sources[1].fate, Fate::Travels);

        write_sized_file(&prod_dir.join("build/summary.parquet"), SEED_LIMIT + 1024);
        let after_run = plan(&prod_dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert_eq!(after_run.sources.len(), 2);

        // `uv@1` referencing a script outside the folder and a readable file outside the folder.
        let outside_script = temp.path().join("scripts/emit.py");
        let outside_lookup = temp.path().join("shared/lookup.csv");
        write_file(&outside_script, b"print('hi')\n");
        write_file(&outside_lookup, b"k,v\n1,a\n");

        let outside_dir = temp.path().join("uv_outside_proto");
        write_file(
            &outside_dir.join("arcform.yaml"),
            b"name: uv_outside_proto\nengine: duckdb\nsteps:\n  - name: run_uv\n    op: uv@1\n    with:\n      script: ../scripts/emit.py\n      sha256: \"0000000000000000000000000000000000000000000000000000000000000000\"\n      reads:\n        - ../shared/lookup.csv\n      produces:\n        - build/out.parquet\n",
        );
        let outside_plan = plan(&outside_dir).expect("plan succeeds");
        assert_eq!(
            outside_plan.blocker(),
            Some("../scripts/emit.py is outside the Protocol's folder.".to_string())
        );
        assert_eq!(outside_plan.to_bring_in().len(), 1);
        assert_eq!(outside_plan.to_bring_in()[0].label, "lookup.csv");
    }

    #[test]
    fn a_writable_attached_inside_database_written_in_a_later_model_is_produced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("cross_file_attach_proto");
        write_sized_file(&dir.join("build/side.duckdb"), SEED_LIMIT + 1024);
        make_protocol(
            &dir,
            "cross_file_attach_proto",
            "",
            &[
                (
                    "models/01_attach.sql",
                    "ATTACH 'build/side.duckdb' AS side;",
                ),
                (
                    "models/02_write.sql",
                    "CREATE TABLE side.items AS SELECT 1 AS id;",
                ),
            ],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert!(result.sources.is_empty(), "sources: {:?}", result.sources);
    }

    #[test]
    fn a_glob_inside_a_folder_with_brackets_in_its_name_travels() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("Sales [2026]");
        write_file(&dir.join("data/a.parquet"), b"small");
        make_protocol(
            &dir,
            "sales_2026",
            "",
            &[(
                "models/01_load.sql",
                "SELECT * FROM read_parquet('data/*.parquet');",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 1, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].label, "data/a.parquet");
        assert_eq!(result.sources[0].fate, Fate::Travels);
    }

    /// A load step's path into a folder named like a pattern is written as one, and Share still
    /// finds the file: it is offered to bring in, and the step then reads the copy.
    #[test]
    fn a_source_in_a_folder_named_like_a_pattern_is_brought_in() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().canonicalize().expect("canonical tempdir");
        let outside = root.join("data [2024]/a.csv");
        write_file(&outside, b"id\n1\n");
        write_file(&root.join("data 2/a.csv"), b"id\n99\n");
        let dir = root.join("proto");
        let inside = dir.join("kept [1]/b.csv");
        write_file(&inside, b"id\n2\n");
        let load = |path: &Path| {
            let plain = path.to_str().expect("utf-8");
            format!(
                "SELECT '{plain}' AS __source_file, * FROM read_csv('{}');",
                reader_path(plain).expect("a pattern")
            )
        };
        make_protocol(
            &dir,
            "proto",
            "",
            &[
                ("models/01_load_a.sql", &load(&outside)),
                ("models/02_load_b.sql", &load(&inside)),
            ],
        );

        let before = plan(&dir).expect("plan succeeds");
        assert_eq!(before.blocker(), None);
        let to_bring: Vec<PathBuf> = before
            .to_bring_in()
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        assert!(to_bring.contains(&outside), "{to_bring:?}");
        bring_in(&dir, &to_bring).expect("the sources are brought in");

        let sql = |name: &str| std::fs::read_to_string(dir.join(name)).expect("the step");
        assert_eq!(
            sql("models/01_load_a.sql"),
            "SELECT 'data/a.csv' AS __source_file, * FROM read_csv('data/a.csv');"
        );
        assert_eq!(
            sql("models/02_load_b.sql"),
            "SELECT 'kept [1]/b.csv' AS __source_file, * FROM read_csv('kept [[]1]/b.csv');"
        );
        let after = plan(&dir).expect("plan succeeds");
        assert_eq!(after.blocker(), None);
        assert!(after.to_bring_in().is_empty(), "{:?}", after.sources);
    }

    #[test]
    fn a_partitioned_copy_output_read_through_a_glob_does_not_block() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("partitioned_copy_proto");
        make_protocol(
            &dir,
            "partitioned_copy_proto",
            "",
            &[
                (
                    "models/01_write.sql",
                    "COPY (SELECT 2026 AS y) TO 'build/parts' (FORMAT parquet, PARTITION_BY (y));",
                ),
                (
                    "models/02_read.sql",
                    "SELECT * FROM read_parquet('build/parts/**/*.parquet');",
                ),
            ],
        );

        let before_run = plan(&dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert!(before_run.sources.is_empty());

        write_sized_file(
            &dir.join("build/parts/y=2026/data_0.parquet"),
            SEED_LIMIT + 1024,
        );
        let after_run = plan(&dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert!(after_run.sources.is_empty());
    }

    #[test]
    fn copy_from_into_an_attached_database_marks_it_produced_and_copy_to_does_not() {
        let temp = tempfile::tempdir().expect("tempdir");
        let write_dir = temp.path().join("copy_into_attach_proto");
        write_file(&write_dir.join("data/x.csv"), b"a\n1\n");
        write_sized_file(&write_dir.join("build/side.duckdb"), SEED_LIMIT + 1024);
        make_protocol(
            &write_dir,
            "copy_into_attach_proto",
            "",
            &[(
                "models/01_load.sql",
                "ATTACH 'build/side.duckdb' AS side;\nCOPY side.items FROM 'data/x.csv';",
            )],
        );

        let write_plan = plan(&write_dir).expect("plan succeeds");
        assert_eq!(write_plan.blocker(), None);
        assert_eq!(write_plan.sources.len(), 1);
        assert_eq!(write_plan.sources[0].label, "data/x.csv");

        let read_dir = temp.path().join("copy_from_attach_proto");
        write_sized_file(&read_dir.join("data/seed.duckdb"), SEED_LIMIT + 1024);
        make_protocol(
            &read_dir,
            "copy_from_attach_proto",
            "",
            &[(
                "models/01_export.sql",
                "ATTACH 'data/seed.duckdb' AS seed;\nCOPY seed.items TO 'exports/out.csv';",
            )],
        );

        let read_plan = plan(&read_dir).expect("plan succeeds");
        assert_eq!(
            read_plan.blocker(),
            Some("data/seed.duckdb cannot travel.".to_string())
        );
    }

    #[test]
    fn a_local_ducklake_attach_checks_its_data_path() {
        let temp = tempfile::tempdir().expect("tempdir");

        // Explicit outside DATA_PATH is reported as BringIn (or TooLarge if over SEED_LIMIT).
        let outside_data = temp.path().join("lake_data");
        write_file(&outside_data.join("part.parquet"), b"small-lake");
        let dir = temp.path().join("ducklake_dp_proto");
        write_file(&dir.join("metadata.ducklake"), b"catalog");
        let sql = format!(
            "ATTACH 'ducklake:metadata.ducklake' AS lake (DATA_PATH '{}');",
            outside_data.display()
        );
        make_protocol(
            &dir,
            "ducklake_dp_proto",
            "",
            &[("models/01_lake.sql", &sql)],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.to_bring_in().len(), 1);
        assert_eq!(result.to_bring_in()[0].label, "lake_data");

        // Default `<catalog>.files/` directory over SEED_LIMIT is refused as TooLarge.
        let big_dir = temp.path().join("ducklake_default_files_proto");
        write_file(&big_dir.join("metadata.ducklake"), b"catalog");
        write_sized_file(
            &big_dir.join("metadata.ducklake.files/data.parquet"),
            SEED_LIMIT + 1,
        );
        make_protocol(
            &big_dir,
            "ducklake_default_files_proto",
            "",
            &[(
                "models/01_lake.sql",
                "ATTACH 'ducklake:metadata.ducklake' AS lake;",
            )],
        );
        let big_plan = plan(&big_dir).expect("plan succeeds");
        assert_eq!(
            big_plan.blocker(),
            Some("metadata.ducklake.files cannot travel.".to_string())
        );
    }

    #[test]
    fn an_unrelated_produced_file_does_not_silence_an_empty_glob() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("unrelated_glob_proto");
        write_file(
            &dir.join("models/01_read.sql"),
            b"SELECT * FROM read_csv('data/*.csv');",
        );
        write_file(
            &dir.join("arcform.yaml"),
            b"name: unrelated_glob_proto\nengine: duckdb\nsteps:\n  - name: fetch\n    op: http_fetch\n    with:\n      url: https://example.com/trips.parquet\n      out: data/trips.parquet\n  - name: raw\n    sql: models/01_read.sql\n",
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(
            result.blocker(),
            Some("data/*.csv matches no files.".to_string())
        );
    }

    #[test]
    fn set_to_does_not_mark_a_folder_as_produced() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("set_to_proto");
        write_sized_file(&dir.join("data/big.parquet"), SEED_LIMIT + 1);
        make_protocol(
            &dir,
            "set_to_proto",
            "",
            &[(
                "models/01_load.sql",
                "SET file_search_path TO 'data';\nSELECT * FROM read_parquet('data/big.parquet');",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(
            result.blocker(),
            Some("data/big.parquet cannot travel.".to_string())
        );
    }

    #[test]
    fn a_folder_output_does_not_hide_a_seed_file_beside_it() {
        let temp = tempfile::tempdir().expect("tempdir");

        // Direct read of a sibling seed file beside a partitioned output folder.
        let dir = temp.path().join("shared_folder_output_proto");
        write_sized_file(&dir.join("data/seed.parquet"), SEED_LIMIT + 1024);
        make_protocol(
            &dir,
            "shared_folder_output_proto",
            "",
            &[
                (
                    "models/01_write.sql",
                    "COPY (SELECT 2026 AS y) TO 'data' (FORMAT parquet, PARTITION_BY (y));",
                ),
                (
                    "models/02_read.sql",
                    "SELECT * FROM read_parquet('data/seed.parquet');",
                ),
            ],
        );
        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(
            result.blocker(),
            Some("data/seed.parquet cannot travel.".to_string())
        );

        // Top-level glob `data/*.parquet` also sees the sibling seed file (not a `y=.../` partition).
        let glob_dir = temp.path().join("shared_folder_glob_proto");
        write_sized_file(&glob_dir.join("data/seed.parquet"), SEED_LIMIT + 1024);
        make_protocol(
            &glob_dir,
            "shared_folder_glob_proto",
            "",
            &[
                (
                    "models/01_write.sql",
                    "COPY (SELECT 2026 AS y) TO 'data' (FORMAT parquet, PARTITION_BY (y));",
                ),
                (
                    "models/02_read.sql",
                    "SELECT * FROM read_parquet('data/*.parquet');",
                ),
            ],
        );
        let glob_result = plan(&glob_dir).expect("plan succeeds");
        assert_eq!(
            glob_result.blocker(),
            Some("data/seed.parquet cannot travel.".to_string())
        );
    }

    #[test]
    fn a_remote_type_attach_connection_string_travels_as_a_reference() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("postgres_attach_proto");
        make_protocol(
            &dir,
            "postgres_attach_proto",
            "",
            &[(
                "models/01_pg.sql",
                "ATTACH 'dbname=sales host=db.internal user=ro' AS pg (TYPE postgres, READ_ONLY);\n\
                 SELECT * FROM pg.orders;",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 1, "sources: {:?}", result.sources);
        assert_eq!(
            result.sources[0].label,
            "dbname=sales host=db.internal user=ro"
        );
        assert_eq!(result.sources[0].fate, Fate::Reference);
    }

    #[test]
    fn local_delta_type_attach_and_archive_extract_members_and_export_database_to_are_handled() {
        let temp = tempfile::tempdir().expect("tempdir");

        // `TYPE delta` with an absolute local path is checked as a local path, not a Reference.
        let delta_dir = temp.path().join("delta_proto");
        make_protocol(
            &delta_dir,
            "delta_proto",
            "",
            &[(
                "models/01_delta.sql",
                "ATTACH '/Users/me/trips_delta' AS t (TYPE delta, READ_ONLY);",
            )],
        );
        let delta_plan = plan(&delta_dir).expect("plan succeeds");
        assert!(delta_plan.blocker().is_some());

        // `archive_extract` with explicit `members:` does not hide unrelated seeds in `dest:`.
        let extract_dir = temp.path().join("extract_members_proto");
        write_file(&extract_dir.join("build/pkg.zip"), b"zip");
        write_sized_file(&extract_dir.join("data/seed.parquet"), SEED_LIMIT + 1);
        write_file(
            &extract_dir.join("models/01_read.sql"),
            b"SELECT * FROM read_parquet('data/*.parquet');",
        );
        write_file(
            &extract_dir.join("arcform.yaml"),
            b"name: extract_members_proto\nengine: duckdb\nsteps:\n  - name: unpack\n    op: archive_extract@1\n    with:\n      archive: build/pkg.zip\n      members: [x.xlsx]\n      dest: data\n  - name: read_seeds\n    sql: models/01_read.sql\n",
        );
        let extract_plan = plan(&extract_dir).expect("plan succeeds");
        assert_eq!(
            extract_plan.blocker(),
            Some("data/seed.parquet cannot travel.".to_string())
        );

        // `EXPORT DATABASE src TO 'build/dump'` followed by `IMPORT DATABASE 'build/dump'`.
        let export_to_dir = temp.path().join("export_to_proto");
        make_protocol(
            &export_to_dir,
            "export_to_proto",
            "",
            &[
                (
                    "models/01_export.sql",
                    "EXPORT DATABASE src TO 'build/dump';",
                ),
                ("models/02_import.sql", "IMPORT DATABASE 'build/dump';"),
            ],
        );
        let export_to_plan = plan(&export_to_dir).expect("plan succeeds");
        assert_eq!(export_to_plan.blocker(), None);
        assert!(export_to_plan.sources.is_empty());
    }

    #[test]
    fn an_unfiltered_archive_extract_covers_direct_reads_beneath_it() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("extract_all_proto");
        write_file(
            &dir.join("models/01_read.sql"),
            b"SELECT * FROM read_csv('build/raw/data.csv');",
        );
        write_file(
            &dir.join("arcform.yaml"),
            b"name: extract_all_proto\nengine: duckdb\nsteps:\n  - name: fetch\n    op: http_fetch\n    with:\n      url: https://example.com/pkg.zip\n      out: build/pkg.zip\n  - name: unpack\n    op: archive_extract@1\n    with:\n      archive: build/pkg.zip\n      pattern: '.*\\.csv$'\n      dest: build/raw\n  - name: read_data\n    sql: models/01_read.sql\n",
        );

        let before_run = plan(&dir).expect("plan succeeds before run");
        assert_eq!(before_run.blocker(), None);
        assert_eq!(before_run.sources.len(), 1);
        assert_eq!(before_run.sources[0].fate, Fate::Reference);

        write_sized_file(&dir.join("build/raw/data.csv"), SEED_LIMIT + 1024);
        let after_run = plan(&dir).expect("plan succeeds after run");
        assert_eq!(after_run.blocker(), None);
        assert_eq!(after_run.sources.len(), 1);
    }

    #[test]
    fn operator_extension_and_input_file_and_file_size_bytes_copy_are_handled() {
        let temp = tempfile::tempdir().expect("tempdir");

        // `finetype_validate@1` referencing a local extension over SEED_LIMIT blocks sharing.
        let embed_dir = temp.path().join("embed_proto");
        write_file(&embed_dir.join("data/corpus.parquet"), b"small");
        write_file(&embed_dir.join("data/corpus.schema.json"), b"{}");
        write_sized_file(
            &embed_dir.join("subtoken.duckdb_extension"),
            SEED_LIMIT + 1024,
        );
        write_file(
            &embed_dir.join("arcform.yaml"),
            b"name: embed_proto\nengine: duckdb\nsteps:\n  - name: embed\n    op: finetype_validate@1\n    with:\n      parquet: data/corpus.parquet\n      schema: data/corpus.schema.json\n      extension: subtoken.duckdb_extension\n",
        );
        let embed_plan = plan(&embed_dir).expect("plan succeeds");
        assert_eq!(
            embed_plan.blocker(),
            Some("subtoken.duckdb_extension cannot travel.".to_string())
        );

        // `COPY ... TO 'build/out' (FILE_SIZE_BYTES '50MB')` read back as a glob does not block.
        let split_dir = temp.path().join("split_copy_proto");
        make_protocol(
            &split_dir,
            "split_copy_proto",
            "",
            &[
                (
                    "models/01_write.sql",
                    "COPY (SELECT 1 AS a) TO 'build/out' (FORMAT parquet, FILE_SIZE_BYTES '50MB');",
                ),
                (
                    "models/02_read.sql",
                    "SELECT * FROM read_parquet('build/out/*.parquet');",
                ),
            ],
        );
        let split_plan = plan(&split_dir).expect("plan succeeds");
        assert_eq!(split_plan.blocker(), None);
        assert!(split_plan.sources.is_empty());
    }

    #[test]
    fn describe_write_outputs_are_treated_as_produced_not_sources() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("describe_proto");
        write_file(
            &dir.join("models/01_orders.sql"),
            b"CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\n",
        );
        write_file(
            &dir.join("models/02_read_dict.sql"),
            b"SELECT * FROM read_json('build/orders.schema.json');\n",
        );
        write_file(
            &dir.join("arcform.yaml"),
            b"name: describe_proto\nengine: duckdb\nsteps:\n  - name: orders\n    sql: models/01_orders.sql\n  - name: describe\n    op: describe_write@1\n    with:\n      input: orders\n      dictionary: build/dictionary.md\n      schema: build/orders.schema.json\n      lineage: build/lineage.json\n  - name: read_schema\n    sql: models/02_read_dict.sql\n",
        );
        let describe_plan = plan(&dir).expect("plan succeeds");
        assert_eq!(describe_plan.blocker(), None);
        assert!(describe_plan.sources.is_empty());
    }

    #[test]
    fn statsforecast_surprise_and_find_topics_keys_are_classified_for_share() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().canonicalize().expect("canonical tempdir");

        // `statsforecast@1` with `model: ets` (an algorithm name, not a path)
        // classifies only its `input:` Parquet as a source.
        let sf_dir = root.join("sf_proto");
        write_file(&sf_dir.join("data/series.parquet"), b"small");
        write_file(
            &sf_dir.join("arcform.yaml"),
            b"name: sf_proto\nengine: duckdb\nsteps:\n  - name: fc\n    op: statsforecast@1\n    with:\n      input: data/series.parquet\n      time: ds\n      value: y\n      horizon: 3\n      model: ets\n      out: build/fc.parquet\n",
        );
        let sf_plan = plan(&sf_dir).expect("statsforecast plan succeeds");
        assert_eq!(sf_plan.blocker(), None);
        assert_eq!(sf_plan.sources.len(), 1);
        assert_eq!(sf_plan.sources[0].label, "data/series.parquet");
        assert_eq!(sf_plan.sources[0].fate, Fate::Travels);

        // `surprise@1` treats `ratings:` and `pairs:` as sources (travelling
        // inside, brought-in outside) and `predictions:` as produced.
        let outside_pairs = root.join("outside_pairs.parquet");
        write_file(&outside_pairs, b"pairs");
        let rec_dir = root.join("rec_proto");
        write_file(&rec_dir.join("data/ratings.parquet"), b"ratings");
        write_file(
            &rec_dir.join("models/read_preds.sql"),
            b"SELECT * FROM read_parquet('build/preds.parquet');\n",
        );
        write_file(
            &rec_dir.join("arcform.yaml"),
            format!(
                "name: rec_proto\nengine: duckdb\nsteps:\n  - name: rec\n    op: surprise@1\n    \
                 with:\n      ratings: data/ratings.parquet\n      pairs: {}\n      user: u\n      \
                 item: i\n      rating: r\n      out: build/top.parquet\n      \
                 predictions: build/preds.parquet\n  - name: read_preds\n    \
                 sql: models/read_preds.sql\n",
                outside_pairs.display()
            )
            .as_bytes(),
        );
        let rec_plan = plan(&rec_dir).expect("surprise plan succeeds");
        assert_eq!(rec_plan.blocker(), None);
        assert!(
            rec_plan
                .sources
                .iter()
                .any(|s| s.label == "data/ratings.parquet" && s.fate == Fate::Travels),
            "inside ratings travels: {:?}",
            rec_plan.sources
        );
        assert_eq!(
            rec_plan.to_bring_in().len(),
            1,
            "outside pairs is offered to bring in: {:?}",
            rec_plan.to_bring_in()
        );
        assert!(
            !rec_plan
                .sources
                .iter()
                .any(|s| s.label == "build/preds.parquet"),
            "predictions is produced, not a source: {:?}",
            rec_plan.sources
        );

        // `find_topics@1` records `weights:` as produced so a downstream step
        // reading it does not block sharing before a run.
        let ft_dir = root.join("ft_proto");
        write_file(&ft_dir.join("data/docs.parquet"), b"docs");
        write_file(
            &ft_dir.join("models/read_weights.sql"),
            b"SELECT * FROM read_parquet('build/weights.parquet');\n",
        );
        write_file(
            &ft_dir.join("arcform.yaml"),
            b"name: ft_proto\nengine: duckdb\nsteps:\n  - name: topics\n    op: find_topics@1\n    with:\n      input: data/docs.parquet\n      column: body\n      topics: 3\n      out: build/topics.parquet\n      weights: build/weights.parquet\n  - name: read_weights\n    sql: models/read_weights.sql\n",
        );
        let ft_plan = plan(&ft_dir).expect("find_topics plan succeeds");
        assert_eq!(ft_plan.blocker(), None);
        assert_eq!(ft_plan.sources.len(), 1);
        assert_eq!(ft_plan.sources[0].label, "data/docs.parquet");
        assert_eq!(ft_plan.sources[0].fate, Fate::Travels);
    }

    #[test]
    fn a_recommend_steps_ratings_and_pairs_travel_and_its_predictions_do_not() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("recommend_proto");
        write_file(&dir.join("data/ratings.parquet"), b"ratings");
        write_file(&dir.join("data/pairs.parquet"), b"pairs");
        write_file(&dir.join("build/predictions.parquet"), b"made by the step");
        write_file(
            &dir.join("arcform.yaml"),
            b"name: recommend_proto\nengine: duckdb\nsteps:\n  - name: recommend_items\n    op: surprise@1\n    with:\n      ratings: data/ratings.parquet\n      user: viewer\n      item: film\n      rating: stars\n      out: build/recommendations.parquet\n      pairs: data/pairs.parquet\n      predictions: build/predictions.parquet\n  - name: read_back\n    sql: models/read_back.sql\n",
        );
        write_file(
            &dir.join("models/read_back.sql"),
            b"CREATE OR REPLACE TABLE predicted AS FROM read_parquet('build/predictions.parquet');",
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        let mut travelling: Vec<&str> = result
            .sources
            .iter()
            .filter(|entry| entry.fate == Fate::Travels)
            .map(|entry| entry.label.as_str())
            .collect();
        travelling.sort_unstable();
        assert_eq!(travelling, ["data/pairs.parquet", "data/ratings.parquet"]);
        assert_eq!(result.sources.len(), 2, "sources: {:?}", result.sources);
    }

    #[test]
    fn a_forecast_steps_method_is_not_read_as_a_file_and_its_input_travels() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().canonicalize().expect("canonical tempdir");
        let forecasting = |name: &str, input: &str| {
            format!(
                "name: {name}\nengine: duckdb\nsteps:\n  - name: forecast\n    op: \
                 statsforecast@1\n    with:\n      input: {input}\n      series: store\n      \
                 time: week\n      value: sales\n      horizon: 4\n      model: \
                 seasonal_naive\n      out: build/forecast.parquet\n"
            )
        };

        // The method's name is no file, so it neither blocks sharing nor travels. A file in
        // the folder with the method's name is left alone too.
        let dir = root.join("forecast_proto");
        write_file(&dir.join("sales"), b"past values");
        write_file(&dir.join("seasonal_naive"), b"not a source");
        write_file(
            &dir.join("arcform.yaml"),
            forecasting("forecast_proto", "sales").as_bytes(),
        );
        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert_eq!(result.sources.len(), 1, "sources: {:?}", result.sources);
        assert_eq!(result.sources[0].label, "sales");
        assert_eq!(result.sources[0].fate, Fate::Travels);

        // An input outside the folder is brought in, and the step then names the copy and
        // keeps its method.
        let outside = root.join("shared/sales.parquet");
        write_file(&outside, b"past values");
        let outside_dir = root.join("outside_forecast_proto");
        write_file(
            &outside_dir.join("arcform.yaml"),
            forecasting("outside_forecast_proto", "../shared/sales.parquet").as_bytes(),
        );
        let before = plan(&outside_dir).expect("plan succeeds");
        assert_eq!(before.blocker(), None);
        let to_bring: Vec<PathBuf> = before
            .to_bring_in()
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        assert_eq!(to_bring, vec![outside]);
        bring_in(&outside_dir, &to_bring).expect("the file is brought in");
        assert!(outside_dir.join("data/sales.parquet").is_file());
        let rewritten =
            std::fs::read_to_string(outside_dir.join("arcform.yaml")).expect("the manifest");
        assert!(
            rewritten.contains("input: data/sales.parquet"),
            "{rewritten}"
        );
        assert!(rewritten.contains("model: seasonal_naive"), "{rewritten}");
    }

    #[test]
    fn a_recommend_steps_outside_ratings_and_pairs_are_brought_in() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().canonicalize().expect("canonical tempdir");
        let ratings = root.join("shared/ratings.parquet");
        let pairs = root.join("shared/pairs.parquet");
        write_file(&ratings, b"ratings");
        write_file(&pairs, b"pairs");
        let dir = root.join("recommend_proto");
        write_file(
            &dir.join("arcform.yaml"),
            b"name: recommend_proto\nengine: duckdb\nsteps:\n  - name: recommend_items\n    op: surprise@1\n    with:\n      ratings: ../shared/ratings.parquet\n      user: viewer\n      item: film\n      rating: stars\n      out: build/recommendations.parquet\n      pairs: ../shared/pairs.parquet\n      predictions: build/predictions.parquet\n",
        );
        let before = plan(&dir).expect("plan succeeds");
        assert_eq!(before.blocker(), None);
        let mut to_bring: Vec<PathBuf> = before
            .to_bring_in()
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        to_bring.sort();
        assert_eq!(to_bring, vec![pairs, ratings]);
        bring_in(&dir, &to_bring).expect("the files are brought in");
        let rewritten = std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest");
        assert!(
            rewritten.contains("ratings: data/ratings.parquet"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("pairs: data/pairs.parquet"),
            "{rewritten}"
        );
        assert!(
            rewritten.contains("predictions: build/predictions.parquet"),
            "{rewritten}"
        );
    }

    #[test]
    fn a_file_reader_steps_path_is_classified_archived_and_brought_in() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().canonicalize().expect("canonical tempdir");
        let reading = |name: &str, op: &str, path: &str| {
            format!(
                "name: {name}\nengine: duckdb\nsteps:\n  - name: read_file\n    op: {op}\n    \
                 with:\n      path: {path}\n      output: rows\n"
            )
        };

        // A file inside the folder travels, and the archive's entries hold it.
        let inside_dir = root.join("inside_proto");
        write_file(&inside_dir.join("docs/report.pdf"), b"%PDF-1.4\n");
        write_file(
            &inside_dir.join("arcform.yaml"),
            reading("inside_proto", "pdf_read@1", "docs/report.pdf").as_bytes(),
        );
        let inside_plan = plan(&inside_dir).expect("plan succeeds");
        assert_eq!(inside_plan.blocker(), None);
        assert_eq!(inside_plan.sources.len(), 1, "{:?}", inside_plan.sources);
        assert_eq!(inside_plan.sources[0].label, "docs/report.pdf");
        assert_eq!(inside_plan.sources[0].fate, Fate::Travels);
        let loaded = arc::spec::Manifest::load(&inside_dir).expect("the manifest loads");
        let excluded = collect_excluded_paths(&inside_dir, &loaded);
        let mut entries = ArchiveEntries::new();
        collect_archive_entries(&inside_dir, &loaded, &inside_plan, &excluded, &mut entries)
            .expect("the archive's entries are listed");
        assert!(entries.by_rel.contains_key(Path::new("docs/report.pdf")));

        // A file that is not there blocks sharing, and so does one over the limit.
        let missing_dir = root.join("missing_proto");
        write_file(
            &missing_dir.join("arcform.yaml"),
            reading("missing_proto", "evtx_read@1", "logs/system.evtx").as_bytes(),
        );
        assert_eq!(
            plan(&missing_dir).expect("plan succeeds").blocker(),
            Some("logs/system.evtx cannot be found.".to_string())
        );
        let large_dir = root.join("large_proto");
        write_sized_file(&large_dir.join("data/survey.sav"), SEED_LIMIT + 1);
        write_file(
            &large_dir.join("arcform.yaml"),
            reading("large_proto", "statistics_read@1", "data/survey.sav").as_bytes(),
        );
        assert_eq!(
            plan(&large_dir).expect("plan succeeds").blocker(),
            Some("data/survey.sav cannot travel.".to_string())
        );

        // A file outside the folder is brought in, and the step then names the copy.
        let outside = root.join("shared/report.pdf");
        write_file(&outside, b"%PDF-1.4\n");
        let outside_dir = root.join("outside_proto");
        write_file(
            &outside_dir.join("arcform.yaml"),
            reading("outside_proto", "pdf_read@1", "../shared/report.pdf").as_bytes(),
        );
        let before = plan(&outside_dir).expect("plan succeeds");
        assert_eq!(before.blocker(), None);
        let to_bring: Vec<PathBuf> = before
            .to_bring_in()
            .iter()
            .filter_map(|s| s.path.clone())
            .collect();
        assert_eq!(to_bring, vec![outside]);
        bring_in(&outside_dir, &to_bring).expect("the file is brought in");

        assert!(outside_dir.join("data/report.pdf").is_file());
        let rewritten =
            std::fs::read_to_string(outside_dir.join("arcform.yaml")).expect("the manifest");
        assert!(rewritten.contains("path: data/report.pdf"), "{rewritten}");
        let after = plan(&outside_dir).expect("plan succeeds");
        assert_eq!(after.blocker(), None);
        assert_eq!(after.sources.len(), 1, "{:?}", after.sources);
        assert_eq!(after.sources[0].label, "data/report.pdf");
        assert_eq!(after.sources[0].fate, Fate::Travels);
    }

    #[test]
    fn parquet_export_schema_qualified_table_and_env_postgres_attach_do_not_block() {
        let temp = tempfile::tempdir().expect("tempdir");

        // `parquet_export@1` with a schema-qualified table name (`silver.orders`).
        let export_dir = temp.path().join("parquet_export_proto");
        write_file(
            &export_dir.join("arcform.yaml"),
            b"name: parquet_export_proto\nengine: duckdb\nsteps:\n  - name: export\n    op: parquet_export@1\n    with:\n      input: silver.orders\n      dest: build/orders.parquet\n",
        );
        let export_plan = plan(&export_dir).expect("plan succeeds");
        assert_eq!(export_plan.blocker(), None);
        assert!(export_plan.sources.is_empty());

        // So does another operator whose `input:` is a table, even beside a file of that name:
        // the table is not a source.
        for (op, rest) in [
            ("analyse_text", "output: gold.reviews\n      column: body\n"),
            ("stata_write", "dest: build/reviews.dta\n"),
            (
                "google_sheets_write",
                "spreadsheet: book\n      sheet: reviews\n      credentials_env: SHEETS_KEY\n",
            ),
        ] {
            let dir = temp.path().join(format!("{op}_proto"));
            write_file(&dir.join("silver.reviews"), b"a file of the table's name");
            write_file(
                &dir.join("arcform.yaml"),
                format!(
                    "name: {op}_proto\nengine: duckdb\nsteps:\n  - name: step\n    op: \
                     {op}@1\n    with:\n      input: silver.reviews\n      {rest}"
                )
                .as_bytes(),
            );
            let table_plan = plan(&dir).expect("plan succeeds");
            assert_eq!(table_plan.blocker(), None, "{op}");
            assert!(
                table_plan.sources.is_empty(),
                "{op}: {:?}",
                table_plan.sources
            );
        }

        // `ATTACH '' AS pg (TYPE postgres)` uses environment variables and gets a readable label.
        let pg_dir = temp.path().join("pg_env_proto");
        make_protocol(
            &pg_dir,
            "pg_env_proto",
            "",
            &[(
                "models/01_pg.sql",
                "ATTACH '' AS pg (TYPE postgres, READ_ONLY);\nSELECT * FROM pg.orders;",
            )],
        );
        let pg_plan = plan(&pg_dir).expect("plan succeeds");
        assert_eq!(pg_plan.blocker(), None);
        assert_eq!(pg_plan.sources.len(), 1);
        assert_eq!(pg_plan.sources[0].label, "postgres (from environment)");
        assert_eq!(pg_plan.sources[0].fate, Fate::Reference);
    }

    #[test]
    fn bare_load_extension_names_are_not_treated_as_missing_files() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("ext_proto");
        make_protocol(
            &dir,
            "ext_proto",
            "",
            &[(
                "models/01_ext.sql",
                "LOAD 'spatial'; LOAD 'httpfs'; SELECT 1;",
            )],
        );

        let result = plan(&dir).expect("plan succeeds");
        assert_eq!(result.blocker(), None);
        assert!(result.sources.is_empty());
    }

    #[test]
    fn sql_source_literals_skips_options_outputs_and_expression_from() {
        let sql = "\
            SELECT TRIM(' ' FROM 'abc'), * \
            FROM read_xlsx('data/book.xlsx', sheet = 'Year 2009-2010', all_varchar = true) \
            JOIN read_parquet(['a.parquet', 'b.parquet'], hive_partitioning = true) USING (id) \
            JOIN sqlite_scan('local.sqlite', 'orders') USING (id) \
            WHERE name IS NOT DISTINCT FROM 'other'; \
            COPY results TO 'exports/out.csv'; \
            EXPORT DATABASE 'exports/dump'; \
            IMPORT DATABASE 'data/seed_dump';";
        assert_eq!(
            sql_source_literals(sql),
            vec![
                "data/book.xlsx",
                "a.parquet",
                "b.parquet",
                "local.sqlite",
                "data/seed_dump",
            ]
        );
    }

    #[test]
    fn archive_top_name_keeps_spaced_unicode_folder_matching_manifest() {
        assert_eq!(
            archive_top_name("ventes__t__2026", Path::new("/tmp/Ventes été 2026")),
            "Ventes été 2026"
        );
        assert_eq!(archive_top_name("sales", Path::new("/tmp/source")), "sales");
        assert_eq!(
            archive_top_name("", Path::new("/tmp/Ventes été 2026")),
            "Ventes été 2026"
        );
    }

    #[test]
    fn collect_declared_secret_vars_falls_back_when_operator_discovery_errors() {
        let manifest: arc::spec::Manifest = serde_yaml::from_str(
            "\
name: future_op
engine: duckdb
secrets:
  api:
    type: bearer
    env:
      token: FUTURE_TOKEN
steps:
  - name: mystery
    op: future_custom_op@99
    with:
      out: build/out.parquet
  - name: notify_step
    command: echo ok
    secrets:
      - HOOK_TOKEN
",
        )
        .expect("deserialise manifest");
        assert!(
            arc::spec::required_secrets(&manifest).is_err(),
            "test must exercise the fallback when required_secrets returns Err"
        );
        let vars = collect_declared_secret_vars(&manifest);
        assert_eq!(vars, vec!["FUTURE_TOKEN", "HOOK_TOKEN"]);
    }
}
