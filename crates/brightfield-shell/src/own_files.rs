//! The Protocol folder an analyst's own files are written as: one arc load step per table, the
//! raw tables those steps make, a FineType profile of them, and one Frictionless data package per
//! source file.
//!
//! The load steps read the files where they are, by absolute path, so nothing the analyst gave is
//! copied or moved. The Protocol is made in the Protocols folder ([`crate::protocols_dir::root`]),
//! in a folder of its own per open, named after the first source.
//!
//! The profile is a Parquet snapshot of each raw table (lineage columns left out), read through
//! the engine's profiler as any opened file is, and it is kept in a `.profile` folder inside the
//! Protocol so nothing later mistakes it for data the analyst gave. The data packages are the
//! boundary file the model is built from; FineType will write them once it can.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use brightfield_engine::sources::{self, Reader, SourceSet, SourceTable};
use brightfield_engine::{ColumnProfile, Engine, LoadOptions, ProfileOutcome, SourceProfile};
// The lineage columns every raw table carries describe where a row came from, not what it holds,
// so neither the profile nor the data packages list them.
use brightfield_ossie::{Model, LINEAGE};
use brightfield_protocol::silver::{cast_expr, failed_sql, silver_sql, FinetypeTransforms};
use brightfield_spec::analysis::analyse_spec;
use brightfield_spec::{parse_spec, Format};
use serde_json::{json, Value};

use crate::discovery::MODEL_FILE;
use crate::protocols_dir;
use crate::run::{Finished, Runner};
use crate::starts;

/// The folder under `<datasets>/protocols/` that holds the Protocols made from an analyst's own
/// files.
pub const OWN_DIR: &str = "own";

/// Where the raw tables' Parquet snapshots are kept inside the Protocol folder.
const PROFILE_DIR: &str = ".profile";

/// The file in the Protocol folder recording the tables the open found and the files it passed
/// over, so the folder can be opened again ([`reopen`]) without finding them afresh.
pub(crate) const SOURCES_FILE: &str = ".sources.json";

/// The name prefixes of the silver steps and the files holding their SQL.
const SILVER_STEP: &str = "silver_";
const FAILED_STEP: &str = "failed_";
const SILVER_FILE: &str = "02_silver_";
const FAILED_FILE: &str = "02_failed_";

/// Message returned by a cancelled `open-protocol` worker stage during window
/// teardown; never shown to an analyst because the window is already dropping.
pub(crate) const OPEN_CANCELLED: &str = "Opening this Protocol was cancelled.";

/// Cancellation token shared between [`crate::window::MeridianApp::drop`] and
/// an `open-protocol` worker thread.
///
/// Signalling it stops the worker between stages, kills and reaps any
/// in-flight `arc` preview child, and interrupts any active DuckDB query so
/// the worker leaves DuckDB promptly and can be joined before process exit.
#[derive(Clone, Default)]
pub(crate) struct OpenCancel {
    cancelled: Arc<AtomicBool>,
    interrupt: Arc<Mutex<Option<Arc<duckdb::InterruptHandle>>>>,
    reload: Arc<Mutex<Option<crate::protocol_panels::ReloadCancel>>>,
}

impl OpenCancel {
    /// Request cancellation and interrupt any DuckDB query or panel reload
    /// currently attached.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.interrupt_active();
    }

    /// Re-signal any currently attached DuckDB interrupt handle or panel reload
    /// token. Calling this periodically while joining a cancelled worker covers
    /// DuckDB clearing its interrupted flag at the start of each new statement.
    pub(crate) fn interrupt_active(&self) {
        if let Some(handle) = self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            handle.interrupt();
        }
        if let Some(reload) = self
            .reload
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            reload.cancel();
        }
    }

    /// Whether teardown cancellation has been requested.
    #[must_use]
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Underlying stop flag for subprocess helpers that do not touch DuckDB.
    #[must_use]
    pub(crate) fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }

    /// Shared handle to the underlying stop flag for sibling cancellation
    /// tokens such as [`crate::discovery::Cancel`].
    #[must_use]
    pub(crate) fn shared_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    /// Register `handle` to be interrupted if cancellation is requested while
    /// the returned guard lives. If already cancelled, interrupts immediately.
    pub(crate) fn attach(&self, handle: Arc<duckdb::InterruptHandle>) -> ClearOpenInterrupt<'_> {
        *self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&handle));
        if self.is_cancelled() {
            handle.interrupt();
        }
        ClearOpenInterrupt(self)
    }

    /// Register a panel-reload cancellation token so teardown cancellation
    /// propagates to [`crate::protocol_panels::load_in`].
    pub(crate) fn attach_reload(
        &self,
        reload: crate::protocol_panels::ReloadCancel,
    ) -> ClearOpenReload<'_> {
        *self.reload.lock().unwrap_or_else(PoisonError::into_inner) = Some(reload.clone());
        if self.is_cancelled() {
            reload.cancel();
        }
        ClearOpenReload(self)
    }

    fn clear(&self) {
        *self
            .interrupt
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn clear_reload(&self) {
        *self.reload.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub(crate) struct ClearOpenInterrupt<'a>(&'a OpenCancel);

impl Drop for ClearOpenInterrupt<'_> {
    fn drop(&mut self) {
        self.0.clear();
    }
}

pub(crate) struct ClearOpenReload<'a>(&'a OpenCancel);

impl Drop for ClearOpenReload<'_> {
    fn drop(&mut self) {
        self.0.clear_reload();
    }
}

/// An analyst's own files written as a Protocol.
#[derive(Debug, Clone)]
pub struct OwnProtocol {
    /// The Protocol folder.
    pub dir: PathBuf,
    /// The tables found in what was opened.
    pub sources: SourceSet,
    /// One profile per table, in table order; empty until [`profile`] has run.
    pub profiles: Vec<SourceProfile>,
}

/// Make the Protocol folder for `opened` (a folder, workbook or database file): its
/// `arcform.yaml` and one load step per table, reading the files where they are.
///
/// # Errors
///
/// The reason when nothing in `opened` can be read, or the folder cannot be written.
pub fn create(opened: &Path) -> Result<OwnProtocol, String> {
    create_in(&protocols_dir::new_protocol_parent(), opened)
}

/// [`create`], making the Protocol folder in `parent` rather than in the Protocols folder.
///
/// # Errors
///
/// The reason when nothing in `opened` can be read, or the folder cannot be written.
pub fn create_in(parent: &Path, opened: &Path) -> Result<OwnProtocol, String> {
    create_of(parent, opened, sources::discover(opened)?)
}

/// [`create_in`], for a Protocol Brightfield makes to read for itself and then removes, such as
/// the sources browser's preview of a folder's joins. It is not recorded in the trust store:
/// it is not a Protocol Brightfield made for the analyst, and the record would outlive its folder
/// (`a_folder_preview_writes_no_trust_record`).
///
/// # Errors
///
/// As [`create_in`].
pub fn create_scratch_in(parent: &Path, opened: &Path) -> Result<OwnProtocol, String> {
    write_of(parent, opened, sources::discover(opened)?)
}

/// Make one Protocol folder in the Protocols folder for the paths in `opened` together, named
/// after the first: what one gesture handed over at once, as [`create`] does for one path. The
/// paths `refused` before discovery are recorded as skipped with their reasons.
///
/// # Errors
///
/// The reason when `opened` is empty, nothing in it can be read, or the folder cannot be written.
pub fn create_all(
    opened: &[std::path::PathBuf],
    refused: Vec<(std::path::PathBuf, String)>,
) -> Result<OwnProtocol, String> {
    create_all_named(opened, None, refused)
}

/// [`create_all`], naming the new Protocol after `name_as` when given (such as
/// the dropped or opened folder whose files were ticked) rather than the first
/// file in `opened`.
///
/// # Errors
///
/// As [`create_all`].
pub(crate) fn create_all_named(
    opened: &[std::path::PathBuf],
    name_as: Option<&Path>,
    refused: Vec<(std::path::PathBuf, String)>,
) -> Result<OwnProtocol, String> {
    let first = opened.first().ok_or("nothing was given to open")?;
    let mut found = sources::discover_all(opened)?;
    found.skipped.extend(refused);
    create_of(
        &protocols_dir::new_protocol_parent(),
        name_as.unwrap_or(first),
        found,
    )
}

/// The Protocol folder for `sources`, in `parent`, named after `named`, recorded in the trust
/// store as one Brightfield made.
fn create_of(parent: &Path, named: &Path, sources: SourceSet) -> Result<OwnProtocol, String> {
    let made = write_of(parent, named, sources)?;
    record_made(&made.dir);
    Ok(made)
}

/// The Protocol folder for `sources`, in `parent`, named after `named`, with no trust record.
fn write_of(parent: &Path, named: &Path, sources: SourceSet) -> Result<OwnProtocol, String> {
    if sources.tables.is_empty() {
        return Err(format!(
            "{}: no tables Brightfield can read{}",
            named.display(),
            skipped_note(&sources)
        ));
    }
    let (dir, name) = protocols_dir::claim(parent, &slug_of(named)).map_err(|e| e.to_string())?;

    // A folder half written is taken away again, as `create_empty` takes its own.
    let written = (|| -> Result<(), String> {
        let models = dir.join("models");
        std::fs::create_dir(&models).map_err(|e| format!("{}: {e}", models.display()))?;
        let proto_name = crate::one_step::protocol_name(&name);
        let mut manifest = format!("name: {proto_name}\nengine: duckdb\nsteps:\n");
        for table in &sources.tables {
            let step = load_step(&table.name);
            let file = format!("models/01_{step}.sql");
            let sql = format!("{}\n", sources::load_sql(table, &dir));
            std::fs::write(dir.join(&file), sql).map_err(|e| step_file_error(&dir, &file, &e))?;
            let _ = writeln!(
                manifest,
                "  - name: {step}\n    sql: {file}\n    stage: acquire\n    group: {}\n    tags:\n      - plumbing",
                quoted_yaml(&format!("ingest/{}", table.name))
            );
            let _ = writeln!(manifest, "    produces:\n      - raw_{}", table.name);
        }
        let path = dir.join("arcform.yaml");
        std::fs::write(&path, manifest).map_err(|e| format!("{}: {e}", path.display()))?;
        write_sources(&dir, &sources)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(OwnProtocol {
        dir,
        sources,
        profiles: Vec::new(),
    })
}

/// Record the Protocol Brightfield has just made in `dir` as trusted, wherever it was made: it
/// runs without the restriction a Protocol from elsewhere opens under ([`crate::trust`]). A store
/// that cannot be written is said on stderr, and the Protocol then opens restricted, which asks
/// before anything runs rather than running something unrecorded.
fn record_made(dir: &Path) {
    if let Err(e) = crate::trust::Store::current().trust(dir) {
        eprintln!(
            "warning: {}: not recorded as a Protocol Brightfield made: {e}",
            dir.display()
        );
    }
}

/// The name New Protocol gives the Protocol it makes, before a source names it: `Untitled`, then
/// `Untitled-2` and so on in the same folder.
pub const UNTITLED: &str = "Untitled";

/// The file in a Protocol folder that records the name New Protocol gave it, while nobody has
/// named it since. The first source names the Protocol after itself while this is there and the
/// folder still has that name, so whether the analyst named it is decided by what happened to the
/// folder, not by whether its name looks like one Brightfield gives: an analyst who renames a
/// Protocol to `Untitled` keeps that name
/// (`a_renamed_untitled_keeps_its_name_when_a_source_is_added` in `tests/new_protocol.rs`). A
/// rename takes it away ([`crate::rename::rename_with`]).
pub(crate) const UNTITLED_FILE: &str = ".untitled";

/// A join the analyst accepted between two sources, each side a table and one of its columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedJoin {
    /// The table and column the join reads from, the side with many rows to each of the other's.
    pub left: (String, String),
    /// The table and column it finds a row of for each.
    pub right: (String, String),
}

/// Make an empty Protocol in `parent`, as New Protocol does: a folder named [`UNTITLED`] (or
/// `Untitled-2` and so on when that is taken), an `arcform.yaml` with no steps, and a record of
/// no sources, so it opens again as the empty Protocol it is. Sources are added with
/// [`add_source`].
///
/// # Errors
///
/// The reason the folder could not be claimed, such as the system refusing a write in `parent`,
/// or a file in it not written; a folder half written is taken away again.
pub fn create_empty(parent: &Path) -> Result<OwnProtocol, String> {
    let (dir, name) = protocols_dir::claim(parent, UNTITLED).map_err(|e| match e {
        protocols_dir::ClaimError::Refused(parent) => format!(
            "Brightfield cannot create a Protocol in {}. {}, then choose New Protocol again.",
            parent.display(),
            protocols_dir::how_to_allow(cfg!(target_os = "macos"))
        ),
        protocols_dir::ClaimError::Io(message) => message,
    })?;
    let written = (|| -> Result<(), String> {
        let models = dir.join("models");
        std::fs::create_dir(&models).map_err(|e| format!("{}: {e}", models.display()))?;
        let path = dir.join("arcform.yaml");
        let proto_name = crate::one_step::protocol_name(&name);
        std::fs::write(
            &path,
            format!("name: {proto_name}\nengine: duckdb\nsteps: []\n"),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        write_sources(&dir, &SourceSet::default())?;
        let marker = dir.join(UNTITLED_FILE);
        std::fs::write(&marker, format!("{name}\n"))
            .map_err(|e| format!("{}: {e}", marker.display()))
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    record_made(&dir);
    Ok(OwnProtocol {
        dir,
        sources: SourceSet::default(),
        profiles: Vec::new(),
    })
}

/// Whether the Protocol in `dir` still has the name New Protocol gave it, nobody having named it
/// since: see `UNTITLED_FILE`.
#[must_use]
pub fn still_untitled(dir: &Path) -> bool {
    let Ok(given) = std::fs::read_to_string(dir.join(UNTITLED_FILE)) else {
        return false;
    };
    dir.file_name()
        .is_some_and(|n| n.to_string_lossy() == given.trim())
}

/// The empty Protocol `path` names, when it names one: the folder itself or its `arcform.yaml`,
/// holding a record of its sources that names no table ([`own_kind`]).
#[must_use]
pub fn empty_protocol_dir(path: &Path) -> Option<PathBuf> {
    own_kind(path).and_then(|(dir, kind)| (kind == OwnKind::Empty).then_some(dir))
}

/// Add what `path` holds (a data file, a folder, a workbook or a database) to the Protocol `p` as
/// more sources, with the join the analyst accepted in `joins` written into its model, run by this
/// binary. See [`add_sources_with`].
///
/// # Errors
///
/// As [`add_sources_with`], and a binary that cannot say where it is.
pub fn add_source(p: &mut OwnProtocol, path: &Path, joins: &[AcceptedJoin]) -> Result<(), String> {
    let runner = Runner::this_binary().ok_or("Brightfield cannot run Protocols in this window.")?;
    add_source_with(
        p,
        path,
        joins,
        &runner,
        &crate::discovery::Dovetail::new(&runner),
    )
    .map(|_| ())
}

/// [`add_sources_with`] for one path.
///
/// # Errors
///
/// As [`add_sources_with`].
pub fn add_source_with(
    p: &mut OwnProtocol,
    path: &Path,
    joins: &[AcceptedJoin],
    runner: &Runner,
    discovery: &dyn crate::discovery::Discovery,
) -> Result<Added, String> {
    add_sources_with(p, &[path.to_path_buf()], joins, runner, discovery)
}

/// Add what `paths` hold to the Protocol `p` as more sources, together, kept at once: nothing
/// waits for a save. Answers what is left to say of a rename the add made, or could not make
/// ([`Added`]).
///
/// `p`'s sources are read again from its folder first, so a `p` held since an earlier add is not
/// added to as it was. The tables `paths` hold are appended to its tables with a load step each,
/// after its other loads, and the record of its sources is written again. A table whose name one
/// of `p`'s already has, or would make, or that names a step already in its manifest, such as the
/// bundled `countries` a map added, takes `_2` and so on, so no table has two steps making it
/// (`a_source_named_like_the_bundled_countries_takes_another_name`). The Protocol is run with
/// `runner` to load and profile them, and the run is marked a preview, so the door does not say
/// the Protocol has been run. With two tables or more, `discovery` finds the model again over all of them,
/// keeping what the analyst decided in the model on disk, `joins` are written into it as the
/// analyst's, and it is written; one table has nothing to relate and has no model. The silver
/// steps are written for the model and the Protocol run again.
///
/// A table `joins` names by the name one of `paths`' tables was found under is that table, under
/// the name the add gives it: a folder's `customers` that takes `customers_2` beside the
/// Protocol's own `customers` is joined as `customers_2`
/// (`an_accepted_join_names_the_table_the_add_makes` in `tests/sources_browser_view.rs`). A name
/// none of `paths`' tables was found under names one of the Protocol's tables.
///
/// Once that has gone through, the first sources added to a Protocol New Protocol made, which
/// nobody has named since ([`still_untitled`]), name it after the first of `paths`, renaming its
/// folder ([`crate::rename::rename_claiming`]) and taking `-2` and so on when the name is taken,
/// as a Protocol made from that source would
/// (`a_failed_first_add_leaves_it_untitled_and_a_later_add_names_it` in `tests/new_protocol.rs`).
/// A rename that fails leaves the sources added and says why in [`Added::not_named`].
///
/// # Errors
///
/// The reason `paths` hold no table Brightfield reads, or a step of the add failed. When a step
/// fails, the files the add may write in the folder are put back as they were, and those it made
/// are taken away (see `FilesBefore`), so the Protocol opens as the kind it was before
/// (`a_failed_add_puts_a_one_source_protocol_back` in `tests/new_protocol.rs`).
pub fn add_sources_with(
    p: &mut OwnProtocol,
    paths: &[PathBuf],
    joins: &[AcceptedJoin],
    runner: &Runner,
    discovery: &dyn crate::discovery::Discovery,
) -> Result<Added, String> {
    add_sources_named_with(p, paths, joins, None, runner, discovery)
}

/// [`add_sources_with`], naming an untitled Protocol after `name_as` when given
/// (such as the dropped folder whose files were ticked) rather than the first
/// path in `paths`.
///
/// # Errors
///
/// As [`add_sources_with`].
pub(crate) fn add_sources_named_with(
    p: &mut OwnProtocol,
    paths: &[PathBuf],
    joins: &[AcceptedJoin],
    name_as: Option<&Path>,
    runner: &Runner,
    discovery: &dyn crate::discovery::Discovery,
) -> Result<Added, String> {
    add_sources_named_with_cancel(p, paths, joins, name_as, runner, discovery, None)
}

/// [`add_sources_named_with`], stopping early and restoring `FilesBefore` when
/// `cancel` is signalled on window teardown.
pub(crate) fn add_sources_named_with_cancel(
    p: &mut OwnProtocol,
    paths: &[PathBuf],
    joins: &[AcceptedJoin],
    name_as: Option<&Path>,
    runner: &Runner,
    discovery: &dyn crate::discovery::Discovery,
    cancel: Option<&OpenCancel>,
) -> Result<Added, String> {
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let first = paths.first().ok_or("Nothing was given to add.")?;
    // In the managed edition a source no grant covers is refused before anything is read; the
    // window asks for its folder before it gets here.
    let ungranted = crate::grants::store().needs(paths);
    if !ungranted.is_empty() {
        return Err(source_needs_access(&ungranted));
    }
    p.sources = read_sources(&p.dir)?;
    let mut found = sources::discover_all(paths)?;
    if found.tables.is_empty() {
        return Err(format!(
            "{}: no tables Brightfield can read{}",
            first.display(),
            skipped_note(&found)
        ));
    }
    let mut taken: HashSet<String> = p
        .sources
        .tables
        .iter()
        .flat_map(|t| derived_names(&t.name))
        .chain(step_names(&p.dir))
        .collect();
    // The joins name `paths`' tables as they were found, before a clash renamed them, as the
    // sources browser's canvas proposed them: each such name is read as the table the add makes.
    let mut renamed: HashMap<String, String> = HashMap::new();
    for table in &mut found.tables {
        let found_as = table.name.clone();
        table.name = unclashed(&table.name, &mut taken);
        renamed.insert(found_as, table.name.clone());
    }
    let joins: Vec<AcceptedJoin> = joins
        .iter()
        .map(|join| {
            let side = |(table, column): &(String, String)| {
                let table = renamed.get(table).unwrap_or(table).clone();
                (table, column.clone())
            };
            AcceptedJoin {
                left: side(&join.left),
                right: side(&join.right),
            }
        })
        .collect();
    let untitled = p.sources.tables.is_empty() && still_untitled(&p.dir);

    let before = FilesBefore::take(&p.dir)?;
    let mut next = p.clone();
    next.profiles.clear();
    next.sources.tables.extend(found.tables.iter().cloned());
    next.sources.skipped.extend(found.skipped);
    let added = (|| -> Result<(), String> {
        let manifest_path = next.dir.join("arcform.yaml");
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let mut manifest: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        let map = manifest
            .as_mapping_mut()
            .ok_or_else(|| format!("{}: not a manifest", manifest_path.display()))?;
        if !map.get("steps").is_some_and(serde_yaml::Value::is_sequence) {
            map.insert("steps".into(), serde_yaml::Value::Sequence(Vec::new()));
        }
        let steps = map
            .get_mut("steps")
            .and_then(serde_yaml::Value::as_sequence_mut)
            .expect("made a sequence above");
        let loads = load_steps(p);
        let after = steps
            .iter()
            .rposition(|s| is_load(s, &loads))
            .map_or(0, |i| i + 1);
        for (at, table) in (after..).zip(&found.tables) {
            let step = load_step(&table.name);
            let file = format!("models/01_{step}.sql");
            let sql = format!("{}\n", sources::load_sql(table, &next.dir));
            let to = next.dir.join(&file);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&to, sql).map_err(|e| step_file_error(&next.dir, &file, &e))?;
            steps.insert(
                at,
                ingest_step_mapping(&step, &file, &table.name, &format!("raw_{}", table.name))?,
            );
        }
        let out = serde_yaml::to_string(&manifest).map_err(|e| e.to_string())?;
        std::fs::write(&manifest_path, out)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        write_sources(&next.dir, &next.sources)?;

        run_loads_cancellable(&next, runner, cancel)?;
        profile_with_cancel(&mut next, &LoadOptions::packaged(), cancel)?;
        if cancel.is_some_and(OpenCancel::is_cancelled) {
            return Err(OPEN_CANCELLED.to_string());
        }
        write_packages(&next)?;
        let stand_in = crate::discovery::StandIn;
        let model = if next.sources.tables.len() > 1 {
            // When dovetail's sample pass fails, the tables are still added, each unclear with no
            // joins but those accepted, as an open of several tables does.
            let sample = match cancel {
                Some(c) => crate::discovery::sample_pass_unless_cancelled(
                    discovery,
                    &next,
                    &crate::discovery::Cancel::from_flag(c.shared_flag()),
                ),
                None => crate::discovery::sample_pass(discovery, &next),
            };
            if cancel.is_some_and(OpenCancel::is_cancelled) {
                return Err(OPEN_CANCELLED.to_string());
            }
            let mut model = sample.or_else(|e| {
                eprintln!("dovetail's sample pass failed, so the tables are added unclear: {e}");
                crate::discovery::sample_pass(&stand_in, &next)
            })?;
            for join in &joins {
                model = accept_join_if_present(&model, join)?;
            }
            // The types chosen while the Protocol had one table are in its
            // data package, whether or not it had a model file (a join to the
            // country table makes one), and are the model file's from here.
            if p.sources.tables.len() == 1 {
                crate::data_file::keep_chosen_types(&next.dir, &mut model);
            }
            crate::discovery::write_model_file(&next.dir, &brightfield_ossie::write(&model))?;
            model
        } else {
            crate::discovery::sample_pass(&stand_in, &next)?
        };
        if cancel.is_some_and(OpenCancel::is_cancelled) {
            return Err(OPEN_CANCELLED.to_string());
        }
        write_silver(&next, &model)?;
        drop_unmade_silver(&next, &model)?;
        run_loads_cancellable(&next, runner, cancel)
    })();
    if let Err(e) = added {
        before.restore();
        return Err(e);
    }
    before.discard();

    let mut added = Added::default();
    if untitled {
        let was = std::path::absolute(&next.dir).unwrap_or_else(|_| next.dir.clone());
        let was_canonical = next.dir.canonicalize().ok();
        match crate::rename::rename_claiming(&next.dir, &slug_of(name_as.unwrap_or(first))) {
            Ok(moved) => {
                next.dir = moved.to;
                reroot_sources(&mut next.sources, &was, was_canonical.as_deref(), &next.dir);
                added.warnings = moved.warnings;
            }
            Err(e) => added.not_named = Some(e),
        }
    }
    // The Protocol has a source, so it is no longer waiting for one to name it.
    let _ = std::fs::remove_file(next.dir.join(UNTITLED_FILE));
    *p = next;
    Ok(added)
}

/// Re-root `path` into `to` when it is an absolute path inside `was` (given in its absolute form
/// and, where the folder existed before the move, its canonical form). Paths outside the folder
/// are left alone.
pub(crate) fn reroot_path(
    path: &Path,
    was: &Path,
    was_canonical: Option<&Path>,
    to: &Path,
) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let inside = path
        .strip_prefix(was)
        .ok()
        .or_else(|| was_canonical.and_then(|c| path.strip_prefix(c).ok()))
        .or_else(|| {
            // On macOS `/var` and `/tmp` link into `/private`, so a path written before
            // canonicalising may lack the `/private` prefix that `was_canonical` carries.
            let bare = was_canonical?.strip_prefix("/private").ok()?;
            path.strip_prefix(Path::new("/").join(bare)).ok()
        })?;
    Some(to.join(inside))
}

/// Re-root every source file and skipped path inside `was` into `to`, leaving paths outside the
/// old folder untouched.
fn reroot_sources(sources: &mut SourceSet, was: &Path, was_canonical: Option<&Path>, to: &Path) {
    for table in &mut sources.tables {
        if let Some(moved) = reroot_path(&table.file, was, was_canonical, to) {
            table.file = moved;
        }
    }
    for (path, _) in &mut sources.skipped {
        if let Some(moved) = reroot_path(path, was, was_canonical, to) {
            *path = moved;
        }
    }
}

/// What an add that went through left to say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// What did not follow the folder when the first sources renamed it, each in a sentence, as
    /// a rename's warnings say it.
    pub warnings: Vec<String>,
    /// Why the folder kept the name New Protocol gave it, when the first sources could not rename
    /// it after themselves. The sources are added all the same.
    pub not_named: Option<String>,
}

/// The files an add may write in a Protocol folder, as they were before it, so a failed add puts
/// the folder back: the manifest, the record of sources, the model file and the Untitled record
/// byte for byte, whether or not they read as what they should, and every file under `models/` and
/// `packages/`, with any file made there since taken away. The profile's snapshots, which may be
/// large, are not read: their folder is set aside under another name and put back.
pub(crate) struct FilesBefore {
    dir: PathBuf,
    files: Vec<(PathBuf, Vec<u8>)>,
    /// The folders under `models/` and `packages/`, and those two, that were there: any other
    /// left empty by the putting back was made by the add, and goes.
    folders: HashSet<PathBuf>,
    profile: ProfileBefore,
}

/// What became of the profile's folder while its Protocol's files are written.
enum ProfileBefore {
    /// It was left where it is, and stays as it is.
    Left,
    /// It was set aside under this name, or there was none.
    Aside(Option<PathBuf>),
}

/// The files at the top of the folder an add may write.
const ADD_WRITES_FILES: [&str; 4] = ["arcform.yaml", SOURCES_FILE, MODEL_FILE, UNTITLED_FILE];

/// The folders an add may write files in, read whole.
const ADD_WRITES_FOLDERS: [&str; 2] = ["models", "packages"];

/// Run `write`, which writes files of the Protocol in `dir`, and put them back as they were when it
/// fails. Answers with the files as they were, for a caller whose next step may fail too.
pub(crate) fn put_back_on_failure(
    dir: &Path,
    write: impl FnOnce() -> Result<(), String>,
) -> Result<FilesBefore, String> {
    let before = FilesBefore::files(dir)?;
    match write() {
        Ok(()) => Ok(before),
        Err(e) => {
            before.restore();
            Err(e)
        }
    }
}

impl FilesBefore {
    fn take(dir: &Path) -> Result<Self, String> {
        let profile = dir.join(PROFILE_DIR);
        let aside = dir.join(format!("{PROFILE_DIR}.before-add"));
        // An add that stopped part way, the process ending under it, left the profile set aside
        // and none in its place: it is put back before anything else.
        if !profile.exists() && aside.is_dir() {
            std::fs::rename(&aside, &profile).map_err(|e| format!("{}: {e}", aside.display()))?;
        }
        let mut before = Self::files(dir)?;
        before.profile = ProfileBefore::Aside(if profile.exists() {
            let _ = std::fs::remove_dir_all(&aside);
            std::fs::rename(&profile, &aside).map_err(|e| format!("{}: {e}", profile.display()))?;
            Some(aside)
        } else {
            None
        });
        Ok(before)
    }

    /// The files, with the profile's folder left where it is.
    fn files(dir: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        let mut paths: Vec<PathBuf> = ADD_WRITES_FILES.iter().map(|f| dir.join(f)).collect();
        for folder in ADD_WRITES_FOLDERS {
            paths.extend(files_under(&dir.join(folder)));
        }
        for path in paths {
            match std::fs::read(&path) {
                Ok(bytes) => files.push((path, bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        let folders = ADD_WRITES_FOLDERS
            .iter()
            .flat_map(|f| folders_under(&dir.join(f)))
            .collect();
        Ok(Self {
            dir: dir.to_path_buf(),
            files,
            folders,
            profile: ProfileBefore::Left,
        })
    }

    /// Put the folder back as it was.
    pub(crate) fn restore(self) {
        let kept: HashSet<&Path> = self.files.iter().map(|(p, _)| p.as_path()).collect();
        let mut now: Vec<PathBuf> = ADD_WRITES_FILES.iter().map(|f| self.dir.join(f)).collect();
        for folder in ADD_WRITES_FOLDERS {
            now.extend(files_under(&self.dir.join(folder)));
        }
        for path in now {
            if !kept.contains(path.as_path()) {
                let _ = std::fs::remove_file(&path);
            }
        }
        for (path, bytes) in &self.files {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = std::fs::write(path, bytes) {
                eprintln!(
                    "could not put {} back after a failed add: {e}",
                    path.display()
                );
            }
        }
        // The deepest first, so a folder emptied by taking away the one inside it goes too.
        let mut made: Vec<PathBuf> = ADD_WRITES_FOLDERS
            .iter()
            .flat_map(|f| folders_under(&self.dir.join(f)))
            .filter(|f| !self.folders.contains(f))
            .collect();
        made.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
        for folder in made {
            // `remove_dir` takes away an empty folder and refuses one with files in it.
            let _ = std::fs::remove_dir(&folder);
        }
        let ProfileBefore::Aside(aside) = &self.profile else {
            return;
        };
        let profile = self.dir.join(PROFILE_DIR);
        let _ = std::fs::remove_dir_all(&profile);
        if let Some(aside) = aside {
            if let Err(e) = std::fs::rename(aside, &profile) {
                eprintln!(
                    "could not put {} back after a failed add: {e}",
                    profile.display()
                );
            }
        }
    }

    /// The add went through: what was set aside goes.
    fn discard(self) {
        if let ProfileBefore::Aside(Some(aside)) = &self.profile {
            let _ = std::fs::remove_dir_all(aside);
        }
    }
}

/// `dir` and every folder under it, at any depth; none when it is missing.
fn folders_under(dir: &Path) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut found = vec![dir.to_path_buf()];
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            found.extend(folders_under(&entry.path()));
        }
    }
    found
}

/// Every file under `dir`, at any depth; none when it is missing.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => found.extend(files_under(&path)),
            Ok(_) => found.push(path),
            Err(_) => {}
        }
    }
    found
}

/// Apply `join` to `model` as decided by the analyst when both of its tables
/// exist in `model.datasets`; ignores joins whose table was unticked or skipped.
pub(crate) fn accept_join_if_present(model: &Model, join: &AcceptedJoin) -> Result<Model, String> {
    let has = |table: &str| model.datasets.iter().any(|d| d.name == table);
    if !has(&join.left.0) || !has(&join.right.0) {
        return Ok(model.clone());
    }
    accept_join(model, join)
}

/// `model` with the join `join` in it as the analyst's: a join it has already, either way round,
/// is marked as decided by the analyst, and any other is added.
fn accept_join(model: &Model, join: &AcceptedJoin) -> Result<Model, String> {
    let (from, from_column) = &join.left;
    let (to, to_column) = &join.right;
    let one = |c: &String| vec![c.clone()];
    let found = model.relationships.iter().position(|r| {
        (r.from == *from
            && r.to == *to
            && r.from_columns == one(from_column)
            && r.to_columns == one(to_column))
            || (r.from == *to
                && r.to == *from
                && r.from_columns == one(to_column)
                && r.to_columns == one(from_column))
    });
    if let Some(at) = found {
        let mut model = model.clone();
        model.relationships[at].meta.decided_by = brightfield_ossie::DecidedBy::Analyst;
        return Ok(model);
    }
    brightfield_ossie::apply(
        model,
        &brightfield_ossie::Edit::AddJoin {
            from: from.clone(),
            from_columns: one(from_column),
            to: to.clone(),
            to_columns: one(to_column),
        },
    )
    .map_err(|e| e.to_string())
}

/// Whether `step` is the step that keeps the values of a table that did not cast, and `table` the
/// `<name>__failed` table it makes: folded into the source's ingest plumbing drawer at rest
/// (surfacing an amber count only once the table holds rows) and omitted outside a drawer while
/// empty.
#[must_use]
pub(crate) fn is_failed_rows(step: &str, table: &str) -> bool {
    match (
        step.strip_prefix(FAILED_STEP),
        table.strip_suffix("__failed"),
    ) {
        (Some(of_step), Some(of_table)) => !of_step.is_empty() && of_step == of_table,
        _ => false,
    }
}

/// Entries inside `manifest`'s `steps:` list in run order, descending into blocks.
fn yaml_steps(manifest: &serde_yaml::Value) -> Vec<&serde_yaml::Value> {
    let mut out = Vec::new();
    if let Some(steps) = manifest
        .get("steps")
        .and_then(serde_yaml::Value::as_sequence)
    {
        for step in steps {
            out.push(step);
            if let Some(inner) = step.get("steps").and_then(serde_yaml::Value::as_sequence) {
                out.extend(inner.iter());
            }
        }
    }
    out
}

/// The name of each step in the manifest of the Protocol in `dir`, including
/// steps inside blocks. A manifest that does not read names none here; the add
/// that asks says why when it writes it.
fn step_names(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(dir.join("arcform.yaml")) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return Vec::new();
    };
    yaml_steps(&manifest)
        .into_iter()
        .filter_map(|step| step.get("name")?.as_str().map(str::to_string))
        .collect()
}

/// The names a source table called `name` gives to what is made of it: the table, its raw and
/// failed-value tables, and its load, silver and failed steps. Two tables clash when any of these
/// are shared.
fn derived_names(name: &str) -> [String; 6] {
    [
        name.to_string(),
        format!("raw_{name}"),
        format!("{name}__failed"),
        load_step(name),
        format!("{SILVER_STEP}{name}"),
        format!("{FAILED_STEP}{name}"),
    ]
}

/// `base`, or `base_2`, `base_3` and so on when what it would make is `taken`, as tables found
/// together are named; what the chosen name makes is added to `taken`.
fn unclashed(base: &str, taken: &mut HashSet<String>) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while derived_names(&name).iter().any(|d| taken.contains(d)) {
        name = format!("{base}_{n}");
        n += 1;
    }
    taken.extend(derived_names(&name));
    name
}

/// Held by the own-files flow's writes to the database at `db`, [`run_loads`] and
/// [`drop_unmade_silver`] among them, for their whole run, and by a discovery pass while it
/// copies that database for its child, so the copy is not taken part way through one of those
/// writes. Each database has a lock of its own, so writes to one Protocol's database never wait on
/// another's: tests open many Protocols at once, and a lock shared by every database made them
/// queue for each other's `arc` runs. Two spellings of one path share a lock, as the key is
/// made canonical through its nearest folder that exists. The window's own runs start `arc`
/// without it: they run the workbench's Protocols, and an own-files Protocol is run through this
/// module. The lock is this process's, so another process writing the same database is not held
/// off. A writer that panicked left the database as an interrupted run would, so the lock is
/// taken again rather than refused.
pub fn database_lock(db: &Path) -> std::sync::MutexGuard<'static, ()> {
    lock_of(db)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// [`database_lock`] for the database arc keeps for the Protocol in `dir`, or for `dir` itself
/// when arc cannot say where that is. Discovery's copy stops at that same error before it takes
/// a lock, so it never copies under the folder's key.
pub fn protocol_database_lock(dir: &Path) -> std::sync::MutexGuard<'static, ()> {
    let db = arc::spec::protocol_db_path(dir).unwrap_or_else(|_| dir.to_path_buf());
    database_lock(&db)
}

/// Non-blocking counterpart to [`database_lock`]: returns `None` immediately
/// when another writer holds the database lock, and recovers poisoned locks
/// identically to [`database_lock`].
pub fn try_database_lock(db: &Path) -> Option<std::sync::MutexGuard<'static, ()>> {
    match lock_of(db).try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// Non-blocking counterpart to [`protocol_database_lock`] for the database arc
/// keeps for the Protocol in `dir`, or `dir` itself when arc cannot say where
/// that is.
pub fn try_protocol_database_lock(dir: &Path) -> Option<std::sync::MutexGuard<'static, ()>> {
    let db = arc::spec::protocol_db_path(dir).unwrap_or_else(|_| dir.to_path_buf());
    try_database_lock(&db)
}

/// The locks of both databases, taken in the order of their keys so that two takers of the same
/// pair cannot each hold one and wait for the other: what a move from one to the other holds.
pub fn database_locks(a: &Path, b: &Path) -> Vec<std::sync::MutexGuard<'static, ()>> {
    let (ka, kb) = (lock_key(a), lock_key(b));
    if ka == kb {
        return vec![database_lock(a)];
    }
    let (first, second) = if ka < kb { (a, b) } else { (b, a) };
    vec![database_lock(first), database_lock(second)]
}

/// Held by an open of the own-files Protocol in `dir` for the whole of it: its run through arc,
/// then the profile of its tables and the grid copy, which read arc's database after the run
/// lets [`protocol_database_lock`] go. An open dropped for another document runs on to the end
/// on its worker, so a second open of the same Protocol asked for meanwhile waits here for the
/// first to finish, rather than finding arc's database held by it and saying it could not open.
/// A lock of its own, apart from the database's, which the run inside takes.
pub fn reopen_lock(dir: &Path) -> std::sync::MutexGuard<'static, ()> {
    reopen_mutex(dir)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether an open of the own-files Protocol in `dir` holds [`reopen_lock`] now: a caller on the
/// window's thread asks first, and says the Protocol is still opening rather than wait for it.
#[must_use]
pub fn reopen_running(dir: &Path) -> bool {
    matches!(
        reopen_mutex(dir).try_lock(),
        Err(std::sync::TryLockError::WouldBlock)
    )
}

/// The mutex [`reopen_lock`] takes for `dir`.
fn reopen_mutex(dir: &Path) -> &'static std::sync::Mutex<()> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<HashMap<PathBuf, &'static std::sync::Mutex<()>>>,
    > = std::sync::OnceLock::new();
    mutex_in(&LOCKS, dir)
}

/// The mutex for the database at `db`, made the first time it is asked for. One is kept per
/// database for the life of the process, which is a handful in the app.
fn lock_of(db: &Path) -> &'static std::sync::Mutex<()> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<HashMap<PathBuf, &'static std::sync::Mutex<()>>>,
    > = std::sync::OnceLock::new();
    mutex_in(&LOCKS, db)
}

/// The mutex `locks` keeps for `path`, made the first time it is asked for.
fn mutex_in(
    locks: &'static std::sync::OnceLock<
        std::sync::Mutex<HashMap<PathBuf, &'static std::sync::Mutex<()>>>,
    >,
    path: &Path,
) -> &'static std::sync::Mutex<()> {
    let mut locks = locks
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks
        .entry(lock_key(path))
        .or_insert_with(|| Box::leak(Box::new(std::sync::Mutex::new(()))))
}

/// `path` with its nearest existing ancestor made canonical and the rest joined back on, so a
/// database not made yet and one reached through a link or a relative path have one key.
fn lock_key(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                at = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Run the Protocol's steps with `runner`, which makes the raw tables, and wait for it. The run is
/// a preview, and is marked as one ([`crate::run::mark_preview`]).
///
/// # Errors
///
/// What `arc` printed, when the run did not succeed.
pub fn run_loads(p: &OwnProtocol, runner: &Runner) -> Result<(), String> {
    run_preview(&p.dir, runner)
}

/// [`run_loads`], aborting early and killing any in-flight `arc` child when
/// `cancel` is signalled.
pub(crate) fn run_loads_cancellable(
    p: &OwnProtocol,
    runner: &Runner,
    cancel: Option<&OpenCancel>,
) -> Result<(), String> {
    run_preview_cancellable(&p.dir, runner, cancel)
}

/// Run the Protocol in `dir` with `runner` and wait for it, as [`run_loads`] does: a preview, and
/// marked as one.
///
/// # Errors
///
/// What `arc` printed, when the run did not succeed.
pub fn run_preview(dir: &Path, runner: &Runner) -> Result<(), String> {
    run_preview_cancellable(dir, runner, None)
}

fn run_preview_cancellable(
    dir: &Path,
    runner: &Runner,
    cancel: Option<&OpenCancel>,
) -> Result<(), String> {
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    // A preview never runs a step that reads a secret: the analyst's Run does, asking for any it
    // is missing first.
    let needs_secrets = match cancel {
        Some(cancel) => {
            crate::secret_check::preview_needs_secrets_unless_cancelled(runner, dir, cancel.flag())
                .ok_or_else(|| OPEN_CANCELLED.to_string())?
        }
        None => crate::secret_check::preview_needs_secrets(runner, dir),
    };
    if needs_secrets {
        return Err(crate::secret_check::NEEDS_SECRETS_PREVIEW.to_string());
    }
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let db = arc::spec::protocol_db_path(dir).unwrap_or_else(|_| dir.to_path_buf());
    let _run_guard = brightfield_engine::ProtocolDbGate::for_db(&db).begin_run_guard();
    let _writing = database_lock(&db);
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    // Brightfield runs it to make the tables it previews, so it is marked as a preview: the door
    // says the Protocol has not been run until the analyst runs it. A file a step writes is left
    // to that run too (`opening_an_own_files_protocol_writes_no_export`).
    let finished: Finished = match cancel {
        Some(cancel) => crate::preview_writes::run_unless_cancelled(dir, runner, cancel.flag())
            .ok_or_else(|| OPEN_CANCELLED.to_string())?,
        None => crate::preview_writes::run(dir, runner),
    };
    if finished.succeeded {
        Ok(())
    } else {
        Err(finished.log)
    }
}

/// Build the manifest mapping for a generated ingest step (`load_`, `silver_`, or `failed_`).
fn ingest_step_mapping(
    step: &str,
    file: &str,
    table: &str,
    produces: &str,
) -> Result<serde_yaml::Value, String> {
    serde_yaml::from_str(&format!(
        "name: {}\nsql: {}\nstage: acquire\ngroup: {}\ntags:\n  - plumbing\nproduces:\n  - {}\n",
        quoted_yaml(step),
        quoted_yaml(file),
        quoted_yaml(&format!("ingest/{table}")),
        quoted_yaml(produces)
    ))
    .map_err(|e| e.to_string())
}

/// The datasets that may have a silver table: the source tables, then each dataset of `model` with
/// a combination, in model order and without repeats. A combined dataset has no source table of
/// its own, because it is built from its parts' raw tables by a query.
/// The name of the step that loads the source table `table`.
fn load_step(table: &str) -> String {
    format!("load_{table}")
}

/// The names of `p`'s load steps, one per source table. A step is a load by its exact name, not
/// by its prefix: a grid view recorded on a table named `load_profile` is named
/// `load_profile_filtered_by_…`, and is not a load.
fn load_steps(p: &OwnProtocol) -> HashSet<String> {
    p.sources
        .tables
        .iter()
        .map(|t| load_step(&t.name))
        .collect()
}

/// Whether the manifest step `step` is one of `loads`.
fn is_load(step: &serde_yaml::Value, loads: &HashSet<String>) -> bool {
    step.get("name")
        .and_then(serde_yaml::Value::as_str)
        .is_some_and(|n| loads.contains(n))
}

fn silver_datasets(model: &Model, sources: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = sources.iter().map(|s| (*s).to_string()).collect();
    for d in &model.datasets {
        if d.meta.combination.is_some() && !names.contains(&d.name) {
            names.push(d.name.clone());
        }
    }
    names
}

/// Write the silver steps for `model`: for each dataset that has a silver table, a step that casts
/// the raw table through FineType's transformation contracts and one that keeps the values that did
/// not cast, as `models/02_silver_<name>.sql` and `models/02_failed_<name>.sql`.
///
/// A step already in the manifest keeps the settings given it there, its description and retries
/// say. Every call rewrites them: the new files and manifest are written first and the earlier files
/// the manifest no longer names are removed after, so a failed write leaves a usable folder. A
/// dataset that has since been excluded or folded into another loses its silver table's steps. The
/// load steps are left as they are, and so are steps recorded after them, such as a grid view arc
/// recorded on a silver table: the silver steps are put back straight after the loads, ahead of
/// what reads them. Run the Protocol afterwards to make the tables.
///
/// # Errors
///
/// The reason when the manifest cannot be read or written, or a step file cannot be written.
pub fn write_silver(p: &OwnProtocol, model: &Model) -> Result<(), String> {
    let transforms = FinetypeTransforms::vendored();
    let manifest_path = p.dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let mut manifest: serde_yaml::Value =
        serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let steps = manifest
        .get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .ok_or_else(|| format!("{}: no steps", manifest_path.display()))?;
    let mut settings = HashMap::new();
    steps.retain(|s| {
        let name = s
            .get("name")
            .and_then(serde_yaml::Value::as_str)
            .unwrap_or("");
        let ours = name.starts_with(SILVER_STEP) || name.starts_with(FAILED_STEP);
        if ours {
            settings.insert(name.to_string(), s.clone());
        }
        !ours
    });
    let loads = load_steps(p);
    let mut at = steps
        .iter()
        .rposition(|s| is_load(s, &loads))
        .map_or(0, |i| i + 1);

    let mut written: HashSet<String> = HashSet::new();
    let sources: Vec<&str> = p.sources.tables.iter().map(|t| t.name.as_str()).collect();
    for name in silver_datasets(model, &sources) {
        let silver = silver_sql(model, &name, &transforms);
        if silver.is_empty() {
            continue;
        }
        let failed = failed_sql(model, &name, &transforms);
        for (step, file, sql, produces) in [
            (
                format!("{SILVER_STEP}{}", name),
                format!("models/{SILVER_FILE}{}.sql", name),
                silver,
                name.clone(),
            ),
            (
                format!("{FAILED_STEP}{}", name),
                format!("models/{FAILED_FILE}{}.sql", name),
                failed,
                format!("{}__failed", name),
            ),
        ] {
            std::fs::write(p.dir.join(&file), format!("{sql};\n"))
                .map_err(|e| step_file_error(&p.dir, &file, &e))?;
            written.insert(file.clone());
            let mut mapping = ingest_step_mapping(&step, &file, &name, &produces)?;
            let held = settings.remove(&step);
            if let (Some(new), Some(serde_yaml::Value::Mapping(held))) =
                (mapping.as_mapping_mut(), held)
            {
                for (key, value) in held {
                    if !["sql", "produces"].iter().any(|made| key == *made) {
                        new.insert(key, value);
                    }
                }
            }
            steps.insert(at, mapping);
            at += 1;
        }
    }
    let out = serde_yaml::to_string(&manifest).map_err(|e| e.to_string())?;
    std::fs::write(&manifest_path, out).map_err(|e| format!("{}: {e}", manifest_path.display()))?;

    // Only now, with the manifest naming the new files, are the old ones that nothing names removed.
    let models = p.dir.join("models");
    let entries = std::fs::read_dir(&models).map_err(|e| format!("{}: {e}", models.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = (name.starts_with(SILVER_FILE) || name.starts_with(FAILED_FILE))
            && !written.contains(&format!("models/{name}"));
        if stale {
            std::fs::remove_file(entry.path())
                .map_err(|e| format!("{}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Whether a file of the silver steps of `table` holds other SQL than [`write_silver`] writes there
/// for `model`: it was edited by hand.
pub(crate) fn silver_edited(p: &OwnProtocol, model: &Model, table: &str) -> bool {
    let transforms = FinetypeTransforms::vendored();
    [
        (SILVER_FILE, silver_sql(model, table, &transforms)),
        (FAILED_FILE, failed_sql(model, table, &transforms)),
    ]
    .iter()
    .any(|(file, sql)| {
        std::fs::read_to_string(p.dir.join(format!("models/{file}{table}.sql")))
            .is_ok_and(|held| held.replace("\r\n", "\n").trim_end() != format!("{sql};"))
    })
}

/// Whether [`write_silver`] would write over SQL edited by hand in any silver step for `model`.
pub(crate) fn any_silver_edited(p: &OwnProtocol, model: &Model) -> bool {
    let sources: Vec<&str> = p.sources.tables.iter().map(|t| t.name.as_str()).collect();
    silver_datasets(model, &sources)
        .iter()
        .any(|table| silver_edited(p, model, table))
}

/// Drop the silver and failed-value tables of each table `model` gives none, from the Protocol's
/// database: a table left out or folded into another keeps no table of its own.
///
/// arc leaves standing what a step it no longer runs once made, so [`write_silver`] taking a
/// table's steps out of the manifest would leave its tables in the database
/// (`left_out_table_is_not_left_materialised` in `tests/model_reshape.rs`). The record arc keeps
/// of each of those steps' last success goes too, so a table brought back has its steps run again
/// rather than skipped as unchanged. A Protocol that has not been run has no database, and nothing to
/// drop.
///
/// # Errors
///
/// The reason when the database cannot be opened or a table cannot be dropped.
pub fn drop_unmade_silver(p: &OwnProtocol, model: &Model) -> Result<(), String> {
    let db = arc::spec::protocol_db_path(&p.dir).map_err(|e| e.to_string())?;
    // This writes the database, so it holds off the window's reads of it as a
    // run does, and does not wait for a long one
    // (`an_edit_does_not_wait_for_a_long_read` in `window/step_loss.rs`).
    let _run_guard = brightfield_engine::ProtocolDbGate::for_db(&db).begin_run_guard();
    let _writing = database_lock(&db);
    if !db.is_file() {
        return Ok(());
    }
    let transforms = FinetypeTransforms::vendored();
    let conn = duckdb::Connection::open(&db).map_err(|e| format!("{}: {e}", db.display()))?;
    let state: i64 = conn
        .query_row(
            "SELECT count(*) FROM duckdb_tables() WHERE table_name = '_arcform_state'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("{}: {e}", db.display()))?;
    // A part of a combination is a source table that has no silver table; a combined dataset or a
    // part left out of the model keeps none either, so what an earlier model made of them goes.
    let mut candidates: Vec<String> = p.sources.tables.iter().map(|t| t.name.clone()).collect();
    for d in &model.datasets {
        let combined = d.meta.combination.is_some() || d.meta.combined_into.is_some();
        if combined && !candidates.contains(&d.name) {
            candidates.push(d.name.clone());
        }
    }
    // A dataset the model no longer has, such as a combination a later pass stopped making, is
    // known only by the silver step arc recorded for it.
    if state > 0 {
        let mut stmt = conn
            .prepare("SELECT step_name FROM _arcform_state WHERE step_name LIKE 'silver\\_%' ESCAPE '\\'")
            .map_err(|e| format!("{}: {e}", db.display()))?;
        let steps = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("{}: {e}", db.display()))?;
        for step in steps.flatten() {
            let name = step[SILVER_STEP.len()..].to_string();
            if !candidates.contains(&name) {
                candidates.push(name);
            }
        }
    }
    let unmade: Vec<String> = candidates
        .into_iter()
        .filter(|name| silver_sql(model, name, &transforms).is_empty())
        .collect();
    if unmade.is_empty() {
        return Ok(());
    }
    let mut sql = String::new();
    for name in &unmade {
        let _ = write!(
            sql,
            "DROP TABLE IF EXISTS {}; DROP TABLE IF EXISTS {};",
            quoted(name),
            quoted(&format!("{name}__failed"))
        );
        if state > 0 {
            let _ = write!(
                sql,
                "DELETE FROM _arcform_state WHERE step_name IN ({}, {});",
                literal(&format!("{SILVER_STEP}{name}")),
                literal(&format!("{FAILED_STEP}{name}"))
            );
        }
    }
    conn.execute_batch(&sql)
        .map_err(|e| format!("{}: {e}", db.display()))
}

/// Profile the raw tables with FineType, one [`SourceProfile`] per table in `p.profiles`.
///
/// Each table is copied to a Parquet snapshot first, with the database held only for the copy, as
/// the panels do, so the run's database is free for the next arc run. Without a FineType bundle
/// beside the binary the columns come back unlabelled and the profile still has their DuckDB
/// types.
///
/// # Errors
///
/// The reason when a table cannot be snapshotted or the engine cannot load the snapshots.
pub fn profile(p: &mut OwnProtocol) -> Result<(), String> {
    profile_with(p, &LoadOptions::packaged())
}

/// [`profile`], with explicit [`LoadOptions`] so a test can supply a type source without placing a
/// bundle beside the test binary.
///
/// # Errors
///
/// As [`profile`].
pub fn profile_with(p: &mut OwnProtocol, options: &LoadOptions) -> Result<(), String> {
    profile_with_cancel(p, options, None)
}

/// [`profile_with`], stopping before DuckDB work or interrupting an active
/// DuckDB query when `cancel` is signalled.
pub(crate) fn profile_with_cancel(
    p: &mut OwnProtocol,
    options: &LoadOptions,
    cancel: Option<&OpenCancel>,
) -> Result<(), String> {
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let snapshots = p.dir.join(PROFILE_DIR);
    std::fs::create_dir_all(&snapshots).map_err(|e| format!("{}: {e}", snapshots.display()))?;
    let db = arc::spec::protocol_db_path(&p.dir).map_err(|e| e.to_string())?;
    let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
    let interrupt = cancel.map(|c| c.attach(conn.interrupt_handle()));
    conn.execute_batch(&format!(
        "ATTACH {} AS __run (READ_ONLY)",
        literal(&db.to_string_lossy())
    ))
    .map_err(|e| format!("{}: {e}", db.display()))?;
    let mut spec = String::from("data:\n");
    let copied = (|| -> Result<(), String> {
        for table in &p.sources.tables {
            if cancel.is_some_and(OpenCancel::is_cancelled) {
                return Err(OPEN_CANCELLED.to_string());
            }
            let file = snapshots.join(format!("{}.parquet", table.name));
            conn.execute_batch(&format!(
                "COPY (SELECT * EXCLUDE ({}) FROM __run.main.{}) TO {} (FORMAT parquet)",
                LINEAGE.join(", "),
                quoted(&format!("raw_{}", table.name)),
                literal(&file.to_string_lossy())
            ))
            .map_err(|e| format!("Could not copy the loaded tables to profile them: {e}"))?;
            let _ = writeln!(
                spec,
                "  {}:\n    file: {}",
                quoted_yaml(&table.name),
                quoted_yaml(&file.to_string_lossy())
            );
        }
        Ok(())
    })();
    let _ = conn.execute_batch("DETACH __run");
    drop(interrupt);
    drop(conn);
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    copied?;

    let parsed = parse_spec(&spec, Format::Yaml)
        .map_err(|e| format!("Could not profile the loaded tables: {e}"))?;
    let analysis = analyse_spec(&parsed.spec)
        .map_err(|e| format!("Could not profile the loaded tables: {e}"))?;
    let load = Engine::new()
        .load_spec_with(parsed.spec, analysis, None, options)
        .map_err(|e| format!("Could not profile the loaded tables: {e}"))?;
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let _interrupt = cancel.map(|c| c.attach(load.session.interrupt_handle()));
    let mut profiles = Vec::with_capacity(p.sources.tables.len());
    for table in &p.sources.tables {
        if cancel.is_some_and(OpenCancel::is_cancelled) {
            return Err(OPEN_CANCELLED.to_string());
        }
        let outcome = load.session.profile_source(&table.name);
        if cancel.is_some_and(OpenCancel::is_cancelled) {
            return Err(OPEN_CANCELLED.to_string());
        }
        profiles.push(SourceProfile {
            name: table.name.clone(),
            outcome,
        });
    }
    p.profiles = profiles;
    Ok(())
}

/// Write `packages/<source>/datapackage.json` for each source file, one resource per table of it,
/// and answer the paths written.
///
/// # Errors
///
/// The reason when [`profile`] has not covered a table, a table's profile failed, or a file
/// cannot be written.
pub fn write_packages(p: &OwnProtocol) -> Result<Vec<PathBuf>, String> {
    let mut by_file: Vec<(&Path, Vec<&SourceTable>)> = Vec::new();
    for table in &p.sources.tables {
        match by_file.iter_mut().find(|(f, _)| *f == table.file) {
            Some((_, tables)) => tables.push(table),
            None => by_file.push((&table.file, vec![table])),
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    let mut written = Vec::new();
    let mut raw = RawTables::default();
    for (file, tables) in by_file {
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // Package folders are compared lower-cased, as `Sales.csv` and `sales.parquet` are one
        // folder on a case-insensitive file system. A stem already taken gets its extension
        // (`a_xlsx`), then a number.
        let ext = file
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mut folder = stem.clone();
        if taken.contains(&folder) {
            folder = format!("{stem}_{ext}");
        }
        let mut n = 2;
        while taken.contains(&folder) {
            folder = format!("{stem}_{ext}_{n}");
            n += 1;
        }
        taken.insert(folder.clone());
        let package_dir = p.dir.join("packages").join(&folder);
        let mut resources = Vec::new();
        for table in tables {
            resources.push(resource(p, table, &package_dir)?);
        }
        let package = json!({
            "$schema": "https://datapackage.org/profiles/2.0/datapackage.json",
            "name": folder.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '.', "-"),
            "resources": resources,
        });
        std::fs::create_dir_all(&package_dir)
            .map_err(|e| format!("{}: {e}", package_dir.display()))?;
        let path = package_dir.join("datapackage.json");
        // What Brightfield recorded on these fields before (`x-brightfield`) is not the profile's
        // to rewrite, so it is carried into the package this writes; how each column was written
        // is read again from the values.
        let mut package = crate::column_record::carry_over(package, &path);
        record_written(p, &mut raw, &mut package, &path);
        crate::column_record::write_package(&path, &package)?;
        written.push(path);
    }
    Ok(written)
}

/// A connection to the Protocol's database, attached read-only as `__run` once something asks for
/// it, for [`record_written`]'s aggregates over the raw tables.
#[derive(Default)]
struct RawTables(Option<duckdb::Connection>);

impl RawTables {
    /// One row of `terms`, aggregates over the raw table of `table`, each answer as text.
    fn aggregate(
        &mut self,
        p: &OwnProtocol,
        table: &str,
        terms: &[String],
    ) -> Result<Vec<Option<String>>, String> {
        if self.0.is_none() {
            let db = arc::spec::protocol_db_path(&p.dir).map_err(|e| e.to_string())?;
            let conn = duckdb::Connection::open_in_memory().map_err(|e| e.to_string())?;
            conn.execute_batch(&format!(
                "ATTACH {} AS __run (READ_ONLY)",
                literal(&db.to_string_lossy())
            ))
            .map_err(|e| format!("{}: {e}", db.display()))?;
            self.0 = Some(conn);
        }
        let conn = self.0.as_ref().expect("connected above");
        let sql = format!(
            "SELECT {} FROM __run.main.{}",
            terms.join(", "),
            quoted(&format!("raw_{table}"))
        );
        conn.query_row(&sql, [], |row| {
            (0..terms.len())
                .map(|i| row.get::<_, Option<String>>(i))
                .collect()
        })
        .map_err(|e| format!("raw_{table}: {e}"))
    }
}

impl Drop for RawTables {
    fn drop(&mut self) {
        if let Some(conn) = &self.0 {
            let _ = conn.execute_batch("DETACH __run");
        }
    }
}

/// Put on each currency field of `package` that the silver cast casts how its source wrote it
/// (`x-brightfield.written`): the symbol its values share and how its negatives are written, read
/// with one aggregate per table from the raw table the cast reads, whose text still holds them.
///
/// The cast is the one [`silver_sql`] makes from the field's label as the package now records it,
/// an analyst's nominated label included. Only a column the raw table holds as text is read: a
/// number stored as a number has no symbol, and its text is DuckDB's, not the source's. A table
/// whose aggregate fails is reported and its fields keep the `written` the package at `existing`
/// recorded: the open does not depend on it.
fn record_written(p: &OwnProtocol, raw: &mut RawTables, package: &mut Value, existing: &Path) {
    let transforms = FinetypeTransforms::vendored();
    for res in package["resources"].as_array_mut().into_iter().flatten() {
        let Some(table) = res["name"].as_str().map(str::to_string) else {
            continue;
        };
        let text = text_columns(p, &table);
        let Some(fields) = res["schema"]["fields"].as_array_mut() else {
            continue;
        };
        let cast: Vec<usize> = fields
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                let (Some(name), Some(label)) =
                    (f["name"].as_str(), f["x-finetype-label"].as_str())
                else {
                    return false;
                };
                text.contains(name)
                    && label.starts_with("finance.currency.")
                    && cast_expr(name, Some(label), &transforms).is_some()
            })
            .map(|(at, _)| at)
            .collect();
        if cast.is_empty() {
            continue;
        }
        let terms: Vec<String> = cast
            .iter()
            .flat_map(|&at| {
                crate::flat_cast::written_terms(&quoted(fields[at]["name"].as_str().unwrap_or("")))
            })
            .collect();
        match raw.aggregate(p, &table, &terms) {
            Ok(answers) => {
                let mut answers = answers.into_iter();
                for &at in &cast {
                    let how = crate::flat_cast::written_from(
                        answers.next().flatten(),
                        answers.next().flatten(),
                    );
                    crate::column_record::put_written(&mut fields[at], &how);
                }
            }
            Err(e) => {
                eprintln!(
                    "warning: {table}: how its currency columns were written was not read, so \
                     what was recorded before is kept: {e}"
                );
                let names: Vec<String> = cast
                    .iter()
                    .filter_map(|&at| fields[at]["name"].as_str().map(str::to_string))
                    .collect();
                crate::column_record::keep_old_written(res, existing, &names);
            }
        }
    }
}

/// The columns of `table` its profile found stored as text (VARCHAR).
fn text_columns(p: &OwnProtocol, table: &str) -> HashSet<String> {
    let Some(ProfileOutcome::Profiled { columns, .. }) = p
        .profiles
        .iter()
        .find(|s| s.name == table)
        .map(|s| &s.outcome)
    else {
        return HashSet::new();
    };
    columns
        .iter()
        .filter(|c| c.type_name.trim().eq_ignore_ascii_case("VARCHAR"))
        .map(|c| c.name.clone())
        .collect()
}

/// Add the bundled countries to `p` when its one table has a coordinate pair, so the map its
/// dashboard opens on has them to draw behind its points ([`crate::boundaries::add_countries`]).
/// Run the Protocol afterwards to make the table.
///
/// The open goes on whatever happens here: a refusal, such as a step of the analyst's own already
/// named `countries`, is said on stderr and leaves the Protocol without a bundled `countries` step
/// (generated dashboard opens still fall back to [`crate::boundaries::bundled_backdrop_copy`]). A
/// table of the analyst's own named as one of the countries tables is left alone, since the
/// countries step would replace it.
pub fn add_countries_for_a_map(p: &OwnProtocol, runner: &Runner) {
    let [table] = p.sources.tables.as_slice() else {
        return;
    };
    let taken = [
        crate::boundaries::COUNTRIES,
        crate::boundaries::COUNTRY_NAMES,
    ];
    if taken.iter().any(|t| t.eq_ignore_ascii_case(&table.name)) {
        return;
    }
    let Some(ProfileOutcome::Profiled { columns, .. }) = p
        .profiles
        .iter()
        .find(|s| s.name == table.name)
        .map(|s| &s.outcome)
    else {
        return;
    };
    if crate::dashboard::coordinate_pair(columns).is_none() {
        return;
    }
    if let Err(e) = crate::boundaries::add_countries(runner, &p.dir) {
        eprintln!(
            "warning: {}: could not add bundled countries step (maps fall back to the bundled backdrop): {e}",
            p.dir.display()
        );
    }
}

/// One Frictionless resource for `table`, its fields typed from the profile.
fn resource(p: &OwnProtocol, table: &SourceTable, package_dir: &Path) -> Result<Value, String> {
    let profile = p
        .profiles
        .iter()
        .find(|s| s.name == table.name)
        .ok_or_else(|| format!("{}: not profiled yet", table.name))?;
    let columns = match &profile.outcome {
        ProfileOutcome::Profiled { columns, .. } => columns,
        ProfileOutcome::Failed(why) => {
            return Err(format!("{}: profiling failed: {why}", table.name))
        }
        ProfileOutcome::Unsupported => {
            return Err(format!("{}: profiling is not supported for it", table.name))
        }
    };
    let fields: Vec<Value> = columns
        .iter()
        .filter(|c| !LINEAGE.contains(&c.name.as_str()))
        .map(field)
        .collect();
    let mut resource = json!({
        "name": table.name,
        "path": relative_to(&table.file, package_dir)?,
        "schema": { "fields": fields },
    });
    if let Some(part) = &table.part {
        resource["x-part"] = Value::String(part.clone());
    }
    Ok(resource)
}

/// One field: its name, the Frictionless type, and FineType's label when it gave one.
fn field(column: &ColumnProfile) -> Value {
    // A label whose values the column's own data contradicts is not trusted for the type or kept.
    let label = column
        .semantic
        .is_usable()
        .then(|| column.semantic.label())
        .flatten();
    let mut field = json!({
        "name": column.name,
        "type": frictionless_type(label, &column.type_name),
    });
    if let Some(label) = label {
        field["x-finetype-label"] = Value::String(label.to_string());
    }
    field
}

/// The Frictionless field type for a column.
///
/// A column DuckDB already typed keeps the type that implies. A VARCHAR column, which is every
/// column of a workbook and any CSV column DuckDB could not read as something narrower, takes
/// its type from its FineType label when the label is one whose values Frictionless reads as
/// that type unaided, so `datetime.date.iso` is a `date`. No label, or any other, is a `string`.
fn frictionless_type(label: Option<&str>, duckdb_type: &str) -> &'static str {
    let upper = duckdb_type.trim().to_uppercase();
    if upper.ends_with(']') || upper.starts_with("LIST") {
        return "array";
    }
    if upper.starts_with("STRUCT") || upper.starts_with("MAP") {
        return "object";
    }
    let by_storage = match upper.split('(').next().unwrap_or("").trim() {
        "BOOLEAN" => Some("boolean"),
        "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "HUGEINT" | "UTINYINT" | "USMALLINT"
        | "UINTEGER" | "UBIGINT" | "UHUGEINT" => Some("integer"),
        "FLOAT" | "DOUBLE" | "DECIMAL" => Some("number"),
        "DATE" => Some("date"),
        "TIME" | "TIME WITH TIME ZONE" | "TIMETZ" => Some("time"),
        "TIMESTAMP"
        | "TIMESTAMP_NS"
        | "TIMESTAMP_MS"
        | "TIMESTAMP_S"
        | "TIMESTAMP WITH TIME ZONE"
        | "TIMESTAMPTZ" => Some("datetime"),
        _ => None,
    };
    if let Some(t) = by_storage {
        return t;
    }
    // FineType labels whose pattern admits nothing outside what Frictionless reads by default for
    // the type, from the `pattern` of each label in the taxonomy catalogue of FineType v0.6.72
    // (`taxonomy-schemas.json` in the bundle). A label not listed is a string, as
    // `only_default_format_labels_are_typed` shows: `representation.numeric.decimal_number`
    // admits comma-grouped thousands, `datetime.time.hms_24h` admits a one-digit
    // hour and fractional seconds, `datetime.timestamp.iso_8601` admits fractional seconds, and
    // the boolean labels (`binary`, `initials`, `terms`) all carry words besides true and false.
    match label {
        Some("datetime.date.iso") => "date",
        Some("representation.numeric.integer_number") => "integer",
        _ => "string",
    }
}

/// The path from `base` (a directory) to `target`, both absolute.
pub(crate) fn relative_to(target_path: &Path, base: &Path) -> Result<String, String> {
    let target: Vec<Component> = target_path.components().collect();
    let base: Vec<Component> = base.components().collect();
    let common = target.iter().zip(&base).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return Err(format!(
            "{}: shares no root with the Protocol folder, so a package cannot point at it",
            target_path.display()
        ));
    }
    let mut out = PathBuf::new();
    for _ in common..base.len() {
        out.push("..");
    }
    for c in &target[common..] {
        out.push(c);
    }
    Ok(out.to_string_lossy().replace('\\', "/"))
}

/// What shape of own-files Protocol a folder is, by the tables its record of sources names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnKind {
    /// New Protocol's, with no source yet.
    Empty,
    /// Made from one table.
    OneSource,
    /// Made from several tables, related in its model.
    Folder,
}

/// The own-files Protocol `path` names, the folder itself or its `arcform.yaml`, with its shape:
/// `None` unless the folder holds a manifest and the record of the sources an open found
/// (`SOURCES_FILE`), which [`create_empty`] and an open of files write and an agent's Protocol
/// or a shipped start does not
/// (`a_model_file_without_a_record_of_sources_is_not_listed`).
///
/// The record decides, never the model file: a join to the bundled countries gives a Protocol a
/// model file, and an agent's Protocol or a shipped start that has one still opens on its panels,
/// as a one-source Protocol that has one still opens on its grid
/// (`a_protocol_given_a_model_file_by_a_country_join_keeps_its_shape`).
#[must_use]
pub fn own_kind(path: &Path) -> Option<(PathBuf, OwnKind)> {
    let dir = if path.is_dir() {
        path
    } else if path.file_name().is_some_and(|n| n == "arcform.yaml") {
        path.parent()?
    } else {
        return None;
    };
    if !dir.join("arcform.yaml").is_file() {
        return None;
    }
    let kind = match read_sources(dir).ok()?.tables.len() {
        0 => OwnKind::Empty,
        1 => OwnKind::OneSource,
        _ => OwnKind::Folder,
    };
    Some((
        std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()),
        kind,
    ))
}

/// The own-files Protocol of several tables `path` names, when it names one: the folder itself or
/// its `arcform.yaml` ([`own_kind`]).
#[must_use]
pub fn own_protocol_dir(path: &Path) -> Option<PathBuf> {
    own_kind(path).and_then(|(dir, kind)| (kind == OwnKind::Folder).then_some(dir))
}

/// The own-files Protocol of one source `path` names, when it names one: the folder itself or its
/// `arcform.yaml` ([`own_kind`]).
#[must_use]
pub fn one_source_protocol_dir(path: &Path) -> Option<PathBuf> {
    own_kind(path).and_then(|(dir, kind)| (kind == OwnKind::OneSource).then_some(dir))
}

/// The names of the steps the own-files Protocol of one source in `dir` was made with, its load
/// and its silver and failed steps, when `dir` holds one: every other step of its manifest was
/// recorded after, from the grid or from typed SQL. Known by exact name, as `load_steps` knows
/// a load, so a step recorded on a table whose name starts like one of these is not taken for it.
#[must_use]
pub fn one_source_steps(dir: &Path) -> Option<(String, HashSet<String>)> {
    one_source_protocol_dir(dir)?;
    let sources = read_sources(dir).ok()?;
    let [table] = sources.tables.as_slice() else {
        return None;
    };
    let name = &table.name;
    let steps = [
        load_step(name),
        format!("{SILVER_STEP}{name}"),
        format!("{FAILED_STEP}{name}"),
    ];
    Some((name.clone(), steps.into_iter().collect()))
}

/// The load steps of the own-files Protocol in `dir`, one per table it records, by exact name as
/// `load_steps` knows them. Empty when `dir` records no tables.
#[must_use]
pub fn load_step_names(dir: &Path) -> HashSet<String> {
    read_sources(dir)
        .map(|sources| sources.tables.iter().map(|t| load_step(&t.name)).collect())
        .unwrap_or_default()
}

/// Whether the step `name` is one of the model's: a silver or failed step [`write_silver`] writes.
/// Known by its prefix, as `write_silver` itself knows which steps to drop and write again, so a
/// step taken out by hand would come back the next time the model is written.
#[must_use]
pub fn is_model_step(name: &str) -> bool {
    name.starts_with(SILVER_STEP) || name.starts_with(FAILED_STEP)
}

/// The names of the steps the own-files Protocol in `dir` was made with: each source table's
/// load, silver and failed steps.
#[must_use]
pub fn folder_made_with_steps(dir: &Path) -> Option<HashSet<String>> {
    own_protocol_dir(dir)?;
    let sources = read_sources(dir).ok()?;
    if sources.tables.is_empty() {
        return None;
    }
    Some(
        sources
            .tables
            .iter()
            .flat_map(|t| {
                [
                    load_step(&t.name),
                    format!("{SILVER_STEP}{}", t.name),
                    format!("{FAILED_STEP}{}", t.name),
                ]
            })
            .collect(),
    )
}

/// The names of the steps the own-files Protocol of several tables in `dir` was made with, each
/// table's load and its silver and failed steps, when `dir` holds one and `table` is one of its
/// tables: what a step recorded from that table's grid comes after.
#[must_use]
pub fn folder_table_steps(dir: &Path, table: &str) -> Option<HashSet<String>> {
    own_protocol_dir(dir)?;
    let sources = read_sources(dir).ok()?;
    if !sources
        .tables
        .iter()
        .any(|t| t.name.eq_ignore_ascii_case(table))
    {
        return None;
    }
    folder_made_with_steps(dir)
}

/// Open the own-files Protocol of one source in `dir` again: the table its open recorded, the
/// Protocol run, which reads the source file afresh where it changed, and the raw table profiled.
/// No folder is made. A run stopped by a step file the system refused does not stop the open
/// ([`run_preview_for_open`]): the Protocol opens over the tables its last run made, and the
/// refused file is answered beside it for the window to name.
///
/// # Errors
///
/// The reason when the folder holds no record of its tables, its source file is missing, the run
/// fails for another reason, or the raw table cannot be profiled.
pub fn reopen_one_source(dir: &Path, runner: &Runner) -> Result<Reopened, String> {
    reopen_one_source_inner(dir, runner, None)
}

/// [`reopen_one_source`], stopping early when `cancel` is signalled on window
/// teardown so the worker leaves DuckDB promptly.
pub(crate) fn reopen_one_source_cancellable(
    dir: &Path,
    runner: &Runner,
    cancel: &OpenCancel,
) -> Result<Reopened, String> {
    reopen_one_source_inner(dir, runner, Some(cancel))
}

fn reopen_one_source_inner(
    dir: &Path,
    runner: &Runner,
    cancel: Option<&OpenCancel>,
) -> Result<Reopened, String> {
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let mut p = OwnProtocol {
        dir: dir.to_path_buf(),
        sources: read_sources(dir)?,
        profiles: Vec::new(),
    };
    sources_present(&p.dir, &p.sources)?;
    let refused =
        past_a_refused_download(run_preview_for_open_cancellable(&p.dir, runner, cancel))?;
    profile_with_cancel(&mut p, &LoadOptions::packaged(), cancel)?;
    Ok(Reopened {
        protocol: p,
        refused,
    })
}

/// An own-files Protocol opened again, and the step file its preview run was refused, if one was.
#[derive(Debug)]
pub struct Reopened {
    /// The Protocol, its raw tables profiled.
    pub protocol: OwnProtocol,
    /// The step file in the Protocol's folder the system refused to read, which stopped the
    /// preview run; the tables are then the ones the last run made.
    pub refused: Option<PathBuf>,
}

/// What an open makes of its preview's `outcome` ([`run_preview_for_open`]): it also carries
/// on past a run arc refused a download part-way through, as it does when a nested Protocol
/// (`run_protocol`) needs a pack this computer lacks. The steps before it ran, the run's
/// record says which step failed and why, and the Protocol opens over the tables that run
/// left. A reload does not come through here, and says the failure.
fn past_a_refused_download(
    outcome: Result<Option<PathBuf>, String>,
) -> Result<Option<PathBuf>, String> {
    match outcome {
        Err(log) if log.contains(crate::preview_writes::ARC_REFUSES_A_DOWNLOAD) => Ok(None),
        outcome => outcome,
    }
}

/// Run the preview an open of the Protocol in `dir` makes ([`run_preview`]), carrying on past a
/// step file in the Protocol's folder that the system refused to read, and past a step that reads
/// a secret: the file is answered, and the open goes on over the tables the last run made, so a
/// file whose permissions were changed, or a secret that Run asks for, does not keep the explorer
/// out of the whole Protocol (`an_own_files_protocol_reading_a_secret_still_reopens`).
///
/// # Errors
///
/// What `arc` printed, when the run failed for any other reason, a refused source among them.
pub fn run_preview_for_open(dir: &Path, runner: &Runner) -> Result<Option<PathBuf>, String> {
    run_preview_for_open_cancellable(dir, runner, None)
}

fn run_preview_for_open_cancellable(
    dir: &Path,
    runner: &Runner,
    cancel: Option<&OpenCancel>,
) -> Result<Option<PathBuf>, String> {
    match run_preview_cancellable(dir, runner, cancel) {
        Ok(()) => Ok(None),
        Err(log) if log == OPEN_CANCELLED => Err(log),
        // A step that reads a secret waits for the analyst's Run; the open goes on over the
        // tables the last run made, as it does past a refused step file
        // (`an_own_files_protocol_reading_a_secret_still_reopens`).
        Err(log) if log == crate::secret_check::NEEDS_SECRETS_PREVIEW => Ok(None),
        // So does one whose file-writing step, database connection or step left
        // to Run cannot be left out of the preview.
        Err(log) if crate::preview_writes::is_not_previewed(&log) => Ok(None),
        // And one holding a block or wait that the pinned arc reads but cannot
        // run yet (`reopening_an_own_files_protocol_with_a_kept_block_succeeds_over_its_tables`).
        Err(log) if is_unbuilt_block_refusal(&log) => Ok(None),
        Err(log) => refused_step_file(dir, &log).map(Some).ok_or(log),
    }
}

/// Whether `log` is arc's refusal to run a block or wait setting that the pinned
/// arc reads in manifests and run records but does not execute yet.
fn is_unbuilt_block_refusal(log: &str) -> bool {
    log.contains("this version of arc reads ") && log.contains("but can't run it yet")
}

/// The step file in the Protocol folder `dir` that a failed run's `log` says the system refused:
/// a `sql:`, `check:`, or `measure:` file the manifest names (including steps inside blocks).
/// `None` when the log names no refusal, or one of a path that is not one of the Protocol's step
/// files.
fn refused_step_file(dir: &Path, log: &str) -> Option<PathBuf> {
    let refused = crate::refusal::refusal_in_engine_text(log)?;
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let rel = refused.strip_prefix(&dir).ok().or_else(|| {
        let canonical = dir.canonicalize().ok()?;
        refused.strip_prefix(canonical).ok()
    })?;
    let manifest = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).ok()?;
    let manifest: serde_yaml::Value = serde_yaml::from_str(&manifest).ok()?;
    let named = yaml_steps(&manifest)
        .into_iter()
        .filter_map(|s| {
            s.get("sql")
                .or_else(|| s.get("check"))
                .or_else(|| s.get("measure"))
                .and_then(serde_yaml::Value::as_str)
        })
        .any(|sql| Path::new(sql) == rel);
    named.then(|| dir.join(rel))
}

/// The own-files Protocol in `dir` with its raw tables read afresh from its source
/// files and profiled, for its silver steps to be written again from what the files hold now: a
/// column added, renamed or retyped since the Protocol was made.
///
/// Only the load steps are run. The steps after them were written for the files' earlier columns,
/// and a silver step naming a column a file no longer has would fail the run before the new
/// columns could be profiled. arc runs a whole manifest, so the loads are run from a manifest of
/// their own in a temporary folder, naming the Protocol's database by path (arc's `db:` key) so
/// they write the tables the Protocol reads. The Protocol's own `arcform.yaml` is not touched.
///
/// # Errors
///
/// The reason when the folder holds no record of its tables, a source file it names is missing,
/// its manifest cannot be read, the temporary manifest cannot be written, the load fails, or the raw tables cannot be profiled.
pub fn reload_one_source(dir: &Path, runner: &Runner) -> Result<OwnProtocol, String> {
    let mut p = OwnProtocol {
        dir: dir.to_path_buf(),
        sources: read_sources(dir)?,
        profiles: Vec::new(),
    };
    sources_present(&p.dir, &p.sources)?;
    let manifest_path = dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let mut manifest: serde_yaml::Value =
        serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let loads = load_steps(&p);
    let mut files = Vec::new();
    if let Some(steps) = manifest
        .get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
    {
        steps.retain(|s| is_load(s, &loads));
        files.extend(
            steps
                .iter()
                .filter_map(|s| s.get("sql").and_then(serde_yaml::Value::as_str))
                .map(str::to_owned),
        );
    }
    let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
    let db = std::path::absolute(&db).unwrap_or(db);
    if let Some(map) = manifest.as_mapping_mut() {
        map.insert("db".into(), db.to_string_lossy().into_owned().into());
        // Own-files load steps read their sources via absolute paths in
        // `sources::load_sql` rather than manifest hooks or connections;
        // keeping relative local connections in `scratch` would fail to attach
        // missing relative files
        // (`reload_one_source_succeeds_beside_a_relative_local_sqlite_connection`).
        map.remove("hooks");
        map.remove("connections");
        map.insert("engine".into(), "duckdb".into());
    }
    crate::preview_connections::without_servers(&mut manifest);
    let scratch =
        tempfile::tempdir().map_err(|e| format!("Could not create a temporary folder: {e}"))?;
    for file in &files {
        let to = scratch.path().join(file);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let from = dir.join(file);
        std::fs::copy(&from, &to).map_err(|e| step_file_error(dir, file, &e))?;
    }
    let loads_only = serde_yaml::to_string(&manifest).map_err(|e| e.to_string())?;
    // The loads run in the scratch folder and make this Protocol's tables, whether or not a
    // preview of the Protocol follows.
    crate::preview_writes::count_started(dir);
    let at = scratch.path().join("arcform.yaml");
    std::fs::write(&at, loads_only).map_err(|e| format!("{}: {e}", at.display()))?;
    run_loads(
        &OwnProtocol {
            dir: scratch.path().to_path_buf(),
            sources: p.sources.clone(),
            profiles: Vec::new(),
        },
        runner,
    )?;
    forget_after_loads(&p)?;
    profile(&mut p)?;
    Ok(p)
}

/// A failed read or write of the step file `file` (relative to the Protocol folder `dir`), named by
/// its absolute path so a refusal in the text is read as one by [`crate::refusal::refusal_in_engine_text`].
fn step_file_error(dir: &Path, file: &str, e: &std::io::Error) -> String {
    let at = dir.join(file);
    let at = std::path::absolute(&at).unwrap_or(at);
    format!("{}: {e}", at.display())
}

/// Forget arc's record of each step other than a load succeeding, so the next run runs them over
/// the raw tables a loads-only run has just made. Without this, a silver step whose SQL had not
/// changed sat out the next run as unchanged, though the loads-only run had changed its input
/// (`reloading_the_data_rereads_the_analysts_file` in `tests/open_makes_a_protocol.rs`).
fn forget_after_loads(p: &OwnProtocol) -> Result<(), String> {
    let db = arc::spec::protocol_db_path(&p.dir).map_err(|e| e.to_string())?;
    let _writing = database_lock(&db);
    let mut loads: Vec<String> = load_steps(p).iter().map(|n| literal(n)).collect();
    loads.sort();
    change_state(
        &db,
        &format!(
            "DELETE FROM _arcform_state WHERE step_name NOT IN ({})",
            loads.join(", ")
        ),
    )
}

/// Have arc run the steps `names` again on its next run, in the database at `db`, whose lock the
/// caller holds: a preview that left them out may have changed what they read, and arc would skip
/// them as unchanged. Their rows stay, with a hash no step has, so [`recorded_steps`] still says
/// they have run.
pub(crate) fn forget_steps(db: &Path, names: &BTreeSet<String>) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = names.iter().map(|n| literal(n)).collect();
    change_state(
        db,
        &format!(
            "UPDATE _arcform_state SET sql_hash = 'left out of a preview' WHERE step_name IN ({})",
            names.join(", ")
        ),
    )
}

/// The steps arc's record says have run to the end, in the database at `db`, read without holding
/// it from other readers; none when it is not there or arc has kept no record in it.
pub(crate) fn recorded_steps(db: &Path) -> Result<BTreeSet<String>, String> {
    let records = step_records(db)?.into_iter();
    Ok(records
        .filter(|(_, (status, _))| status == "success")
        .map(|(name, _)| name)
        .collect())
}

/// arc's record of each step in the database at `db`, by the step's name: how it last ended, and
/// when. Read as [`recorded_steps`] is.
pub(crate) fn step_records(db: &Path) -> Result<BTreeMap<String, (String, String)>, String> {
    if !db.is_file() {
        return Ok(BTreeMap::new());
    }
    let read = || -> duckdb::Result<BTreeMap<String, (String, String)>> {
        let conn = duckdb::Connection::open_in_memory()?;
        conn.execute_batch(&format!(
            "ATTACH {} AS __run (READ_ONLY)",
            literal(&db.to_string_lossy())
        ))?;
        let state: i64 = conn.query_row(
            "SELECT count(*) FROM duckdb_tables() WHERE database_name = '__run' AND table_name = \
             '_arcform_state'",
            [],
            |row| row.get(0),
        )?;
        if state == 0 {
            return Ok(BTreeMap::new());
        }
        let mut records = conn
            .prepare("SELECT step_name, status, last_run_at::VARCHAR FROM __run._arcform_state")?;
        let records = records.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?;
        records.collect()
    };
    read().map_err(|e| format!("{}: {e}", db.display()))
}

/// Run `statement` over arc's record of its steps, `_arcform_state`, in the database at `db`, when
/// it has one.
fn change_state(db: &Path, statement: &str) -> Result<(), String> {
    if !db.is_file() {
        return Ok(());
    }
    let conn = duckdb::Connection::open(db).map_err(|e| format!("{}: {e}", db.display()))?;
    let state: i64 = conn
        .query_row(
            "SELECT count(*) FROM duckdb_tables() WHERE table_name = '_arcform_state'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| format!("{}: {e}", db.display()))?;
    if state == 0 {
        return Ok(());
    }
    conn.execute_batch(statement)
        .map_err(|e| format!("{}: {e}", db.display()))
}

/// The own-files Protocol folders in the Protocols folder and in the older
/// `<datasets>/protocols/own/` (where earlier builds made them), the most recently changed model
/// first.
///
/// The door lists them on each frame it draws, so the Protocols folder is read as
/// [`protocols_dir::root_now`] answers it, without trying again a grant that did not open.
#[must_use]
pub fn listed() -> Vec<PathBuf> {
    let old = starts::datasets_dir().join("protocols").join(OWN_DIR);
    let mut entries: Vec<PathBuf> = Vec::new();
    for parent in [protocols_dir::root_now(), old] {
        if let Ok(read) = std::fs::read_dir(&parent) {
            entries.extend(read.flatten().map(|e| e.path()));
        }
    }
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = entries
        .iter()
        .filter_map(|e| own_protocol_dir(e))
        .map(|dir| {
            let changed = std::fs::metadata(dir.join(MODEL_FILE))
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (changed, dir)
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.dedup_by(|a, b| a.1 == b.1);
    found.into_iter().map(|(_, dir)| dir).collect()
}

/// Open the own-files Protocol in `dir` again, as it was left: the tables its open recorded,
/// the silver steps written for the model its folder holds, the Protocol run, and the raw tables
/// profiled. The run makes again only what has changed or is missing, since arc skips a step
/// whose SQL and inputs are as they were after its last success.
///
/// A run stopped by a step file the system refused does not stop the open, as in
/// [`reopen_one_source`]. The silver steps are written before the run, so a refused silver step
/// file fails the open there.
///
/// # Errors
///
/// The reason when the folder holds no record of its tables or no model Brightfield reads, a
/// source file it names is missing, a step cannot be written, the run fails for another reason,
/// or the raw tables cannot be profiled.
pub fn reopen(dir: &Path, runner: &Runner) -> Result<Reopened, String> {
    reopen_inner(dir, runner, false, None)
}

/// [`reopen`], stopping early when `cancel` is signalled on window teardown.
pub(crate) fn reopen_cancellable(
    dir: &Path,
    runner: &Runner,
    cancel: &OpenCancel,
) -> Result<Reopened, String> {
    reopen_inner(dir, runner, false, Some(cancel))
}

/// Like [`reopen`], but runs the preview before dropping unmade silver tables
/// so a failed step-back preview leaves existing DuckDB tables intact.
///
/// # Errors
///
/// As [`reopen`].
pub fn reopen_preserving_tables(dir: &Path, runner: &Runner) -> Result<Reopened, String> {
    reopen_inner(dir, runner, true, None)
}

fn reopen_inner(
    dir: &Path,
    runner: &Runner,
    drop_after_preview: bool,
    cancel: Option<&OpenCancel>,
) -> Result<Reopened, String> {
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let _reopening = reopen_lock(dir);
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    let sources = read_sources(dir)?;
    sources_present(dir, &sources)?;
    let model_path = dir.join(MODEL_FILE);
    let text = std::fs::read_to_string(&model_path)
        .map_err(|e| format!("{}: {e}", model_path.display()))?;
    let model =
        brightfield_ossie::read(&text).map_err(|e| format!("{}: {e}", model_path.display()))?;
    let mut p = OwnProtocol {
        dir: dir.to_path_buf(),
        sources,
        profiles: Vec::new(),
    };
    write_silver(&p, &model)?;
    if !drop_after_preview {
        drop_unmade_silver(&p, &model)?;
    }
    let refused =
        past_a_refused_download(run_preview_for_open_cancellable(&p.dir, runner, cancel))?;
    if cancel.is_some_and(OpenCancel::is_cancelled) {
        return Err(OPEN_CANCELLED.to_string());
    }
    if drop_after_preview {
        drop_unmade_silver(&p, &model)?;
    }
    profile_with_cancel(&mut p, &LoadOptions::packaged(), cancel)?;
    Ok(Reopened {
        protocol: p,
        refused,
    })
}

/// The outcome of [`reload_multi_table`]: the reloaded Protocol, any step file
/// refused during the preview run, and any non-refusal error from the final
/// preview run after the updated model and silver steps were written to disk.
#[derive(Debug)]
pub struct MultiTableReload {
    /// The Protocol, its raw tables profiled from the reloaded source files.
    pub protocol: OwnProtocol,
    /// A step file inside the Protocol folder that the OS refused to read.
    pub refused: Option<PathBuf>,
    /// Error from the post-write preview run (for example a downstream step
    /// referencing a removed column), returned alongside the written Protocol
    /// so the window reopens over the updated `model.ossie.yaml` instead of
    /// keeping a stale in-memory model.
    pub run_error: Option<String>,
}

/// Reload a multi-table own-files Protocol in `dir` from its source files on disk:
/// re-run the source load steps and profile the refreshed raw tables
/// ([`reload_one_source`]), rewrite the data packages, sync any added or removed
/// columns and updated row counts into the written model while keeping roles,
/// joins, and analyst decisions intact, rewrite the silver steps (keeping
/// downstream steps after them), and re-run the Protocol over the refreshed raw
/// tables.
///
/// A run stopped by a step file the system refused does not stop the reload
/// ([`run_preview_for_open`]): the Protocol stays open over the tables its last
/// run made, and the refused file is returned for the window to name. A run
/// that fails for another reason after the model and silver steps have been
/// written still returns `Ok` with `run_error: Some(...)` so the window adopts
/// the updated model on disk and surfaces the error banner rather than holding
/// a stale in-memory model.
///
/// # Errors
///
/// The reason when the folder holds no record of its tables or no model Brightfield
/// reads, a source file it names is missing, or a load or pre-run write fails.
pub fn reload_multi_table(dir: &Path, runner: &Runner) -> Result<MultiTableReload, String> {
    let _reopening = reopen_lock(dir);
    let p = reload_one_source(dir, runner)?;
    write_packages(&p)?;
    let model_path = dir.join(MODEL_FILE);
    let text = std::fs::read_to_string(&model_path)
        .map_err(|e| format!("{}: {e}", model_path.display()))?;
    let mut model =
        brightfield_ossie::read(&text).map_err(|e| format!("{}: {e}", model_path.display()))?;
    let before = model.clone();
    sync_model_fields_from_profiles(&mut model, &p);
    if model != before {
        crate::discovery::write_model_file(dir, &brightfield_ossie::write(&model))?;
    }
    write_silver(&p, &model)?;
    drop_unmade_silver(&p, &model)?;
    let (refused, run_error) = match run_preview_for_open(&p.dir, runner) {
        Ok(refused) => (refused, None),
        Err(err) => (None, Some(err)),
    };
    Ok(MultiTableReload {
        protocol: p,
        refused,
        run_error,
    })
}

/// Bring each source dataset's field list and row count in `model` in line with
/// the freshly profiled raw tables in `p`: analyst-decided fields keep their
/// metadata untouched, Dovetail-decided fields take the refreshed FineType
/// label from the fresh profile, newly added columns are appended, and columns
/// removed from the source file are dropped so [`write_silver`] does not select
/// a missing column. Combined datasets have no raw table of their own and are
/// left unchanged.
fn sync_model_fields_from_profiles(model: &mut Model, p: &OwnProtocol) {
    use brightfield_ossie::DecidedBy;
    for dataset in &mut model.datasets {
        if dataset.meta.combination.is_some() {
            continue;
        }
        let Some(ProfileOutcome::Profiled {
            row_count, columns, ..
        }) = p
            .profiles
            .iter()
            .find(|s| s.name == dataset.name)
            .map(|s| &s.outcome)
        else {
            continue;
        };
        dataset.meta.rows = Some(*row_count);
        let mut next_fields = Vec::with_capacity(columns.len());
        let mut present: HashSet<&str> = HashSet::new();
        for col in columns {
            if LINEAGE.contains(&col.name.as_str()) {
                continue;
            }
            present.insert(col.name.as_str());
            if let Some(existing) = dataset.fields.iter().find(|f| f.name == col.name) {
                let mut field = existing.clone();
                if field.meta.decided_by != DecidedBy::Analyst {
                    field.meta.finetype = crate::discovery::usable_finetype_label(col);
                }
                next_fields.push(field);
            } else {
                next_fields.push(crate::discovery::field_from_profile(col));
            }
        }
        dataset.fields = next_fields;
        dataset.primary_key.retain(|k| present.contains(k.as_str()));
    }
}

/// Copy the silver table `name` to a Parquet file in the Protocol folder, its lineage columns
/// left out, and answer the file: the rows of a single sheet or database table, for the grid.
///
/// # Errors
///
/// The reason when the Protocol has not been run or the copy fails.
pub fn grid_copy(p: &OwnProtocol, name: &str) -> Result<PathBuf, String> {
    crate::model_inspector::snapshot(&p.dir, name, &grid_rows(name))
}

/// What the grid shows of the silver table `name`: its rows without the lineage columns.
fn grid_rows(name: &str) -> String {
    format!(
        "SELECT * EXCLUDE ({}) FROM {}",
        LINEAGE.join(", "),
        quoted(name)
    )
}

/// Where [`grid_copy`] writes the copy of the silver table `name`.
#[must_use]
pub fn grid_copy_path(p: &OwnProtocol, name: &str) -> PathBuf {
    p.dir
        .join(crate::model_inspector::GRID_DIR)
        .join(format!("{name}.parquet"))
}

/// When the database of the Protocol `p` last changed, where that can be read. It reads the
/// manifest for the database's path, so a caller with several tables to ask about reads it once.
#[must_use]
pub fn database_changed(p: &OwnProtocol) -> Option<std::time::SystemTime> {
    let db = arc::spec::protocol_db_path(&p.dir).ok()?;
    std::fs::metadata(db).and_then(|m| m.modified()).ok()
}

/// Whether the folder holds a copy of the silver table `name` written since the Protocol's
/// database last changed, at `database` ([`database_changed`]): a copy older than the database
/// may hold rows a run has since replaced, and a preview that reads it would disagree with what
/// a run makes. A copy is taken as current when the database's time could not be read, since
/// there is then no run to have replaced it.
#[must_use]
pub fn grid_copy_is_current(
    p: &OwnProtocol,
    name: &str,
    database: Option<std::time::SystemTime>,
) -> bool {
    let Ok(copied) = std::fs::metadata(grid_copy_path(p, name)).and_then(|m| m.modified()) else {
        return false;
    };
    database.is_none_or(|database| copied >= database)
}

/// The columns [`grid_copy`] would write for the silver table `name`, read from the Protocol's
/// database with no row copied.
///
/// # Errors
///
/// The reason when the Protocol has not been run or the table cannot be read.
pub fn grid_columns(p: &OwnProtocol, name: &str) -> Result<Vec<String>, String> {
    crate::model_inspector::query(&p.dir, &format!("{} LIMIT 0", grid_rows(name)))
        .map(|rows| rows.columns)
}

/// Record `set` in the Protocol folder `dir`, for [`reopen`], with the folder's canonical path as
/// `dir`, which is how an open notices the folder was moved since ([`crate::rename::moved_since`]).
fn write_sources(dir: &Path, set: &SourceSet) -> Result<(), String> {
    let tables: Vec<Value> = set
        .tables
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "file": t.file.to_string_lossy(),
                "part": t.part,
                "schema": t.schema,
                "reader": reader_name(t.reader),
            })
        })
        .collect();
    let skipped: Vec<Value> = set
        .skipped
        .iter()
        .map(|(path, reason)| json!({ "path": path.to_string_lossy(), "reason": reason }))
        .collect();
    let place = dir
        .canonicalize()
        .unwrap_or_else(|_| dir.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let text = serde_json::to_string_pretty(
        &json!({ "dir": place, "tables": tables, "skipped": skipped }),
    )
    .map_err(|e| e.to_string())?;
    let path = dir.join(SOURCES_FILE);
    std::fs::write(&path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
}

/// The source files the own-files Protocol in `dir` reads, each once, in the order its record lists
/// them: `None` when `dir` holds no record of its sources. A workbook or database of several tables
/// is one file.
#[must_use]
pub fn source_files(dir: &Path) -> Option<Vec<PathBuf>> {
    let set = read_sources(dir).ok()?;
    let mut files: Vec<PathBuf> = Vec::new();
    for table in set.tables {
        if !files.contains(&table.file) {
            files.push(table.file);
        }
    }
    Some(files)
}

/// Whether `path` is known not to be there, itself or a folder above it. A path whose lookup fails
/// for another reason is not known to be missing. Under App Sandbox a lookup is allowed where a
/// read is not, so a path no grant covers still answers whether it exists.
#[must_use]
pub fn is_missing(path: &Path) -> bool {
    matches!(path.try_exists(), Ok(false))
}

/// **Every source file the record of `dir` names is still there**, a relative one read from `dir`,
/// or the reason naming those that are not. Checked before a reopen runs anything, so the analyst
/// reads which file is gone rather than what DuckDB says when the load finds nothing at its path.
fn sources_present(dir: &Path, set: &SourceSet) -> Result<(), String> {
    let mut gone: Vec<String> = Vec::new();
    for table in &set.tables {
        let file = dir.join(&table.file);
        let named = file.display().to_string();
        if is_missing(&file) && !gone.contains(&named) {
            gone.push(named);
        }
    }
    match gone.as_slice() {
        [] => Ok(()),
        [one] => Err(format!(
            "The source file {one} is missing: it was moved or deleted since the Protocol was \
             made, or the drive it is on is not connected. Put it back there, then open the \
             Protocol again."
        )),
        _ => Err(format!(
            "The source files {} are missing: they were moved or deleted since the Protocol was \
             made, or the drive they are on is not connected. Put them back there, then open the \
             Protocol again.",
            gone.join(" and ")
        )),
    }
}

/// The tables and skipped files [`write_sources`] recorded in `dir`.
pub(crate) fn read_sources(dir: &Path) -> Result<SourceSet, String> {
    let path = dir.join(SOURCES_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e}; this folder records no tables, so open the files it was made from instead",
            path.display()
        )
    })?;
    let bad = |what: &str| format!("{}: {what}", path.display());
    let value: Value = serde_json::from_str(&text).map_err(|e| bad(&e.to_string()))?;
    let text_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    let mut set = SourceSet::default();
    for t in value["tables"].as_array().ok_or_else(|| bad("no tables"))? {
        let reader = text_of(t, "reader")
            .as_deref()
            .and_then(reader_named)
            .ok_or_else(|| bad("a table with no reader Brightfield knows"))?;
        set.tables.push(SourceTable {
            name: text_of(t, "name").ok_or_else(|| bad("a table with no name"))?,
            file: PathBuf::from(text_of(t, "file").ok_or_else(|| bad("a table with no file"))?),
            part: text_of(t, "part"),
            schema: text_of(t, "schema"),
            reader,
        });
    }
    for s in value["skipped"].as_array().into_iter().flatten() {
        if let (Some(path), Some(reason)) = (text_of(s, "path"), text_of(s, "reason")) {
            set.skipped.push((PathBuf::from(path), reason));
        }
    }
    Ok(set)
}

fn reader_name(reader: Reader) -> &'static str {
    match reader {
        Reader::Csv => "csv",
        Reader::Tsv => "tsv",
        Reader::Parquet => "parquet",
        Reader::Json => "json",
        Reader::XlsxSheet => "xlsx_sheet",
        Reader::SqliteTable => "sqlite_table",
        Reader::DuckdbTable => "duckdb_table",
    }
}

fn reader_named(name: &str) -> Option<Reader> {
    [
        Reader::Csv,
        Reader::Tsv,
        Reader::Parquet,
        Reader::Json,
        Reader::XlsxSheet,
        Reader::SqliteTable,
        Reader::DuckdbTable,
    ]
    .into_iter()
    .find(|r| reader_name(*r) == name)
}

/// The opened path's stem, kept to characters a folder name and an arc Protocol name are safe
/// with.
fn slug_of(opened: &Path) -> String {
    let stem = opened
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let slug: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if slug.is_empty() {
        "files".to_string()
    } else {
        slug
    }
}

fn skipped_note(set: &SourceSet) -> String {
    if set.skipped.is_empty() {
        return String::new();
    }
    let list: Vec<String> = set
        .skipped
        .iter()
        .map(|(f, why)| format!("{} ({why})", f.display()))
        .collect();
    format!("; skipped: {}", list.join(", "))
}

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn quoted_yaml(s: &str) -> String {
    literal(s)
}

/// What adding a source says when Brightfield has no access to the `folders` it is in. The
/// usage record classes a failed add from these words
/// (`a_source_that_needs_access_is_classed_as_a_sandbox_refusal`), so a rewording here is tested
/// against that class.
pub(crate) fn source_needs_access(folders: &[PathBuf]) -> String {
    let named: Vec<String> = folders.iter().map(|f| f.display().to_string()).collect();
    format!(
        "Brightfield needs access to {} to read this source. Allow access to it, then add the \
         source again.",
        named.join(" and ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_written_before_a_failure_are_put_back() {
        let dir = std::env::temp_dir().join(format!("bf-put-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = [
            "arcform.yaml".to_string(),
            "packages/orders/datapackage.json".to_string(),
            "models/a.sql".to_string(),
            format!("{PROFILE_DIR}/orders.parquet"),
        ];
        for file in &files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "before").unwrap();
        }
        let failed = put_back_on_failure(&dir, || {
            for file in &files[..3] {
                std::fs::write(dir.join(file), "after").unwrap();
            }
            std::fs::write(dir.join("models/b.sql"), "new").unwrap();
            Err("the disk is full".to_string())
        });
        assert_eq!(failed.err().as_deref(), Some("the disk is full"));
        for file in &files {
            assert_eq!(
                std::fs::read_to_string(dir.join(file)).unwrap(),
                "before",
                "{file}"
            );
        }
        assert!(!dir.join("models/b.sql").exists());
        let before = put_back_on_failure(&dir, || {
            std::fs::write(dir.join(&files[0]), "after").map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(&files[0])).unwrap(),
            "after"
        );
        before.restore();
        assert_eq!(
            std::fs::read_to_string(dir.join(&files[0])).unwrap(),
            "before"
        );
        assert!(dir.join(&files[3]).exists(), "the profile is left alone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_open_carries_on_past_a_download_arc_refused_and_past_no_other_failure() {
        let refused = format!(
            "step nested failed\nerror: local assets: {}",
            crate::preview_writes::ARC_REFUSES_A_DOWNLOAD
        );
        assert_eq!(past_a_refused_download(Err(refused)), Ok(None));
        let other = Err("Catalog Error: no table".to_string());
        assert_eq!(past_a_refused_download(other.clone()), other);
        let file = Ok(Some(PathBuf::from("models/a.sql")));
        assert_eq!(past_a_refused_download(file.clone()), file);
    }

    /// An open of a Protocol holding its reopen lock reads as running to a caller that asks, and
    /// not once it lets go; another Protocol's open does not.
    #[test]
    fn reopen_running_reads_the_folders_lock() {
        let dir = std::env::temp_dir().join(format!("bf-reopen-running-{}", std::process::id()));
        let other = dir.with_extension("other");
        assert!(!reopen_running(&dir));
        let held = reopen_lock(&dir);
        assert!(reopen_running(&dir), "an open holds it");
        assert!(!reopen_running(&other), "another folder's lock is its own");
        drop(held);
        assert!(!reopen_running(&dir), "let go once the open finishes");
    }

    /// Whether a thread taking `take`'s lock gets it within half a second while `held` is held.
    fn taken_while_held(held: &Path, take: &Path) -> bool {
        let holding = database_lock(held);
        let take = take.to_path_buf();
        let (sent, got) = std::sync::mpsc::channel();
        let taker = std::thread::spawn(move || {
            let _taken = database_lock(&take);
            let _ = sent.send(());
        });
        let taken = got
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_ok();
        drop(holding);
        taker
            .join()
            .expect("the taker ends once the lock is let go");
        taken
    }

    #[test]
    fn a_write_to_one_database_does_not_hold_off_another() {
        let root = tempfile::tempdir().expect("a temporary folder");
        let (a, b) = (root.path().join("a.duckdb"), root.path().join("b.duckdb"));
        assert!(taken_while_held(&a, &b), "another database's lock is free");
        assert!(!taken_while_held(&a, &a), "the same database's lock waits");
    }

    #[test]
    fn two_spellings_of_one_database_share_its_lock() {
        let root = tempfile::tempdir().expect("a temporary folder");
        std::fs::create_dir(root.path().join("db")).expect("a folder");
        let plain = root.path().join("db/p.duckdb");
        let roundabout = root.path().join("db/../db/./p.duckdb");
        assert!(!taken_while_held(&plain, &roundabout));
    }

    #[test]
    fn a_move_holds_both_databases() {
        let root = tempfile::tempdir().expect("a temporary folder");
        let (a, b) = (root.path().join("a.duckdb"), root.path().join("b.duckdb"));
        let both = database_locks(&b, &a);
        assert!(!taken_while_held_already(&a), "the first is held");
        assert!(!taken_while_held_already(&b), "the second is held");
        drop(both);
        assert_eq!(database_locks(&a, &a).len(), 1, "one database is one lock");
    }

    #[test]
    fn a_move_takes_the_lower_key_first_whichever_order_names_them() {
        let root = tempfile::tempdir().expect("a temporary folder");
        let (a, b) = (root.path().join("a.duckdb"), root.path().join("b.duckdb"));
        let (low, high) = if lock_key(&a) < lock_key(&b) {
            (a, b)
        } else {
            (b, a)
        };
        let holding_low = database_lock(&low);
        // Named higher first: a move that took its locks in the order named would hold the higher
        // key while it waits for the lower, and two such moves could each wait on the other.
        let mover = std::thread::spawn({
            let (low, high) = (low.clone(), high.clone());
            move || drop(database_locks(&high, &low))
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(
            taken_while_held_already(&high),
            "the move waits on the lower key holding nothing"
        );
        drop(holding_low);
        mover
            .join()
            .expect("the move goes ahead once the lower key is let go");
    }

    /// Whether another thread gets `db`'s lock within a third of a second.
    fn taken_while_held_already(db: &Path) -> bool {
        let db = db.to_path_buf();
        let (sent, got) = std::sync::mpsc::channel();
        let _taker = std::thread::spawn(move || {
            let _taken = database_lock(&db);
            let _ = sent.send(());
        });
        got.recv_timeout(std::time::Duration::from_millis(300))
            .is_ok()
    }

    #[test]
    fn an_empty_protocols_manifest_is_one_arc_reads() {
        let parent = tempfile::tempdir().expect("a temporary folder");
        let p = create_empty(parent.path()).expect("an empty Protocol");
        let text = std::fs::read_to_string(p.dir.join("arcform.yaml")).expect("the manifest");
        let manifest = arc::spec::Manifest::from_yaml_str(&text).expect("arc reads it");
        assert_eq!(manifest.name, "untitled");
        assert!(still_untitled(&p.dir));
        assert_eq!(empty_protocol_dir(&p.dir), Some(p.dir.clone()));
    }

    #[test]
    fn a_table_named_as_one_already_there_takes_a_number() {
        let mut taken: HashSet<String> = derived_names("orders").into_iter().collect();
        assert_eq!(unclashed("orders", &mut taken), "orders_2");
        // `orders` loads into `raw_orders`, and `orders_2` into `raw_orders_2`, so both are taken.
        assert_eq!(unclashed("raw_orders", &mut taken), "raw_orders_3");
        assert_eq!(unclashed("customers", &mut taken), "customers");
    }

    #[test]
    fn storage_types_win_and_labels_type_varchar() {
        assert_eq!(frictionless_type(None, "BIGINT"), "integer");
        assert_eq!(frictionless_type(None, "DECIMAL(18,3)"), "number");
        assert_eq!(frictionless_type(None, "TIMESTAMP"), "datetime");
        assert_eq!(frictionless_type(None, "VARCHAR"), "string");
        assert_eq!(
            frictionless_type(Some("identity.person.email"), "VARCHAR"),
            "string"
        );
    }

    #[test]
    fn relative_paths_climb_out_of_the_package() {
        assert_eq!(
            relative_to(Path::new("/a/b/c.csv"), Path::new("/a/p/packages/c")).unwrap(),
            "../../../b/c.csv"
        );
    }

    #[test]
    fn nested_and_zoned_storage_types() {
        assert_eq!(frictionless_type(None, "INTEGER[]"), "array");
        assert_eq!(frictionless_type(None, "INTEGER[3]"), "array");
        assert_eq!(frictionless_type(None, "VARCHAR[][]"), "array");
        assert_eq!(frictionless_type(None, "STRUCT(a INTEGER)"), "object");
        assert_eq!(frictionless_type(None, "MAP(VARCHAR, INTEGER)"), "object");
        for t in [
            "TIMESTAMP_NS",
            "TIMESTAMP_MS",
            "TIMESTAMP_S",
            "TIMESTAMP WITH TIME ZONE",
            "TIMESTAMPTZ",
        ] {
            assert_eq!(frictionless_type(None, t), "datetime", "{t}");
        }
        assert_eq!(frictionless_type(None, "TIME WITH TIME ZONE"), "time");
    }

    #[test]
    fn only_default_format_labels_are_typed() {
        let typed = |label| frictionless_type(Some(label), "VARCHAR");
        assert_eq!(typed("datetime.date.iso"), "date");
        assert_eq!(typed("datetime.date.iso_week"), "string");
        assert_eq!(typed("datetime.date.mdy_slash"), "string");
        assert_eq!(typed("datetime.timestamp.iso_8601"), "string");
        assert_eq!(typed("datetime.timestamp.iso_8601_offset"), "string");
        assert_eq!(typed("datetime.timestamp.iso_8601_compact"), "string");
        assert_eq!(typed("datetime.timestamp.iso_space_zulu"), "string");
        assert_eq!(typed("datetime.time.hms_24h"), "string");
        assert_eq!(typed("datetime.time.hms_12h"), "string");
        assert_eq!(typed("representation.numeric.integer_number"), "integer");
        assert_eq!(typed("representation.numeric.decimal_number"), "string");
        assert_eq!(
            typed("representation.numeric.decimal_number_comma"),
            "string"
        );
        assert_eq!(typed("representation.numeric.percentage"), "string");
        assert_eq!(typed("representation.numeric.si_number"), "string");
        assert_eq!(typed("representation.boolean.terms"), "string");
        assert_eq!(typed("representation.boolean.binary"), "string");
    }

    #[test]
    fn an_unusable_label_is_neither_trusted_nor_written() {
        use brightfield_engine::SemanticType;
        let mut column = ColumnProfile {
            name: "d".into(),
            type_name: "VARCHAR".into(),
            non_null: 1,
            nulls: 0,
            distinct: 1,
            min: None,
            max: None,
            semantic: SemanticType::Unusable {
                label: "datetime.date.iso".into(),
                confidence: 0.9,
                checked: 10,
                failed: 9,
                first_failure: None,
            },
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        let f = field(&column);
        assert_eq!(f["type"], "string");
        assert!(f.get("x-finetype-label").is_none());
        column.semantic = SemanticType::Labelled {
            label: "datetime.date.iso".into(),
            confidence: 0.9,
            check: brightfield_engine::ValueCheck::Checked {
                checked: 10,
                failed: 0,
            },
        };
        let f = field(&column);
        assert_eq!(f["type"], "date");
        assert_eq!(f["x-finetype-label"], "datetime.date.iso");
    }

    #[test]
    fn sync_model_fields_updates_dovetail_labels_and_keeps_analyst_labels() {
        use brightfield_engine::{SemanticType, SourceProfile, ValueCheck};
        use brightfield_ossie::{
            Dataset, DatasetMeta, DecidedBy, Field, FieldMeta, ModelMeta, Role,
        };

        let make_col = |name: &str, semantic: SemanticType| ColumnProfile {
            name: name.into(),
            type_name: "VARCHAR".into(),
            non_null: 3,
            nulls: 0,
            distinct: 3,
            min: None,
            max: None,
            semantic,
            temporal: None,
            top: None,
            example: None,
            moments: None,
            distinct_approximate: false,
            top_values: Vec::new(),
            struct_path: Vec::new(),
            struct_fields: Vec::new(),
        };
        let make_field = |name: &str, label: Option<&str>, decided_by: DecidedBy| Field {
            name: name.into(),
            expression_sql: name.into(),
            dialects: Vec::new(),
            dialects_only: false,
            extras: Default::default(),
            datatype: None,
            meta: FieldMeta {
                finetype: label.map(str::to_string),
                decided_by,
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        };

        let mut model = Model {
            name: "test".into(),
            description: None,
            metrics: Vec::new(),
            extras: Default::default(),
            datasets: vec![Dataset {
                name: "cities".into(),
                description: None,
                metrics: Vec::new(),
                extras: Default::default(),
                source: "raw_cities".into(),
                primary_key: vec!["city".into(), "dropped".into()],
                fields: vec![
                    make_field("city", None, DecidedBy::Dovetail),
                    make_field(
                        "population",
                        Some("representation.numeric.integer_number"),
                        DecidedBy::Dovetail,
                    ),
                    make_field("when_at", Some("datetime.date.iso"), DecidedBy::Dovetail),
                    make_field(
                        "code",
                        Some("geography.location.country_code"),
                        DecidedBy::Analyst,
                    ),
                    make_field("dropped", None, DecidedBy::Dovetail),
                ],
                meta: DatasetMeta {
                    role: Role::Unclear,
                    role_evidence: Vec::new(),
                    role_scores: None,
                    folded_into: None,
                    fold_column: None,
                    combined_into: None,
                    combination: None,
                    excluded: false,
                    decided_by: DecidedBy::Dovetail,
                    source_file: "cities.csv".into(),
                    source_part: None,
                    rows: Some(2),
                    other: serde_json::Map::new(),
                },
                other_extensions: Vec::new(),
            }],
            relationships: Vec::new(),
            meta: ModelMeta {
                generator: "test".into(),
                pass: None,
                typing: None,
                sample_rows: None,
                rejected: Vec::new(),
                skipped_sources: Vec::new(),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        };

        let p = OwnProtocol {
            dir: PathBuf::from("/tmp/unused"),
            sources: SourceSet::default(),
            profiles: vec![SourceProfile {
                name: "cities".into(),
                outcome: ProfileOutcome::Profiled {
                    row_count: 5,
                    columns: vec![
                        make_col("city", SemanticType::Unlabelled),
                        // Retyped from integer to unusable/text: stale Dovetail label must clear.
                        make_col("population", SemanticType::Unlabelled),
                        // Retyped from iso date to timestamp: Dovetail label must update.
                        make_col(
                            "when_at",
                            SemanticType::Labelled {
                                label: "datetime.timestamp.iso_8601".into(),
                                confidence: 0.99,
                                check: ValueCheck::Checked {
                                    checked: 5,
                                    failed: 0,
                                },
                            },
                        ),
                        // Analyst-decided column keeps its label even when fresh profile says Unlabelled.
                        make_col("code", SemanticType::Unlabelled),
                        // Newly added column is appended with its fresh label.
                        make_col(
                            "region",
                            SemanticType::Labelled {
                                label: "geography.location.region".into(),
                                confidence: 0.95,
                                check: ValueCheck::Checked {
                                    checked: 5,
                                    failed: 0,
                                },
                            },
                        ),
                    ],
                },
            }],
        };

        sync_model_fields_from_profiles(&mut model, &p);

        let ds = &model.datasets[0];
        assert_eq!(ds.meta.rows, Some(5));
        assert_eq!(ds.primary_key, vec!["city".to_string()]);
        let field_of = |name: &str| ds.fields.iter().find(|f| f.name == name);
        assert!(field_of("dropped").is_none());
        assert_eq!(field_of("population").unwrap().meta.finetype, None);
        assert_eq!(
            field_of("when_at").unwrap().meta.finetype.as_deref(),
            Some("datetime.timestamp.iso_8601")
        );
        assert_eq!(
            field_of("code").unwrap().meta.decided_by,
            DecidedBy::Analyst
        );
        assert_eq!(
            field_of("code").unwrap().meta.finetype.as_deref(),
            Some("geography.location.country_code")
        );
        assert_eq!(
            field_of("region").unwrap().meta.finetype.as_deref(),
            Some("geography.location.region")
        );
    }

    #[test]
    fn generated_ingest_steps_carry_stage_group_and_plumbing_tag() {
        use brightfield_ossie::{
            Dataset, DatasetMeta, DecidedBy, Field, FieldMeta, ModelMeta, Role,
        };

        let parent = tempfile::tempdir().expect("tempdir");
        let csv = parent.path().join("orders.csv");
        std::fs::write(&csv, "id,amount\n1,10\n").expect("write csv");
        let sources = SourceSet {
            tables: vec![SourceTable {
                name: "orders".into(),
                file: csv,
                part: None,
                schema: None,
                reader: Reader::Csv,
            }],
            skipped: Vec::new(),
        };
        let p = write_of(parent.path(), Path::new("orders.csv"), sources).expect("write_of");
        let model = Model {
            name: "orders".into(),
            description: None,
            metrics: Vec::new(),
            extras: Default::default(),
            datasets: vec![Dataset {
                name: "orders".into(),
                description: None,
                metrics: Vec::new(),
                extras: Default::default(),
                source: "raw_orders".into(),
                primary_key: vec!["id".into()],
                fields: vec![Field {
                    name: "id".into(),
                    expression_sql: "id".into(),
                    dialects: Vec::new(),
                    dialects_only: false,
                    datatype: None,
                    meta: FieldMeta {
                        finetype: None,
                        decided_by: DecidedBy::Dovetail,
                        other: serde_json::Map::new(),
                    },
                    extras: Default::default(),
                    other_extensions: Vec::new(),
                }],
                meta: DatasetMeta {
                    role: Role::Event,
                    role_evidence: Vec::new(),
                    role_scores: None,
                    folded_into: None,
                    fold_column: None,
                    combined_into: None,
                    combination: None,
                    excluded: false,
                    decided_by: DecidedBy::Dovetail,
                    source_file: "orders.csv".into(),
                    source_part: None,
                    rows: Some(1),
                    other: serde_json::Map::new(),
                },
                other_extensions: Vec::new(),
            }],
            relationships: Vec::new(),
            meta: ModelMeta {
                generator: "test".into(),
                pass: None,
                typing: None,
                sample_rows: None,
                rejected: Vec::new(),
                skipped_sources: Vec::new(),
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        };
        write_silver(&p, &model).expect("write_silver");

        let manifest = arc::spec::Manifest::load(&p.dir).expect("Manifest::load round-trip");
        for name in ["load_orders", "silver_orders", "failed_orders"] {
            let step = manifest
                .top_level_steps()
                .iter()
                .find(|s| s.name == name)
                .unwrap_or_else(|| panic!("expected step {name} in manifest"));
            assert_eq!(step.stage.as_deref(), Some("acquire"), "{name}");
            assert_eq!(step.group.as_deref(), Some("ingest/orders"), "{name}");
            assert_eq!(step.tags, vec!["plumbing".to_string()], "{name}");
        }

        // Also check the YAML mapping helper shared by add_sources_with and write_silver.
        let mapping = ingest_step_mapping(
            "load_extra",
            "models/01_load_extra.sql",
            "extra",
            "raw_extra",
        )
        .expect("ingest_step_mapping");
        assert_eq!(mapping["stage"].as_str(), Some("acquire"));
        assert_eq!(mapping["group"].as_str(), Some("ingest/extra"));
        assert_eq!(
            mapping["tags"].as_sequence().map(|seq| seq
                .iter()
                .filter_map(serde_yaml::Value::as_str)
                .collect::<Vec<_>>()),
            Some(vec!["plumbing"])
        );
    }

    #[test]
    fn reroot_sources_moves_paths_under_old_folder_and_leaves_external_paths_alone() {
        let was = Path::new("/var/folders/x/Untitled");
        let was_canonical = Path::new("/private/var/folders/x/Untitled");
        let to = Path::new("/var/folders/x/pasted");
        let table = |name: &str, file: &str| SourceTable {
            name: name.into(),
            file: PathBuf::from(file),
            part: None,
            schema: None,
            reader: Reader::Csv,
        };
        let mut sources = SourceSet {
            tables: vec![
                table("pasted", "/var/folders/x/Untitled/pasted.csv"),
                table("nested", "/private/var/folders/x/Untitled/sub/nested.csv"),
                table("outside", "/Users/ada/data/sales.csv"),
                table("sibling", "/var/folders/x/Untitled-2/other.csv"),
                table("relative", "relative.csv"),
            ],
            skipped: vec![
                (
                    PathBuf::from("/var/folders/x/Untitled/notes.txt"),
                    "not a kind of file Brightfield reads".into(),
                ),
                (
                    PathBuf::from("/Users/ada/data/readme.txt"),
                    "not a kind of file Brightfield reads".into(),
                ),
            ],
        };

        reroot_sources(&mut sources, was, Some(was_canonical), to);

        let files: Vec<&Path> = sources.tables.iter().map(|t| t.file.as_path()).collect();
        assert_eq!(
            files,
            vec![
                Path::new("/var/folders/x/pasted/pasted.csv"),
                Path::new("/var/folders/x/pasted/sub/nested.csv"),
                Path::new("/Users/ada/data/sales.csv"),
                Path::new("/var/folders/x/Untitled-2/other.csv"),
                Path::new("relative.csv"),
            ]
        );
        assert_eq!(
            sources.skipped[0].0,
            Path::new("/var/folders/x/pasted/notes.txt")
        );
        assert_eq!(
            sources.skipped[1].0,
            Path::new("/Users/ada/data/readme.txt")
        );

        // A non-`/private` path still matches when `was` itself carried `/private`.
        assert_eq!(
            reroot_path(
                Path::new("/var/folders/x/Untitled/pasted.csv"),
                was_canonical,
                Some(was_canonical),
                to,
            ),
            Some(PathBuf::from("/var/folders/x/pasted/pasted.csv"))
        );
    }

    #[test]
    fn profile_with_cancel_skips_duckdb_when_already_cancelled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut p = OwnProtocol {
            dir: dir.path().to_path_buf(),
            sources: SourceSet {
                tables: Vec::new(),
                skipped: Vec::new(),
            },
            profiles: Vec::new(),
        };
        let cancel = OpenCancel::default();
        cancel.cancel();

        let err = profile_with_cancel(&mut p, &LoadOptions::default(), Some(&cancel))
            .expect_err("cancelled profile must return early");
        assert_eq!(err, OPEN_CANCELLED);
        assert!(
            !dir.path().join(PROFILE_DIR).exists(),
            "cancelled profile must not create .profile snapshots or open DuckDB"
        );
    }

    #[test]
    fn open_cancel_interrupts_an_in_flight_duckdb_query() {
        // Test both cancelling after the query starts and cancelling right
        // before `query_row` begins (where DuckDB clears its interrupted flag
        // at statement entry and relies on periodic `interrupt_active`).
        for cancel_before_query in [false, true] {
            let conn = duckdb::Connection::open_in_memory().expect("in-memory duckdb");
            let cancel = OpenCancel::default();
            let started = Arc::new(AtomicBool::new(false));
            let go = Arc::new(AtomicBool::new(!cancel_before_query));
            let started_worker = Arc::clone(&started);
            let go_worker = Arc::clone(&go);
            let worker_cancel = cancel.clone();

            let worker = std::thread::spawn(move || {
                let _guard = worker_cancel.attach(conn.interrupt_handle());
                started_worker.store(true, Ordering::Release);
                while !go_worker.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                conn.query_row(
                    "SELECT count(*) FROM range(10000000) a, range(10000000) b",
                    [],
                    |row| row.get::<_, i64>(0),
                )
            });

            let wait_start = std::time::Instant::now();
            while !started.load(Ordering::Acquire) {
                assert!(
                    wait_start.elapsed() < std::time::Duration::from_secs(5),
                    "worker never attached interrupt handle"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if !cancel_before_query {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }

            let cancelled_at = std::time::Instant::now();
            cancel.cancel();
            go.store(true, Ordering::Release);
            while !worker.is_finished() {
                assert!(
                    cancelled_at.elapsed() < std::time::Duration::from_secs(5),
                    "interrupted DuckDB query took too long to stop (cancel_before_query={cancel_before_query})"
                );
                cancel.interrupt_active();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let result = worker.join().expect("worker joined without panicking");
            assert!(
                result.is_err(),
                "expected DuckDB query to be interrupted (cancel_before_query={cancel_before_query}), got {result:?}"
            );
        }
    }

    #[test]
    fn profile_with_cancel_stops_between_tables_in_a_multi_table_protocol() {
        use brightfield_engine::semantic::{OpenTypeSource, TypeSource, TypeSourceSpec};

        struct CancellingTypeSource {
            cancel: OpenCancel,
            seen: Arc<Mutex<Vec<String>>>,
        }

        impl std::fmt::Debug for CancellingTypeSource {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("CancellingTypeSource")
            }
        }

        impl TypeSource for CancellingTypeSource {
            fn name(&self) -> &'static str {
                "test-cancel"
            }

            fn typing_expr(&self, _column: &str, _duckdb_type: &str) -> Result<String, String> {
                Ok("CAST(NULL AS VARCHAR)".to_string())
            }

            fn read_and_check(
                &self,
                _conn: &duckdb::Connection,
                view: &str,
                _column: &str,
                _cell: &dyn duckdb::arrow::array::Array,
                _row: usize,
            ) -> brightfield_engine::SemanticType {
                self.seen
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(view.to_string());
                if view == "first" {
                    self.cancel.cancel();
                }
                brightfield_engine::SemanticType::Unlabelled
            }
        }

        struct CancellingOpenSource {
            cancel: OpenCancel,
            seen: Arc<Mutex<Vec<String>>>,
        }

        impl OpenTypeSource for CancellingOpenSource {
            fn open(&self, _conn: &duckdb::Connection) -> Result<Box<dyn TypeSource>, String> {
                Ok(Box::new(CancellingTypeSource {
                    cancel: self.cancel.clone(),
                    seen: Arc::clone(&self.seen),
                }))
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("arcform.yaml"), "name: multi\nsteps: []\n").unwrap();
        let db = arc::spec::protocol_db_path(dir.path()).unwrap();
        if let Some(folder) = db.parent() {
            std::fs::create_dir_all(folder).unwrap();
        }
        {
            let conn = duckdb::Connection::open(&db).unwrap();
            let lineage = LINEAGE
                .iter()
                .map(|c| format!("NULL AS {c}"))
                .collect::<Vec<_>>()
                .join(", ");
            conn.execute_batch(&format!(
                "CREATE TABLE raw_first AS SELECT i AS id, {lineage} FROM range(2) t(i);
                 CREATE TABLE raw_second AS SELECT i AS id, {lineage} FROM range(2) t(i);"
            ))
            .unwrap();
        }
        let table = |name: &str| SourceTable {
            name: name.to_string(),
            file: dir.path().join(format!("{name}.csv")),
            part: None,
            schema: None,
            reader: Reader::Csv,
        };
        let mut p = OwnProtocol {
            dir: dir.path().to_path_buf(),
            sources: SourceSet {
                tables: vec![table("first"), table("second")],
                skipped: Vec::new(),
            },
            profiles: Vec::new(),
        };
        let cancel = OpenCancel::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let options = LoadOptions {
            type_source: Some(TypeSourceSpec::Other(Arc::new(CancellingOpenSource {
                cancel: cancel.clone(),
                seen: Arc::clone(&seen),
            }))),
            ..LoadOptions::default()
        };

        let result = profile_with_cancel(&mut p, &options, Some(&cancel));
        assert_eq!(
            result.as_ref().map_err(String::as_str),
            Err(OPEN_CANCELLED),
            "cancelled multi-table profile must return OPEN_CANCELLED, got {result:?}"
        );
        let seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(
            seen.iter().any(|name| name == "first"),
            "first table must have entered profile_source before cancellation; seen={seen:?}"
        );
        assert!(
            !seen.iter().any(|name| name == "second"),
            "second table must not be profiled after cancellation; seen={seen:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_add_sources_kills_slow_arc_and_restores_manifest() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let csv_a = dir.path().join("a.csv");
        let csv_b = dir.path().join("b.csv");
        std::fs::write(&csv_a, "id\n1\n2\n").unwrap();
        std::fs::write(&csv_b, "id\n3\n4\n").unwrap();
        let proto_dir = dir.path().join("proto");
        let mut p = create_in(&proto_dir, &csv_a).expect("create protocol");
        let manifest_before = std::fs::read_to_string(p.dir.join("arcform.yaml")).unwrap();

        let gate = tempfile::tempdir().expect("gate tempdir");
        let pid_file = gate.path().join("pid");
        let started = gate.path().join("started");
        let script = gate.path().join("slow-arc");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > '{}'\ntouch '{}'\nexec sleep 60\n",
                pid_file.display(),
                started.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cancel = OpenCancel::default();
        let worker_cancel = cancel.clone();
        let proto_path = p.dir.clone();
        let runner = Runner::at(&script);
        let worker = std::thread::spawn(move || {
            add_sources_named_with_cancel(
                &mut p,
                &[csv_b],
                &[],
                None,
                &runner,
                &crate::discovery::StandIn,
                Some(&worker_cancel),
            )
        });

        let wait_start = std::time::Instant::now();
        while !started.is_file() {
            assert!(
                wait_start.elapsed() < std::time::Duration::from_secs(10),
                "slow-arc never started during add_sources"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let cancelled_at = std::time::Instant::now();
        cancel.cancel();
        let result = worker.join().expect("add_sources worker joined");
        assert!(
            cancelled_at.elapsed() < std::time::Duration::from_secs(5),
            "cancelled add_sources took too long to stop: {:?}",
            cancelled_at.elapsed()
        );
        assert_eq!(
            result.as_ref().map_err(String::as_str),
            Err(OPEN_CANCELLED),
            "expected OPEN_CANCELLED, got {result:?}"
        );
        assert_eq!(
            std::fs::read_to_string(proto_path.join("arcform.yaml")).unwrap(),
            manifest_before,
            "cancelled add_sources must restore arcform.yaml via FilesBefore"
        );
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("pid file written")
            .trim()
            .parse()
            .expect("numeric pid");
        let still_alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(!still_alive, "slow-arc child {pid} survived cancellation");
    }

    #[test]
    fn step_names_and_refused_step_file_see_inside_blocks() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "\
name: blocked
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: load_prices
        sql: models/load_prices.sql
  - name: tail
    sql: models/tail.sql
",
        )
        .expect("write manifest");
        let names = step_names(dir.path());
        assert!(
            names.contains(&"gate".to_string())
                && names.contains(&"load_prices".to_string())
                && names.contains(&"tail".to_string()),
            "step_names must include blocks and inner steps: {names:?}"
        );

        let inner_path = dir.path().join("models/load_prices.sql");
        let log = format!(
            "error: could not read {}: Permission denied (os error 13)",
            inner_path.display()
        );
        assert_eq!(
            refused_step_file(dir.path(), &log),
            Some(
                std::path::absolute(dir.path())
                    .unwrap_or_else(|_| dir.path().to_path_buf())
                    .join("models/load_prices.sql")
            ),
            "refused_step_file must recognise an inner step's SQL file"
        );
    }
}
