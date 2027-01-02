//! **A preview run writes no file for the analyst.** Brightfield runs a
//! Protocol by itself to make the tables it shows: when an own-files Protocol
//! opens, when a file or a join is added to it, and when the canvas moves to a
//! node no run has reached. A step whose SQL is `COPY ... TO` or `EXPORT
//! DATABASE`, or whose operator writes or publishes a file (`PUBLISHERS`),
//! would do so on each of those, so such a preview leaves the writing out, and
//! the file is left to the analyst's Run.
//!
//! arc runs a whole manifest, and runs the manifest of the folder it works in.
//! So a preview of a Protocol that writes a file runs in a **stand-in** folder:
//! links to everything in the Protocol's own, an `arcform.yaml` without the
//! writing, and the Protocol's database named by its path. The tables land where
//! the Protocol reads them, and the run's record under the Protocol's `build/`.
//! arc does not record a step left out as done. When a preview remakes a table
//! such a step uses, what arc recorded of the step in an earlier run is marked out
//! of date, so the next Run does not skip it as current (`Without::to_run_again`).
//!
//! What is left out:
//!
//! - a step whose SQL only writes a file, or whose operator writes or publishes
//!   one;
//! - the writing statements of a step that also makes a table, which runs
//!   without them;
//! - such a step whole, when its SQL does not rebuild its tables from scratch
//!   ([`rebuilds`], read from arc's reading of it) or a step that follows from
//!   it does not, since the next Run
//!   would repeat it;
//! - a step that reads a file one of those would write and that is not on disk
//!   yet, and each step that reads or changes what such a step makes, since the
//!   run would stop at it;
//! - a step that changes a table in place, such as by adding rows, and reads
//!   such a file or follows from a step that does, since the next Run would do
//!   so again;
//! - a step that reads such a file and has run before, whether or not the file
//!   is there, with each step that has run and reads, makes or changes the same
//!   tables, which stand as they are until the next Run.
//!
//! A step left to the analyst's Run is left out the same way, in the same
//! stand-in: one whose operator sends rows to a service (`SENDS_ROWS`), one
//! that runs a nested Protocol holding such a step, and one that reads a
//! downloaded asset pack this machine does not have, which arc would refuse the
//! whole run for (`steps_without_their_pack`). Each step that reads its table
//! waits for Run with it.
//!
//! A hook is left out for the same reasons.
//!
//! The names of the steps left out are kept with the mark that the run is a
//! preview ([`crate::run::mark_preview_without`]), so the window still takes the
//! record on and shows them as not run. A Protocol that writes no file, has no
//! step left to Run and connects to no database is previewed in its own folder
//! as it stands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use brightfield_protocol::sql_assets::{mentions, string_literals};

use crate::sql_reading::{file_writes, may_write_a_file, rebuilds};
use serde_yaml::Value;

use crate::run::{Finished, Run, Runner};

/// What a preview says when it cannot run without writing a file.
pub const NOT_PREVIEWED: &str =
    "This Protocol has a step that writes a file, so Brightfield could not preview it. Click Run \
     to run it.";

/// What a preview says when it cannot run in a stand-in for a database
/// connection (and no step writes a file).
pub const NOT_PREVIEWED_DATABASE: &str =
    "This Protocol connects to a database, so Brightfield could not preview it. Click Run to run \
     it.";

/// What a preview says when it cannot run without a step only Run runs, in a Protocol that
/// writes no file: one that sends values to a service, or reads a download this computer
/// does not have.
pub const NOT_PREVIEWED_ONLY_RUN: &str =
    "This Protocol has a step that only Run runs, so Brightfield could not preview it. Click \
     Run to run it.";

/// Whether `log` is one of the stand-in refusal sentences above.
#[must_use]
pub(crate) fn is_not_previewed(log: &str) -> bool {
    log == NOT_PREVIEWED || log == NOT_PREVIEWED_DATABASE || log == NOT_PREVIEWED_ONLY_RUN
}

/// The sentence a held preview says: that a step writes a file where one does, else that a
/// step is left to Run where one is (`only_run`), else that the Protocol connects to a
/// database.
fn said(writes_a_file: bool, only_run: bool) -> &'static str {
    if writes_a_file {
        NOT_PREVIEWED
    } else if only_run {
        NOT_PREVIEWED_ONLY_RUN
    } else {
        NOT_PREVIEWED_DATABASE
    }
}

/// Step mappings inside `manifest`'s `steps:` list, descending into blocks.
fn yaml_steps(manifest: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    if let Some(steps) = manifest.get("steps").and_then(Value::as_sequence) {
        for step in steps {
            out.push(step);
            if let Some(inner) = step.get("steps").and_then(Value::as_sequence) {
                out.extend(inner.iter());
            }
        }
    }
    out
}

/// Remove steps (or blocks) whose names are in `left_out` from `steps`, descending
/// into blocks. Removing a block adds its inner steps to `left_out`, and a block
/// left empty after stripping inner steps is dropped with its name added to `left_out`
/// and returned in the list of newly emptied blocks.
fn retain_steps_without(steps: &mut Vec<Value>, left_out: &mut BTreeSet<String>) -> Vec<String> {
    let mut kept = Vec::with_capacity(steps.len());
    let mut emptied = Vec::new();
    for mut step in std::mem::take(steps) {
        let name = name_of(&step).to_string();
        if let Some(inner) = step.get_mut("steps").and_then(Value::as_sequence_mut) {
            if left_out.contains(&name) {
                for child in inner.iter() {
                    left_out.insert(name_of(child).to_string());
                }
                continue;
            }
            inner.retain(|child| !left_out.contains(name_of(child)));
            if inner.is_empty() {
                left_out.insert(name.clone());
                emptied.push(name);
                continue;
            }
            kept.push(step);
        } else if !left_out.contains(&name) {
            kept.push(step);
        }
    }
    *steps = kept;
    emptied
}

/// The steps of the Protocol in `dir` that read a downloaded asset pack this machine lacks
/// or holds corrupt, by arc's own preflight. A run is never given leave to download, and arc
/// refuses the whole of one that would need to, so a preview leaves these steps to Run, where
/// the window asks first (`docs/downloaded-assets.md`). Empty when no step names an operator,
/// and for a manifest arc cannot load, whose reason arc gives when the preview runs.
///
/// The caller holds the folder's run lock: the preflight reads arc's record of what has run
/// from the Protocol's database, which it cannot open while another process runs the Protocol.
///
/// # Errors
///
/// What the preflight said, in arc's words less the `error:` the job takes off its first
/// line, when it could not be read. The preview is then held, since a run with a pack
/// missing would be refused whole.
fn steps_without_their_pack(dir: &Path, runner: &Runner) -> Result<BTreeSet<String>, String> {
    let names_an_operator = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
        .ok()
        .and_then(|text| serde_yaml::from_str::<Value>(&text).ok())
        .is_some_and(|manifest| {
            let hooks = manifest.get("hooks").and_then(Value::as_mapping);
            yaml_steps(&manifest)
                .into_iter()
                .chain(hooks.into_iter().flat_map(|hooks| hooks.values()))
                .any(|step| step.get("op").is_some())
        });
    if !names_an_operator || arc::spec::Manifest::load(dir).is_err() {
        return Ok(BTreeSet::new());
    }
    let report = crate::assets::PreflightJob::begin(runner, dir, || {}).wait()?;
    let lacking = report
        .auto_download
        .iter()
        .chain(&report.confirm_required)
        .chain(&report.corrupt)
        .flat_map(|pack| pack.steps.iter().cloned());
    Ok(lacking
        .chain(report.unknown_pins.iter().flat_map(|pin| pin.steps.clone()))
        .collect())
}

/// What the pack check said (`why`), as arc printed it, when it names a file the system
/// refused: the job takes `error:` off the first line, and the window reads a refused file
/// from under that word (`refusal::refusal_in_engine_text`).
fn names_a_refused_file(why: &str) -> Option<String> {
    let said = format!("error: {why}");
    crate::refusal::refusal_in_engine_text(&said).map(|_| said)
}

/// What arc says of a run it refuses because a step's pack is not installed and the run may
/// not download it (`LocalAssetDownloadRefused` in arc's `error.rs`, at the revision
/// `Cargo.toml` pins), which `a_run_arc_refuses_for_a_missing_pack_says_so_in_these_words`
/// holds to what the pinned arc prints.
pub const ARC_REFUSES_A_DOWNLOAD: &str = "this run may not download packs";

/// The preview `finished` as the window is told of it: one arc refused for a pack that is
/// not installed is a preview that was not run ([`NOT_PREVIEWED_ONLY_RUN`]), so an open
/// carries on over the tables the last run made. The preflight names the steps that lack a
/// pack by what the Protocol's own manifest would run, and the stand-in may run more: a step
/// run without its writing is new to arc, and so is each step after it.
///
/// arc refuses such a run before its first step and leaves no record of it, so a run that
/// has a record is told as it is: one whose nested Protocol (`run_protocol`) was refused a
/// download part-way through ran the steps before it, and its failure is arc's to say.
fn past_a_missing_pack(dir: &Path, finished: Finished) -> Finished {
    if finished.succeeded
        || finished.record.is_some()
        || !finished.log.contains(ARC_REFUSES_A_DOWNLOAD)
    {
        return finished;
    }
    held(dir, &finished.log, NOT_PREVIEWED_ONLY_RUN)
}

/// How many Protocols deep a nested one is looked into for a step that sends rows; past it
/// the nested Protocol counts as sending.
const NESTED_DEPTH: usize = 8;

/// Whether a step of the Protocol in `dir` whose operator is `op` sends rows to a service
/// when it runs: `op` is one of [`SENDS_ROWS`], or it runs the nested Protocol `protocol`
/// names (`run_protocol`) with
/// such a step in it, at any depth. A nested Protocol that is not a folder beside this one,
/// or cannot be read, counts as sending
/// (`a_step_that_runs_a_protocol_that_sends_rows_is_left_to_run`).
pub(crate) fn sends_rows(dir: &Path, op: &str, protocol: Option<&str>) -> bool {
    sends_rows_at(dir, op, protocol, 0)
}

fn sends_rows_at(dir: &Path, op: &str, protocol: Option<&str>, depth: usize) -> bool {
    let op = op_name(op);
    if SENDS_ROWS.contains(&op) {
        return true;
    }
    if op != "run_protocol" {
        return false;
    }
    let Some(protocol) = protocol.filter(|p| p.starts_with("./") || p.starts_with("../")) else {
        return true;
    };
    if depth >= NESTED_DEPTH {
        return true;
    }
    let child = dir.join(protocol);
    let Some(manifest) = std::fs::read_to_string(child.join(arc::spec::MANIFEST_FILENAME))
        .ok()
        .and_then(|text| serde_yaml::from_str::<Value>(&text).ok())
    else {
        return true;
    };
    let hooks = manifest.get("hooks").and_then(Value::as_mapping);
    yaml_steps(&manifest)
        .into_iter()
        .chain(hooks.into_iter().flat_map(|hooks| hooks.values()))
        .any(|step| {
            let protocol = step
                .get("with")
                .and_then(|with| with.get("protocol"))
                .and_then(Value::as_str);
            step.get("op")
                .and_then(Value::as_str)
                .is_some_and(|op| sends_rows_at(&child, op, protocol, depth + 1))
        })
}

/// The manifest's hooks, which may each run a SQL file.
const HOOKS: [&str; 4] = ["on_init", "on_success", "on_failure", "on_exit"];

/// **Run the Protocol in `dir` as a preview** and wait for it, writing no file
/// for the analyst, and mark the run as a preview. The caller holds the
/// Protocol's database lock.
///
/// A Protocol that cannot be run without writing one is not run, and says
/// [`NOT_PREVIEWED`].
#[must_use]
pub fn run(dir: &Path, runner: &Runner) -> Finished {
    run_in(dir, runner, false, None).unwrap_or_else(|| Finished {
        record: None,
        log: String::new(),
        succeeded: false,
    })
}

/// [`run`], returning `None` if `cancelled` is raised before or while the
/// preview runs (killing and reaping any in-flight `arc` subprocess).
pub(crate) fn run_unless_cancelled(
    dir: &Path,
    runner: &Runner,
    cancelled: &AtomicBool,
) -> Option<Finished> {
    run_in(dir, runner, false, Some(cancelled))
}

/// [`run`] for a scratch copy of a Protocol, `dir`: a file written inside the
/// copy is not the analyst's, so it is written, for a step that reads it. One
/// that would land outside the copy is left out, and so is any lake.
#[must_use]
pub(crate) fn run_in_a_copy(dir: &Path, runner: &Runner) -> Finished {
    run_in(dir, runner, true, None).unwrap_or_else(|| Finished {
        record: None,
        log: String::new(),
        succeeded: false,
    })
}

/// How many previews of each Protocol folder this process has started, by the
/// folder's resolved path.
static STARTED: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());

/// How many previews of the Protocol in `dir`, a resolved path, this process
/// has started. A preview makes the Protocol's tables again, so a count that
/// has moved says that what was read of them before may no longer hold.
pub(crate) fn started_in(dir: &Path) -> u64 {
    let started = STARTED.lock().unwrap_or_else(PoisonError::into_inner);
    started.get(dir).copied().unwrap_or_default()
}

/// Count a preview of the Protocol in `dir`, about to make its tables.
pub(crate) fn count_started(dir: &Path) {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut started = STARTED.lock().unwrap_or_else(PoisonError::into_inner);
    *started.entry(dir).or_default() += 1;
}

fn run_in(
    dir: &Path,
    runner: &Runner,
    a_copy: bool,
    cancelled: Option<&AtomicBool>,
) -> Option<Finished> {
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    // A refused run ends at once, unrun, saying why, whoever has the turn.
    if crate::trust::refuses_run(dir) {
        return match cancelled {
            Some(flag) => Run::run_to_end_unless_cancelled(runner, dir, true, flag),
            None => Some(Run::begin(runner, dir, || {}).wait()),
        };
    }
    // Held from before arc's record is read, which cannot be done while another
    // process runs the Protocol
    // (`a_preview_waits_its_turn_to_read_what_has_run`), until that record is
    // put right below, so a run in another Brightfield process neither meets
    // that write nor reads the record before it
    // (`a_preview_keeps_its_turn_until_the_steps_it_left_out_are_forgotten`).
    let lock = match cancelled {
        Some(flag) => crate::run_lock::wait_unless_cancelled(dir, flag)?,
        None => crate::run_lock::wait(dir),
    };
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    let packless = match steps_without_their_pack(dir, runner) {
        Ok(packless) => packless,
        Err(why) => {
            // A file the system refuses is the window's to name, as it is when the run
            // meets it.
            if let Some(log) = names_a_refused_file(&why) {
                return Some(Finished {
                    record: None,
                    log,
                    succeeded: false,
                });
            }
            let why = format!("arc could not say which packs its steps lack: {why}");
            return Some(held(dir, &why, NOT_PREVIEWED_ONLY_RUN));
        }
    };
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    // Whether a step is left to Run, for what a held preview says.
    let mut only_run = false;
    let without = match Without::reading(dir, a_copy, &packless, &mut only_run) {
        Ok(Some(without)) => without,
        Ok(None) => {
            // The run takes its own turn, and would wait for this one.
            drop(lock);
            if !a_copy {
                count_started(dir);
            }
            let finished = match cancelled {
                Some(flag) => Run::run_to_end_unless_cancelled(runner, dir, true, flag)?,
                None => Run::begin(runner, dir, || {}).wait(),
            };
            crate::run::mark_preview(dir, &finished);
            return Some(past_a_missing_pack(dir, finished));
        }
        Err(err) => {
            return Some(held(
                dir,
                err.message(),
                said(err.writes_a_file(), only_run),
            ))
        }
    };
    let said = said(without.writes_a_file, only_run);
    let before = match crate::own_files::step_records(&without.db) {
        Ok(before) => before,
        Err(why) => return Some(held(dir, &why, said)),
    };
    // Asked again, since trust may have been taken back during the wait: the
    // stand-in is at a path no trust record names.
    if crate::trust::refuses_run(dir) {
        drop(lock);
        return match cancelled {
            Some(flag) => Run::run_to_end_unless_cancelled(runner, dir, true, flag),
            None => Some(Run::begin(runner, dir, || {}).wait()),
        };
    }
    let stand_in = match StandIn::make(dir, &without) {
        Ok(stand_in) => stand_in,
        Err(why) => return Some(held(dir, &why, said)),
    };
    // A run waits for this process's reads of the database, and holds the
    // folders the Protocol reads, by the folder it is given.
    if let Some(flag) = cancelled {
        if !crate::protocol_panels::wait_for_db_reads_unless_cancelled(dir, flag) {
            return None;
        }
    } else {
        crate::protocol_panels::wait_for_db_reads(dir);
    }
    let _hold = crate::run::hold_for(dir);
    let _values = crate::run_params::lend(dir, stand_in.folder());
    if !a_copy {
        count_started(dir);
    }
    let Some(mut finished) = (match cancelled {
        Some(flag) => Run::run_to_end_unless_cancelled(runner, stand_in.folder(), false, flag),
        None => Some(Run::finish_under(&lock, runner, stand_in.folder())),
    }) else {
        // The killed `arc` child may have committed one or more upstream steps
        // to `without.db` before stopping; invalidate any affected left-out
        // downstream steps while `lock` is still held so the next Run does not
        // skip them and leave stale outputs on disk.
        let stopped = Finished {
            record: None,
            log: String::new(),
            succeeded: false,
        };
        if let Ok(names) = without.to_run_again(dir, &stopped, &before) {
            let _ = crate::own_files::forget_steps(&without.db, &names);
        }
        drop(lock);
        return None;
    };
    if let Err(e) = stand_in.bring_back(dir) {
        eprintln!(
            "could not keep what a preview made in {}: {e}",
            dir.display()
        );
    }
    finished.record = finished
        .record
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| crate::run::runs_dir(dir).join(name));
    finished.log = stand_in.in_the_protocols_words(&finished.log, dir);
    crate::run::mark_preview_without(dir, &finished, &without.left_out);
    // arc judges the step by its own SQL and file, which a preview that makes
    // its tables afresh does not change, and would skip it on the next Run.
    let again = without.to_run_again(dir, &finished, &before);
    if let Err(e) = again.and_then(|names| crate::own_files::forget_steps(&without.db, &names)) {
        finished.succeeded = false;
        finished.log = format!("Brightfield could not finish the preview: {e}");
    }
    drop(lock);
    Some(past_a_missing_pack(dir, finished))
}

/// The steps the run `finished` has a record of and did not skip; `None` when it
/// has no record.
fn not_skipped(finished: &Finished) -> Option<BTreeSet<String>> {
    let view = brightfield_protocol::load_contract(finished.record.as_deref()?).ok()?;
    Some(
        view.steps
            .iter()
            .filter(|(_, step)| step.state != brightfield_protocol::contract::StepState::Skipped)
            .map(|(name, _)| name.clone())
            .collect(),
    )
}

/// A preview not run because it could write a file, reach a database or run a step left to
/// Run, which `said` says ([`said`]); `why` goes to the console.
fn held(dir: &Path, why: &str, said: &str) -> Finished {
    eprintln!("no preview of {}: {why}", dir.display());
    Finished {
        record: None,
        log: said.to_string(),
        succeeded: false,
    }
}

/// Why [`Without::of`] could not build a stand-in manifest.
#[derive(Debug)]
enum WithoutErr {
    /// Deterministic structural refusal (`inputs:`, `../`, [`REFUSES_LINKS`],
    /// or unreadable SQL): `preview_writes::run` returns `NOT_PREVIEWED` without
    /// spawning `arc`.
    Structural { why: String, writes_a_file: bool },
    /// Transient or database-read error (such as another process holding the
    /// DuckDB write lock): secret checks must fail closed.
    Transient { why: String, writes_a_file: bool },
}

impl WithoutErr {
    fn message(&self) -> &str {
        match self {
            Self::Structural { why, .. } | Self::Transient { why, .. } => why,
        }
    }

    fn writes_a_file(&self) -> bool {
        match self {
            Self::Structural { writes_a_file, .. } | Self::Transient { writes_a_file, .. } => {
                *writes_a_file
            }
        }
    }
}

/// A Protocol's manifest without its writing.
struct Without {
    /// The manifest, naming the Protocol's database by its path.
    manifest: String,
    /// The steps left out of it.
    left_out: BTreeSet<String>,
    /// The SQL files it names in place of the Protocol's own, with their text:
    /// steps that write a file and also make a table.
    files: Vec<(String, String)>,
    /// The Protocol's database.
    db: PathBuf,
    /// Whether any step or hook wrote a file (decides the refusal sentence).
    writes_a_file: bool,
}

/// The operators that write a file or publish one for others to read, each with
/// the `with:` keys that say where, on this machine or at an address: the
/// operators arc stages as `publish`, less those that only check a file
/// (`every_operator_arc_stages_as_publish_is_left_out_or_only_checks`).
///
/// An operator that fetches, unpacks or models writes a file too, but as a step
/// on the way to a table, and a preview runs it.
const PUBLISHERS: [(&str, &[&str]); 10] = [
    ("parquet_export", &["dest", "descriptor_out"]),
    ("datapackage_describe", &["out"]),
    ("describe_write", &["dictionary", "schema", "lineage"]),
    ("ducklake_write", &["local_catalog"]),
    ("ducklake_publish", &["catalog"]),
    ("lake_descriptor", &["out", "all"]),
    ("opendal_put", &["to"]),
    ("archive_create", &["dest"]),
    ("stata_write", &["dest"]),
    ("google_sheets_write", &["spreadsheet"]),
];

/// Whether the operator `op` may write somewhere other than this machine,
/// whatever its `with:` keys name: a lake, whose catalogue may be on a server,
/// a remote store, or a Google Sheets spreadsheet. A preview leaves such a
/// step out even where it runs in a copy of the Protocol's folder
/// (`a_step_that_sends_or_publishes_elsewhere_is_left_out_of_a_copy`).
fn writes_elsewhere(op: &str) -> bool {
    let name = op_name(op);
    name.starts_with("ducklake_") || matches!(name, "opendal_put" | "google_sheets_write")
}

/// The operators that send the analyst's rows to a host of someone else's: `reconcile` posts
/// each value of a column to a reference service. Only the analyst's Run sends them, so a
/// preview leaves such a step out wherever it would run, a copy included, with the steps that
/// read its table (`a_step_that_sends_rows_to_a_service_is_left_to_run_with_what_reads_it`),
/// and a step that runs a nested Protocol holding one ([`sends_rows`]).
pub(crate) const SENDS_ROWS: [&str; 1] = ["reconcile"];

/// The operators arc refuses to run where a folder they write under is a link
/// out of the Protocol's, as `build/` is in the stand-in.
const REFUSES_LINKS: [&str; 15] = [
    "run_protocol",
    "ydf",
    "ydf_apply",
    "model_store",
    "opendal_list",
    "archive_create",
    "stata_write",
    "statsforecast",
    "surprise",
    "hmmlearn",
    "highs",
    "sklearn_mlp",
    "rules",
    "reduce_columns",
    "find_topics",
];

/// The operator `op` names, with or without a version.
fn op_name(op: &str) -> &str {
    op.split_once('@').map_or(op, |(name, _)| name).trim()
}

/// Whether arc refuses to run `step` over the stand-in's links: one of
/// [`REFUSES_LINKS`], or an operator arc runs over links except with a setting
/// that has it check a folder as those do. `archive_extract` asked to remove
/// what an earlier extraction left checks that the folder it clears is inside
/// the Protocol's, and `http_fetch` sending a file as the request's body checks
/// that the file is.
fn refuses_links(step: &Value) -> bool {
    let Some(op) = step.get("op").and_then(Value::as_str).map(op_name) else {
        return false;
    };
    let set = |key: &str| step.get("with").and_then(|with| with.get(key));
    match op {
        "archive_extract" => set("remove_stale").and_then(Value::as_bool) == Some(true),
        "http_fetch" => set("body_file").is_some_and(|file| !file.is_null()),
        _ => REFUSES_LINKS.contains(&op),
    }
}

/// The `with:` keys naming what the operator `op`, as a step writes it with or
/// without a version, publishes; `None` when it is not one of [`PUBLISHERS`].
fn published_by(op: &str) -> Option<&'static [&'static str]> {
    let name = op_name(op);
    PUBLISHERS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, keys)| *keys)
}

/// Whether `op` (with or without `@version`) is one of [`PUBLISHERS`]: an
/// operator that writes or publishes a file, archive, lake, or remote sheet
/// whose output is summarised in the Inspector after Run.
#[must_use]
pub(crate) fn is_publisher_op(op: &str) -> bool {
    published_by(op).is_some()
}

/// `path` without a leading `./`, nor the `ducklake:` a lake's catalogue may
/// be named with.
fn plain(path: &str) -> &str {
    path.strip_prefix("ducklake:")
        .unwrap_or(path)
        .trim_start_matches("./")
}

/// The name of the step `step`.
fn name_of(step: &Value) -> &str {
    step.get("name").and_then(Value::as_str).unwrap_or_default()
}

/// A destination a left-out step would write to.
struct WrittenTarget {
    path: String,
    is_dir: bool,
    /// Original unexpanded `{{column}}` template text when this target came from a `for_each`
    /// export, so a reader using the same raw template (including a bare `{{dest}}`) still
    /// matches even when `*` would not.
    raw: Option<String>,
}

/// Whether the literal `read` names the written `file`: the same path, a file
/// inside it when it is a folder, or a glob it may match.
#[cfg(test)]
fn names(read: &str, file: &str) -> bool {
    names_target(read, file, file.ends_with('/'))
}

/// Whether two glob/path segments can match the same concrete segment (either side holding
/// wildcards).
fn segments_may_meet(a: &str, b: &str) -> bool {
    a == b
        || crate::share_protocol::glob_parts_match(&[a.to_string()], &[b.to_string()])
        || crate::share_protocol::glob_parts_match(&[b.to_string()], &[a.to_string()])
}

/// Whether a wildcard target `pattern` (from a table- or file-backed `for_each` export, with
/// `is_dir` when it writes a directory) can match the reader path or glob `read`.
///
/// For directory targets (such as `exports/*`), any read whose leading path segments meet
/// `pattern` matches (including deeper files `exports/EU/year=2024/data.parquet` and globs
/// `exports/EU/**/*.parquet`). File targets (such as `exports/*.csv`) match paths of
/// compatible depth.
fn pattern_target_matches_read(pattern: &str, read: &str, is_dir: bool) -> bool {
    if pattern.is_empty()
        || read.is_empty()
        || pattern.contains("://") != read.contains("://")
        || pattern.starts_with('/') != read.starts_with('/')
        || crate::share_protocol::is_bare_top_level_wildcard(pattern)
        || crate::share_protocol::is_bare_top_level_wildcard(read)
    {
        return false;
    }
    let t_parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    let r_parts: Vec<&str> = read.split('/').filter(|p| !p.is_empty()).collect();
    if t_parts.is_empty() || r_parts.is_empty() {
        return false;
    }
    if glob_matches_path(read, pattern, is_dir) || glob_matches_path(pattern, read, is_dir) {
        return true;
    }
    if is_dir {
        if r_parts.len() >= t_parts.len()
            && !t_parts.contains(&"**")
            && !r_parts[..t_parts.len()].contains(&"**")
        {
            return t_parts
                .iter()
                .zip(&r_parts[..t_parts.len()])
                .all(|(t, r)| segments_may_meet(t, r));
        }
        if let Some(star_pos) = r_parts.iter().position(|p| *p == "**") {
            let prefix_len = star_pos.min(t_parts.len());
            return t_parts[..prefix_len]
                .iter()
                .zip(&r_parts[..prefix_len])
                .all(|(t, r)| segments_may_meet(t, r));
        }
        false
    } else {
        if r_parts.len() == t_parts.len() && !t_parts.contains(&"**") && !r_parts.contains(&"**") {
            return t_parts
                .iter()
                .zip(&r_parts)
                .all(|(t, r)| segments_may_meet(t, r));
        }
        if let Some(star_pos) = r_parts.iter().position(|p| *p == "**") {
            let suffix_len = r_parts.len() - star_pos - 1;
            if star_pos + suffix_len <= t_parts.len() {
                let prefix_ok = t_parts[..star_pos]
                    .iter()
                    .zip(&r_parts[..star_pos])
                    .all(|(t, r)| segments_may_meet(t, r));
                let suffix_ok = t_parts[t_parts.len() - suffix_len..]
                    .iter()
                    .zip(&r_parts[star_pos + 1..])
                    .all(|(t, r)| segments_may_meet(t, r));
                return prefix_ok && suffix_ok;
            }
        }
        false
    }
}

/// Whether the literal `read` names the written target `file` (which writes a
/// directory when `is_dir` is true): the same path, a path inside it, or a glob
/// that matches it (or, for a directory target, any strict prefix of the glob's
/// segments matching the directory; or, for a pattern target from a `for_each`
/// export, `file` meeting `read`).
fn names_target(read: &str, file: &str, is_dir: bool) -> bool {
    let (read, file) = (plain(read), plain(file));
    let folder = file.trim_end_matches('/');
    read == file
        || (!folder.is_empty()
            && (read == folder
                || read
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/'))))
        || glob_matches_path(read, folder, is_dir)
        || (folder.contains('*') && pattern_target_matches_read(folder, read, is_dir))
}

/// Expand a `{{column}}` template destination from a `for_each` block into concrete
/// [`WrittenTarget`]s when `for_each.values` are written inline, or into a `*` pattern
/// target when the list comes from a table or file, sharing the expansion rules with
/// [`crate::share_protocol`]
/// (`emptying_a_for_each_block_leaves_out_readers_of_its_items_table_until_landed`).
fn expand_for_each_targets(
    path: &str,
    is_dir: bool,
    for_each: Option<&arc::spec::ForEach>,
) -> Vec<WrittenTarget> {
    let Some(fe) = for_each.filter(|_| path.contains("{{")) else {
        return vec![WrittenTarget {
            path: path.to_string(),
            is_dir,
            raw: None,
        }];
    };
    if let Some(paths) = crate::share_protocol::expand_inline_for_each(path, fe) {
        return paths
            .into_iter()
            .map(|p| WrittenTarget {
                path: p,
                is_dir,
                raw: None,
            })
            .collect();
    }
    let pattern = crate::share_protocol::expand_template_placeholders(path, true).into_owned();
    vec![WrittenTarget {
        path: pattern,
        is_dir,
        raw: Some(path.to_string()),
    }]
}

/// Expand a reader literal from a step inside an optional `for_each` block into the concrete
/// paths (for inline `values:`) or wildcard pattern (for table/file lists) it reads.
fn expand_reader_literal(raw: &str, for_each: Option<&arc::spec::ForEach>) -> Vec<String> {
    let Some(fe) = for_each.filter(|_| raw.contains("{{")) else {
        return vec![raw.to_string()];
    };
    if let Some(paths) = crate::share_protocol::expand_inline_for_each(raw, fe) {
        return paths;
    }
    vec![crate::share_protocol::expand_template_placeholders(raw, true).into_owned()]
}

/// Whether at least one file or folder inside `dir` matches the wildcard `pattern`
/// (from a table- or file-backed `for_each` export destination).
fn pattern_exists_on_disk(dir: &Path, pattern: &str, is_dir: bool) -> bool {
    let pattern = plain(pattern).trim_end_matches('/');
    let parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return false;
    }
    let fixed_len = parts
        .iter()
        .take_while(|p| !p.contains('*') && !p.contains('?') && !p.contains('['))
        .count();
    let mut start = dir.to_path_buf();
    for seg in &parts[..fixed_len] {
        start.push(seg);
    }
    if !start.exists() {
        return false;
    }
    fn walk(
        root: &Path,
        current: &Path,
        pattern: &str,
        is_dir: bool,
        remaining_depth: usize,
    ) -> bool {
        let Ok(entries) = std::fs::read_dir(current) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if glob_matches_path(pattern, &rel_str, is_dir) && (!is_dir || path.is_dir()) {
                return true;
            }
            if remaining_depth > 0
                && entry
                    .file_type()
                    .is_ok_and(|ft| ft.is_dir() && !ft.is_symlink())
                && walk(root, &path, pattern, is_dir, remaining_depth - 1)
            {
                return true;
            }
        }
        false
    }
    let max_depth = if parts.contains(&"**") {
        16
    } else {
        parts.len().saturating_sub(fixed_len).saturating_sub(1)
    };
    walk(dir, &start, pattern, is_dir, max_depth)
}

/// Whether the glob `pattern` matches `path`, segment by segment, supporting
/// `*`, `?`, `[...]` classes, and `**` across folders. When `is_dir` is true,
/// a trailing `/` on `pattern` is trimmed and any strict leading prefix of
/// `pattern` matching `path` also counts (so `out/*/*.parquet`, `*/*.parquet`,
/// and `**/*.parquet` match an exported directory `out/2025` or `exports`).
///
/// Bare `*` or `**` literals (common in SQL such as `replace(x, '*', '')`) are
/// not treated as file globs, and relative globs do not match absolute paths
/// or remote URLs.
fn glob_matches_path(pattern: &str, path: &str, is_dir: bool) -> bool {
    if path.is_empty()
        || !pattern.contains(['*', '?', '['])
        || pattern.bytes().all(|b| b == b'*')
        || pattern.starts_with('/') != path.starts_with('/')
        || pattern.contains("://") != path.contains("://")
    {
        return false;
    }
    let pattern = if is_dir {
        pattern.trim_end_matches('/')
    } else {
        pattern
    };
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').collect();
    if crate::share_protocol::glob_parts_match(&pattern_parts, &path_parts) {
        return true;
    }
    is_dir
        && (1..pattern_parts.len()).any(|prefix_len| {
            crate::share_protocol::glob_parts_match(&pattern_parts[..prefix_len], &path_parts)
        })
}

/// Candidate path and glob tokens from a shell `command:` string: unquoted and
/// quoted words split on whitespace and shell operators, right-hand sides of
/// `KEY=value` / `--flag=value` assignments, and tokens inside quoted nested
/// scripts (such as `sh -c 'wc b.csv'` or `python3 -c "open('b.csv', 'r')"`).
fn command_words(command: &str, out: &mut Vec<String>) {
    command_words_depth(command, 0, out);
}

fn command_words_depth(command: &str, depth: usize, out: &mut Vec<String>) {
    const MAX_DEPTH: usize = 2;
    let mut chars = command.chars().peekable();
    let mut word = String::new();
    let mut quoted_segments: Vec<String> = Vec::new();
    let mut in_word = false;

    let flush = |word: &mut String,
                 quoted_segments: &mut Vec<String>,
                 in_word: &mut bool,
                 out: &mut Vec<String>| {
        if !*in_word {
            return;
        }
        *in_word = false;
        let full = std::mem::take(word);
        if !full.is_empty() {
            if let Some((lhs, rhs)) = full.split_once('=') {
                if !lhs.is_empty() && !lhs.contains('/') && !rhs.is_empty() {
                    out.push(rhs.to_string());
                }
            }
            out.push(full.clone());
        }
        for seg in quoted_segments.drain(..) {
            if !seg.is_empty() && seg != full {
                if let Some((lhs, rhs)) = seg.split_once('=') {
                    if !lhs.is_empty() && !lhs.contains('/') && !rhs.is_empty() {
                        out.push(rhs.to_string());
                    }
                }
                out.push(seg.clone());
            }
            if depth < MAX_DEPTH
                && seg.chars().any(|c| {
                    c.is_ascii_whitespace()
                        || matches!(
                            c,
                            '\'' | '"' | ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`'
                        )
                })
            {
                command_words_depth(&seg, depth + 1, out);
            }
        }
    };

    while let Some(ch) = chars.next() {
        match ch {
            // Shell comment at the start of a word runs to end of line.
            '#' if !in_word => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            c if c.is_ascii_whitespace()
                || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')' | '`') =>
            {
                flush(&mut word, &mut quoted_segments, &mut in_word, out);
            }
            '\'' => {
                in_word = true;
                let mut seg = String::new();
                for next in chars.by_ref() {
                    if next == '\'' {
                        break;
                    }
                    seg.push(next);
                }
                word.push_str(&seg);
                quoted_segments.push(seg);
            }
            '"' => {
                in_word = true;
                let mut seg = String::new();
                while let Some(next) = chars.next() {
                    if next == '"' {
                        break;
                    }
                    if next == '\\' {
                        if let Some(&escaped) = chars.peek() {
                            if matches!(escaped, '"' | '\\' | '$' | '`' | '\n') {
                                chars.next();
                                if escaped != '\n' {
                                    seg.push(escaped);
                                }
                                continue;
                            }
                        }
                    }
                    seg.push(next);
                }
                word.push_str(&seg);
                quoted_segments.push(seg);
            }
            '\\' => {
                if let Some(escaped) = chars.next() {
                    if escaped != '\n' {
                        in_word = true;
                        word.push(escaped);
                    }
                }
            }
            _ => {
                in_word = true;
                word.push(ch);
            }
        }
    }
    flush(&mut word, &mut quoted_segments, &mut in_word, out);
}

/// The schemes of a store that keeps folders, where a listing's `from` names a
/// folder: arc's own list of them at the revision `Cargo.toml` pins. In a
/// bucket, `from` is the start of a key.
const FOLDER_SCHEMES: [&str; 4] = ["ftp", "sftp", "webhdfs", "swebhdfs"];

/// Whether `step` lists a place in a store that one of `files`, an address a
/// left-out step sends a file to, falls under: an `opendal_list` whose `from`
/// is the start of that address in a bucket, or a folder above it on a server
/// that keeps folders
/// (`a_step_that_sends_or_publishes_elsewhere_is_left_out_of_a_copy`).
fn lists_above(step: &Value, files: &[WrittenTarget]) -> bool {
    let lists = step
        .get("op")
        .and_then(Value::as_str)
        .is_some_and(|op| op_name(op) == "opendal_list");
    let from = step
        .get("with")
        .and_then(|with| with.get("from"))
        .and_then(Value::as_str)
        .filter(|_| lists);
    let Some((scheme, _)) = from.and_then(|from| from.split_once("://")) else {
        return false;
    };
    let from = from.unwrap_or_default();
    if !FOLDER_SCHEMES.contains(&scheme) {
        return files.iter().any(|to| to.path.starts_with(from));
    }
    let folder = from.trim_end_matches('/');
    files.iter().any(|to| {
        to.path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Each string in `value`, at any depth.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => out.push(s.clone()),
        Value::Sequence(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Mapping(map) => map.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

/// Whether a preview of `dir` would run any step or hook that declares a
/// secret, asked of the manifest that is left after leaving out server
/// connections, server-reaching steps, database writes, and file writes.
///
/// Acquires the Protocol's run lock before inspecting `db` so a concurrent
/// Brightfield run never causes a transient lock error. Answers `None` when a
/// preview runs `dir` as it stands (so the caller checks `dir` directly),
/// `Some(false)` when the preview is deterministically refused as
/// `NOT_PREVIEWED` (spawning no `arc` process) or when the remaining manifest
/// declares no secrets, and `Some(true)` when the remaining manifest declares
/// runnable secrets or when any transient, database-read, stand-in, or check
/// error occurs (failing closed).
pub(crate) fn preview_manifest_needs_secrets(runner: &Runner, dir: &Path) -> Option<bool> {
    preview_manifest_needs_secrets_inner(runner, dir, None).unwrap_or(Some(true))
}

/// [`preview_manifest_needs_secrets`], returning `None` if `cancelled` is
/// raised before acquiring the run lock or while `arc secrets check` runs.
pub(crate) fn preview_manifest_needs_secrets_unless_cancelled(
    runner: &Runner,
    dir: &Path,
    cancelled: &AtomicBool,
) -> Option<Option<bool>> {
    preview_manifest_needs_secrets_inner(runner, dir, Some(cancelled))
}

fn preview_manifest_needs_secrets_inner(
    runner: &Runner,
    dir: &Path,
    cancelled: Option<&AtomicBool>,
) -> Option<Option<bool>> {
    let _lock = match cancelled {
        Some(flag) => crate::run_lock::wait_unless_cancelled(dir, flag)?,
        None => crate::run_lock::wait(dir),
    };
    if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    let without = match Without::of(dir, false) {
        Ok(Some(without)) => without,
        Ok(None) => return Some(None),
        // A deterministic structural refusal means `preview_writes::run`
        // returns `NOT_PREVIEWED` without spawning `arc`.
        Err(WithoutErr::Structural { .. }) => return Some(Some(false)),
        // Any transient or database-read error fails closed.
        Err(WithoutErr::Transient { .. }) => return Some(Some(true)),
    };
    let Ok(remaining) = arc::spec::Manifest::from_yaml_str(&without.manifest) else {
        return Some(Some(true));
    };
    let Ok(declared) = arc::spec::required_secrets(&remaining) else {
        return Some(Some(true));
    };
    if declared.is_empty() {
        return Some(Some(false));
    }
    let Ok(stand_in) = StandIn::make(dir, &without) else {
        return Some(Some(true));
    };
    let _values = crate::run_params::lend(dir, stand_in.folder());
    let report = match cancelled {
        Some(flag) => {
            crate::secret_check::check_runnable_unless_cancelled(runner, stand_in.folder(), flag)?
        }
        None => crate::secret_check::check_runnable(runner, stand_in.folder()),
    };
    Some(Some(
        report.map_or(true, |report| !report.secrets.is_empty()),
    ))
}

/// Strip remote file-writing steps, server connections, server-reaching steps
/// and hooks, and database-writing steps and hooks from `manifest` for a
/// copy-based sample secret check, pruning steps outside `needs` first so
/// unrelated `inputs:` or `../` paths never prevent stripping server
/// connections.
pub(crate) fn strip_for_sample_secret_check(
    dir: &Path,
    loaded: &arc::spec::Manifest,
    needs: &crate::node_preview::Upstream,
) -> Result<arc::spec::Manifest, String> {
    let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
        .map_err(|e| e.to_string())?;
    let mut raw: Value = serde_yaml::from_str(&text).map_err(|e| e.to_string())?;
    let has_server = crate::preview_connections::has_server_connection(loaded);
    let has_writable_local = crate::preview_connections::has_writable_local_connection(loaded);
    let has_db_write_op = loaded.leaves().into_iter().any(|s| {
        s.op.as_deref()
            .is_some_and(|op| crate::preview_connections::op_name(op) == "database_write")
    });
    let reading =
        if !loaded.connections.is_empty() || has_server || has_writable_local || has_db_write_op {
            reading_of(dir).unwrap_or_else(|_| arc::spec::ProtocolReading {
                name: loaded.name.clone(),
                steps: Vec::new(),
                assets: Vec::new(),
                warnings: Vec::new(),
                connections: Vec::new(),
            })
        } else {
            arc::spec::ProtocolReading {
                name: loaded.name.clone(),
                steps: Vec::new(),
                assets: Vec::new(),
                warnings: Vec::new(),
                connections: Vec::new(),
            }
        };

    let stays = |to: &str| crate::node_preview::writes_inside(to);
    let writes_outside_copy = |step: &arc::spec::Step| -> bool {
        if let Some(op) = step.op.as_deref() {
            if let Some(keys) = published_by(op) {
                if writes_elsewhere(op) {
                    return true;
                }
                let with = step.with.as_ref();
                let to: Vec<&str> = keys
                    .iter()
                    .filter_map(|key| with?.get(key)?.as_str())
                    .collect();
                return !to.iter().all(|to| stays(to));
            }
        }
        false
    };

    if let Some(hooks) = raw.get_mut("hooks").and_then(Value::as_mapping_mut) {
        for (hook_key, hook_step) in [
            ("on_init", loaded.hooks.on_init.as_ref()),
            ("on_success", loaded.hooks.on_success.as_ref()),
            ("on_failure", loaded.hooks.on_failure.as_ref()),
            ("on_exit", loaded.hooks.on_exit.as_ref()),
        ] {
            if let Some(hook_step) = hook_step {
                let sql = crate::preview_connections::step_sql_text(dir, hook_step);
                if crate::preview_connections::server_reached(
                    loaded,
                    &reading,
                    hook_step,
                    sql.as_deref(),
                )
                .is_some()
                    || crate::preview_connections::hook_written_to(
                        loaded,
                        &reading,
                        hook_key,
                        hook_step,
                        sql.as_deref(),
                    )
                    .is_some()
                    || writes_outside_copy(hook_step)
                {
                    hooks.remove(hook_key);
                }
            }
        }
    }

    let kept_steps: BTreeSet<&str> = loaded
        .leaves()
        .into_iter()
        .filter(|step| {
            let needed = needs.needs(
                &step.name,
                crate::node_preview::file_written(dir, step).as_deref(),
            ) || loaded
                .block_of(&step.name)
                .is_some_and(|block| needs.needs(&block.name, None));
            if !needed {
                return false;
            }
            let sql = crate::preview_connections::step_sql_text(dir, step);
            let touches_server =
                crate::preview_connections::server_reached(loaded, &reading, step, sql.as_deref())
                    .is_some();
            let writes_db =
                crate::preview_connections::written_to(loaded, &reading, &step.name).is_some();
            !touches_server && !writes_db && !writes_outside_copy(step)
        })
        .map(|s| s.name.as_str())
        .collect();

    if let Some(steps) = raw.get_mut("steps").and_then(Value::as_sequence_mut) {
        let mut retained = Vec::with_capacity(steps.len());
        for mut step in std::mem::take(steps) {
            if let Some(inner) = step.get_mut("steps").and_then(Value::as_sequence_mut) {
                inner.retain(|child| kept_steps.contains(name_of(child)));
                if !inner.is_empty() {
                    retained.push(step);
                }
            } else if kept_steps.contains(name_of(&step)) {
                retained.push(step);
            }
        }
        *steps = retained;
    }
    crate::preview_connections::without_servers(&mut raw);
    let yaml = serde_yaml::to_string(&raw).map_err(|e| e.to_string())?;
    arc::spec::Manifest::from_yaml_str(&yaml).map_err(|e| e.to_string())
}

impl Without {
    /// The manifest of the Protocol in `dir` without its writing or server
    /// connections, or `None` when no step or hook writes a file or database,
    /// no server connection or writable local connection is declared, or when
    /// arc would refuse to load it. In `a_copy`, a file write that stays inside
    /// the folder is not left out; server connections and database writes are
    /// always left out.
    fn of(dir: &Path, a_copy: bool) -> Result<Option<Self>, WithoutErr> {
        Self::reading(dir, a_copy, &BTreeSet::new(), &mut false)
    }

    /// [`Without::of`], also without the steps left to Run: those that send rows to a
    /// service ([`sends_rows`]) and those named in `packless`, which read a pack this machine
    /// lacks. `only_run` is set when a step or hook is left to Run, whatever the outcome.
    fn reading(
        dir: &Path,
        a_copy: bool,
        packless: &BTreeSet<String>,
        only_run: &mut bool,
    ) -> Result<Option<Self>, WithoutErr> {
        let Ok(loaded) = arc::spec::Manifest::load(dir) else {
            return Ok(None);
        };
        let text =
            std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).map_err(|e| {
                WithoutErr::Transient {
                    why: e.to_string(),
                    writes_a_file: false,
                }
            })?;
        let mut manifest: Value =
            serde_yaml::from_str(&text).map_err(|e| WithoutErr::Transient {
                why: e.to_string(),
                writes_a_file: false,
            })?;
        let mut left_out = BTreeSet::new();
        let mut files = Vec::new();
        // The steps that write a file and also do more.
        let mut cut = BTreeSet::new();
        // Those whose whole SQL, writing and all, a repeat may harm.
        let mut cut_once = BTreeSet::new();
        // Where the statements left out write, when that is known.
        let mut unwritten = Vec::new();
        let mut writes_a_file = false;
        let mut hook_stripped = false;
        // The steps only Run runs.
        let mut left_to_run = BTreeSet::new();

        let has_server = crate::preview_connections::has_server_connection(&loaded);
        let has_writable_local = crate::preview_connections::has_writable_local_connection(&loaded);
        let has_db_write_op = loaded.leaves().into_iter().any(|s| {
            s.op.as_deref()
                .is_some_and(|op| crate::preview_connections::op_name(op) == "database_write")
        });
        let has_connections =
            !loaded.connections.is_empty() || has_server || has_writable_local || has_db_write_op;

        let mut cached_reading: Option<arc::spec::ProtocolReading> = None;
        let mut conn_left_out = BTreeSet::new();
        let mut conn_hooks_out = BTreeSet::new();
        if has_connections {
            let protocol = reading_of(dir).map_err(|why| WithoutErr::Transient {
                why,
                writes_a_file: false,
            })?;
            let hook_entries: [(&str, Option<&arc::spec::Step>); 4] = [
                ("on_init", loaded.hooks.on_init.as_ref()),
                ("on_success", loaded.hooks.on_success.as_ref()),
                ("on_failure", loaded.hooks.on_failure.as_ref()),
                ("on_exit", loaded.hooks.on_exit.as_ref()),
            ];
            for (hook_key, hook_step) in hook_entries {
                if let Some(hook_step) = hook_step {
                    let sql = crate::preview_connections::step_sql_text(dir, hook_step);
                    if crate::preview_connections::server_reached(
                        &loaded,
                        &protocol,
                        hook_step,
                        sql.as_deref(),
                    )
                    .is_some()
                        || crate::preview_connections::hook_written_to(
                            &loaded,
                            &protocol,
                            hook_key,
                            hook_step,
                            sql.as_deref(),
                        )
                        .is_some()
                    {
                        conn_hooks_out.insert(hook_key);
                    }
                }
            }
            for step in loaded.in_run_order() {
                let sql = crate::preview_connections::step_sql_text(dir, step);
                if crate::preview_connections::server_reached(
                    &loaded,
                    &protocol,
                    step,
                    sql.as_deref(),
                )
                .is_some()
                    || crate::preview_connections::written_to(&loaded, &protocol, &step.name)
                        .is_some()
                {
                    conn_left_out.insert(step.name.clone());
                }
            }
            cached_reading = Some(protocol);
        }

        let stays = |to: &str| a_copy && crate::node_preview::writes_inside(to);

        // The step `step` without its writing; whether any of it is left.
        let mut strip = |step: &mut Value,
                         for_each: Option<&arc::spec::ForEach>|
         -> Result<bool, WithoutErr> {
            let op = step.get("op").and_then(Value::as_str);
            let nested = step
                .get("with")
                .and_then(|with| with.get("protocol"))
                .and_then(Value::as_str);
            if packless.contains(name_of(step)) || op.is_some_and(|op| sends_rows(dir, op, nested))
            {
                *only_run = true;
                left_to_run.insert(name_of(step).to_string());
                return Ok(false);
            }
            if let Some(keys) = op.and_then(published_by) {
                let with = step.get("with");
                let to: Vec<(&str, &str)> = keys
                    .iter()
                    .filter_map(|key| Some((*key, with?.get(key)?.as_str()?)))
                    .collect();
                let elsewhere = op.is_some_and(writes_elsewhere);
                if a_copy && !elsewhere && to.iter().all(|(_, to)| stays(to)) {
                    return Ok(true);
                }
                writes_a_file = true;
                let op_str = op.unwrap_or_default();
                unwritten.extend(to.into_iter().flat_map(|(key, path)| {
                    let is_dir = path.ends_with('/')
                        || (op_name(op_str) == "lake_descriptor" && key == "all")
                        || (op_name(op_str) == "parquet_export"
                            && key == "dest"
                            && with
                                .and_then(|w| w.get("partition_by"))
                                .is_some_and(|v| !v.is_null()));
                    expand_for_each_targets(path, is_dir, for_each)
                }));
                return Ok(false);
            }
            let Some(rel) = step.get("sql").and_then(Value::as_str) else {
                return Ok(true);
            };
            // arc says what is wrong with a file it cannot read.
            let Ok(sql) = std::fs::read_to_string(dir.join(rel)) else {
                return Ok(true);
            };
            // A file that says neither word writes no file, whatever it is.
            if !may_write_a_file(&sql) {
                return Ok(true);
            }
            // A statement arc could not read may write a file it does not list.
            let mut found = file_writes(&sql)
                .filter(|found| !found.may_write_more)
                .ok_or_else(|| WithoutErr::Structural {
                    why: format!("{rel} could not be read"),
                    writes_a_file: true,
                })?;
            let all = found.writes.len();
            found.writes.retain(|w| !w.to.as_deref().is_some_and(stays));
            // A statement that stays is work the step still does.
            found.makes_more |= found.writes.len() < all;
            if found.writes.is_empty() {
                return Ok(true);
            }
            writes_a_file = true;
            unwritten.extend(found.writes.iter().flat_map(|w| {
                w.to.as_deref()
                    .map(|path| expand_for_each_targets(path, w.is_dir, for_each))
                    .unwrap_or_default()
            }));
            if !found.makes_more {
                return Ok(false);
            }
            let file = format!(".preview-{}.sql", files.len());
            files.push((file.clone(), found.cut_from(&sql)));
            step["sql"] = file.into();
            Ok(true)
        };

        if let Some(hooks) = manifest.get_mut("hooks").and_then(Value::as_mapping_mut) {
            for hook in HOOKS {
                if conn_hooks_out.contains(hook) {
                    hooks.remove(hook);
                    hook_stripped = true;
                    continue;
                }
                if let Some(step) = hooks.get_mut(hook) {
                    if !strip(step, None)? {
                        hooks.remove(hook);
                        hook_stripped = true;
                    }
                }
            }
        }
        let mut emptied_blocks: BTreeSet<String> = BTreeSet::new();
        if let Some(steps) = manifest.get_mut("steps").and_then(Value::as_sequence_mut) {
            let mut kept = Vec::with_capacity(steps.len());
            for mut step in std::mem::take(steps) {
                let top_name = name_of(&step).to_string();
                let block_for_each: Option<arc::spec::ForEach> = step
                    .get("for_each")
                    .cloned()
                    .and_then(|v| serde_yaml::from_value(v).ok());
                if let Some(inner) = step.get_mut("steps").and_then(Value::as_sequence_mut) {
                    if conn_left_out.contains(&top_name) {
                        for mut child in std::mem::take(inner) {
                            left_out.insert(name_of(&child).to_string());
                            let _ = strip(&mut child, block_for_each.as_ref());
                        }
                        left_out.insert(top_name);
                        continue;
                    }
                    let mut kept_inner = Vec::with_capacity(inner.len());
                    for mut child in std::mem::take(inner) {
                        let child_name = name_of(&child).to_string();
                        if conn_left_out.contains(&child_name) {
                            let _ = strip(&mut child, block_for_each.as_ref());
                            left_out.insert(child_name);
                            continue;
                        }
                        let sql = child.get("sql").cloned();
                        if strip(&mut child, block_for_each.as_ref())? {
                            if child.get("sql") != sql.as_ref() {
                                cut.insert(child_name);
                                let whole = sql.as_ref().and_then(Value::as_str);
                                let whole = whole
                                    .and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok());
                                if !whole.is_some_and(|sql| rebuilds(&sql)) {
                                    cut_once.insert(name_of(&child).to_string());
                                }
                            }
                            kept_inner.push(child);
                        } else {
                            left_out.insert(child_name);
                        }
                    }
                    if kept_inner.is_empty() {
                        emptied_blocks.insert(top_name.clone());
                        left_out.insert(top_name);
                    } else {
                        *inner = kept_inner;
                        kept.push(step);
                    }
                } else {
                    if conn_left_out.contains(&top_name) {
                        // Best-effort collection of any files this left-out step
                        // would have written, so readers of those files wait too.
                        let _ = strip(&mut step, None);
                        left_out.insert(top_name);
                        continue;
                    }
                    let sql = step.get("sql").cloned();
                    if strip(&mut step, None)? {
                        if step.get("sql") != sql.as_ref() {
                            cut.insert(top_name);
                            let whole = sql.as_ref().and_then(Value::as_str);
                            let whole =
                                whole.and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok());
                            if !whole.is_some_and(|sql| rebuilds(&sql)) {
                                cut_once.insert(name_of(&step).to_string());
                            }
                        }
                        kept.push(step);
                    } else {
                        left_out.insert(top_name);
                    }
                }
            }
            *steps = kept;
        }
        if !writes_a_file
            && !has_server
            && !has_writable_local
            && left_out.is_empty()
            && !hook_stripped
        {
            return Ok(None);
        }

        // Separate wildcard targets (from table- or file-backed `for_each` exports) from
        // concrete targets: concrete targets are checked on disk once, while wildcard targets
        // decide presence per reader literal so an existing `exports/a.csv` does not mark a
        // missing `exports/b.csv` as written.
        let (pattern_targets, concrete_targets): (Vec<WrittenTarget>, Vec<WrittenTarget>) =
            unwritten
                .into_iter()
                .partition(|to| !to.path.contains("://") && to.path.contains('*'));
        // An address cannot be looked for, so it counts as not there.
        let (written, unwritten): (Vec<WrittenTarget>, Vec<WrittenTarget>) = concrete_targets
            .into_iter()
            .map(|mut target| {
                if !target.path.contains("://") && dir.join(plain(&target.path)).is_dir() {
                    target.is_dir = true;
                }
                target
            })
            .partition(|to| !to.path.contains("://") && dir.join(plain(&to.path)).exists());
        let db = arc::spec::protocol_db_path(dir).map_err(|e| WithoutErr::Transient {
            why: e.to_string(),
            writes_a_file,
        })?;
        let sql_of = |step: &Value| -> String {
            let Some(rel) = ["sql", "check", "measure"]
                .iter()
                .find_map(|key| step.get(key).and_then(Value::as_str))
            else {
                return String::new();
            };
            files.iter().find(|(file, _)| file == rel).map_or_else(
                || std::fs::read_to_string(dir.join(rel)).unwrap_or_default(),
                |(_, text)| text.clone(),
            )
        };
        let step_literals = |step: &Value| -> Vec<String> {
            let mut read = string_literals(&sql_of(step));
            if let Some(only_if) = step.get("only_if").and_then(Value::as_str) {
                read.extend(string_literals(only_if));
            }
            if let Some(query) = step
                .get("wait")
                .and_then(|w| w.get("for"))
                .and_then(|f| f.get("query"))
                .and_then(Value::as_str)
            {
                read.extend(string_literals(query));
            }
            for key in ["with", "depends_on", "for_each", "wait"] {
                if let Some(value) = step.get(key) {
                    strings(value, &mut read);
                }
            }
            if let Some(command) = step.get("command").and_then(Value::as_str) {
                command_words(command, &mut read);
            }
            read
        };
        let reads_one_of =
            |step: &Value, for_each: Option<&arc::spec::ForEach>, files: &[WrittenTarget]| {
                let raw_reads = step_literals(step);
                raw_reads.iter().any(|raw| {
                    expand_reader_literal(raw, for_each).iter().any(|expanded| {
                        let is_unexpanded = expanded.contains('*') || expanded.contains("{{");
                        files.iter().any(|to| {
                            (is_unexpanded && to.raw.as_deref() == Some(raw.as_str()))
                                || names_target(expanded, &to.path, to.is_dir)
                        })
                    })
                }) || lists_above(step, files)
            };
        let reads_pattern = |step: &Value,
                             for_each: Option<&arc::spec::ForEach>,
                             want_present: bool| {
            if pattern_targets.is_empty() {
                return false;
            }
            let raw_reads = step_literals(step);
            raw_reads.iter().any(|raw| {
                expand_reader_literal(raw, for_each).iter().any(|expanded| {
                    let is_unexpanded = expanded.contains('*') || expanded.contains("{{");
                    pattern_targets.iter().any(|to| {
                        let matches = (is_unexpanded && to.raw.as_deref() == Some(raw.as_str()))
                            || names_target(expanded, &to.path, to.is_dir);
                        if !matches {
                            return false;
                        }
                        let is_concrete_local = !expanded.contains("://")
                            && !expanded.contains('*')
                            && !expanded.contains('?')
                            && !expanded.contains('[')
                            && !expanded.contains("{{");
                        let is_bare_wildcard =
                            expanded.trim_start_matches("./").chars().all(|c| c == '*');
                        let present = if is_concrete_local {
                            dir.join(plain(expanded)).exists()
                        } else if !expanded.contains("://")
                            && !expanded.contains("{{")
                            && !is_bare_wildcard
                        {
                            pattern_exists_on_disk(dir, expanded, false)
                        } else {
                            pattern_exists_on_disk(dir, &to.path, to.is_dir)
                        };
                        present == want_present
                    })
                })
            })
        };
        let waits =
            |step: &Value| reads_one_of(step, None, &unwritten) || reads_pattern(step, None, false);
        let mut unmade = BTreeSet::new();

        // Steps downstream of a left-out server or database-write step run over
        // already-landed tables when they exist in `db`, and wait otherwise.
        let mut cached_landed: Option<BTreeSet<String>> = None;
        if !conn_left_out.is_empty() {
            let landed = if a_copy {
                cached_landed.insert(BTreeSet::new())
            } else {
                let relations = crate::preview_connections::landed_relations(&db)
                    .map_err(|why| WithoutErr::Transient { why, writes_a_file })?;
                cached_landed.insert(relations)
            };
            let protocol = match cached_reading.as_ref() {
                Some(protocol) => protocol,
                None => cached_reading.insert(
                    reading_of(dir).map_err(|why| WithoutErr::Transient { why, writes_a_file })?,
                ),
            };
            let mut conn_unmade = BTreeSet::new();
            let mut conn_blocked = conn_left_out.clone();
            loop {
                let mut added = false;
                for step in &protocol.steps {
                    if step.kind == arc::spec::StepKind::Hook {
                        continue;
                    }
                    let block_out = step
                        .block
                        .as_ref()
                        .is_some_and(|block| conn_blocked.contains(block));
                    let blocked = conn_blocked.contains(&step.name)
                        || block_out
                        || step
                            .reads
                            .iter()
                            .chain(&step.changes)
                            .any(|table| conn_unmade.contains(table));
                    if blocked {
                        if conn_blocked.insert(step.name.clone()) {
                            added = true;
                        }
                        left_out.insert(step.name.clone());
                        for table in &step.creates {
                            if !crate::preview_connections::is_landed(landed, table)
                                && conn_unmade.insert(table.clone())
                            {
                                added = true;
                            }
                        }
                    }
                }
                let newly_emptied = manifest
                    .get_mut("steps")
                    .and_then(Value::as_sequence_mut)
                    .map(|steps| retain_steps_without(steps, &mut left_out))
                    .unwrap_or_default();
                if !newly_emptied.is_empty() {
                    emptied_blocks.extend(newly_emptied.iter().cloned());
                    conn_blocked.extend(newly_emptied);
                    added = true;
                }
                if !added {
                    break;
                }
            }
            unmade.extend(conn_unmade);
            cut.retain(|name| !left_out.contains(name));
        }

        if let Some(steps) = manifest.get_mut("steps").and_then(Value::as_sequence_mut) {
            let all_step_refs: Vec<(&Value, Option<arc::spec::ForEach>)> = steps
                .iter()
                .flat_map(|step| {
                    let block_for_each: Option<arc::spec::ForEach> = step
                        .get("for_each")
                        .cloned()
                        .and_then(|v| serde_yaml::from_value(v).ok());
                    let inner = step
                        .get("steps")
                        .and_then(Value::as_sequence)
                        .into_iter()
                        .flatten()
                        .map(move |child| (child, block_for_each.clone()));
                    std::iter::once((step, None)).chain(inner)
                })
                .collect();
            let reading = |files: &[WrittenTarget], want_present: bool| -> BTreeSet<String> {
                all_step_refs
                    .iter()
                    .filter(|(step, fe)| {
                        reads_one_of(step, fe.as_ref(), files)
                            || reads_pattern(step, fe.as_ref(), want_present)
                    })
                    .map(|(step, _)| name_of(step).to_string())
                    .collect()
            };
            let (mut missing, there) = (reading(&unwritten, false), reading(&written, true));
            // What reads the table of a step only Run runs waits for Run with it.
            missing.extend(left_to_run.iter().cloned());
            // The steps a repeat may harm. A copy has a database of its own, where
            // each step runs this once.
            let once: BTreeSet<String> = all_step_refs
                .iter()
                .filter(|(step, _)| !a_copy && step.get("sql").is_some())
                .filter(|(step, _)| {
                    // One without its writing no longer says what the writing read.
                    cut_once.contains(name_of(step)) || !rebuilds(&sql_of(step))
                })
                .map(|(step, _)| name_of(step).to_string())
                .collect();
            if once.is_empty() {
                cut.clear();
            }
            // Add any step reading an unlanded table created by an emptied block
            // (such as a `for_each` block's `<block>_items`) to `missing` and record
            // those tables in `unmade` so hooks mentioning them are also dropped,
            // without re-triggering stripped inner file exports already on disk.
            let add_unlanded_blocks = |blocks: &BTreeSet<String>,
                                       protocol: &arc::spec::ProtocolReading,
                                       landed: &BTreeSet<String>,
                                       missing: &mut BTreeSet<String>,
                                       unmade: &mut BTreeSet<String>|
             -> bool {
                let unlanded_tables: BTreeSet<&str> = blocks
                    .iter()
                    .filter_map(|name| {
                        protocol
                            .steps
                            .iter()
                            .find(|s| s.name == *name && s.kind != arc::spec::StepKind::Hook)
                    })
                    .flat_map(|s| s.creates.iter())
                    .filter(|table| !crate::preview_connections::is_landed(landed, table))
                    .map(String::as_str)
                    .collect();
                if unlanded_tables.is_empty() {
                    return false;
                }
                unmade.extend(unlanded_tables.iter().map(|t| (*t).to_string()));
                let mut added = false;
                for step in &protocol.steps {
                    if step.kind == arc::spec::StepKind::Hook {
                        continue;
                    }
                    if step
                        .reads
                        .iter()
                        .chain(&step.changes)
                        .any(|table| unlanded_tables.contains(table.as_str()))
                        && missing.insert(step.name.clone())
                    {
                        added = true;
                    }
                }
                added
            };
            if !emptied_blocks.is_empty() {
                let landed = match cached_landed.as_ref() {
                    Some(landed) => landed,
                    None if a_copy => cached_landed.insert(BTreeSet::new()),
                    None => {
                        let relations = crate::preview_connections::landed_relations(&db)
                            .map_err(|why| WithoutErr::Transient { why, writes_a_file })?;
                        cached_landed.insert(relations)
                    }
                };
                let protocol = match cached_reading.as_ref() {
                    Some(protocol) => protocol,
                    None => cached_reading.insert(
                        reading_of(dir)
                            .map_err(|why| WithoutErr::Transient { why, writes_a_file })?,
                    ),
                };
                add_unlanded_blocks(&emptied_blocks, protocol, landed, &mut missing, &mut unmade);
            }
            if !(missing.is_empty() && there.is_empty() && cut.is_empty()) {
                let ran = crate::own_files::recorded_steps(&db)
                    .map_err(|why| WithoutErr::Transient { why, writes_a_file })?;
                let landed = match cached_landed.as_ref() {
                    Some(landed) => landed,
                    None if a_copy => cached_landed.insert(BTreeSet::new()),
                    None => {
                        let relations = crate::preview_connections::landed_relations(&db)
                            .map_err(|why| WithoutErr::Transient { why, writes_a_file })?;
                        cached_landed.insert(relations)
                    }
                };
                let protocol = match cached_reading.as_ref() {
                    Some(protocol) => protocol,
                    None => cached_reading.insert(
                        reading_of(dir)
                            .map_err(|why| WithoutErr::Transient { why, writes_a_file })?,
                    ),
                };
                loop {
                    let (held, file_unmade) =
                        held_for_run(protocol, missing.clone(), &there, &cut, &once, &ran);
                    left_out.extend(held);
                    unmade.extend(file_unmade);
                    let newly_emptied: BTreeSet<String> =
                        retain_steps_without(steps, &mut left_out)
                            .into_iter()
                            .collect();
                    if newly_emptied.is_empty()
                        || !add_unlanded_blocks(
                            &newly_emptied,
                            protocol,
                            landed,
                            &mut missing,
                            &mut unmade,
                        )
                    {
                        break;
                    }
                }
            } else {
                let _ = retain_steps_without(steps, &mut left_out);
            }
        }
        if let Some(hooks) = manifest.get_mut("hooks").and_then(Value::as_mapping_mut) {
            for hook in HOOKS {
                // A hook is not among the steps above: one is left out when it
                // reads a file left unwritten or names a table left unmade.
                if hooks
                    .get(hook)
                    .is_some_and(|step| waits(step) || mentions(&sql_of(step), &unmade))
                {
                    hooks.remove(hook);
                }
            }
        }
        // A path that climbs out of the folder would climb out of the stand-in
        // instead, and reach another place.
        let hooks = manifest.get("hooks").and_then(Value::as_mapping);
        for step in yaml_steps(&manifest)
            .into_iter()
            .chain(hooks.into_iter().flat_map(|hooks| hooks.values()))
        {
            if refuses_links(step) {
                return Err(WithoutErr::Structural {
                    why: format!("{} does not run over links", name_of(step)),
                    writes_a_file,
                });
            }
            let mut read = vec![sql_of(step)];
            strings(step, &mut read);
            if read.iter().any(|text| text.contains("../")) {
                return Err(WithoutErr::Structural {
                    why: format!("{} reads a path outside the folder", name_of(step)),
                    writes_a_file,
                });
            }
        }
        // arc refuses a hook SQL path that resolves outside the folder it runs
        // in, and `models/` is a link out of the stand-in; stage each kept
        // in-folder hook as a real file in the stand-in.
        if let Some(hooks) = manifest.get_mut("hooks").and_then(Value::as_mapping_mut) {
            let folder = dir.canonicalize().ok();
            for hook in HOOKS {
                let Some(step) = hooks.get_mut(hook) else {
                    continue;
                };
                let Some(rel) = step.get("sql").and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                if files.iter().any(|(name, _)| name == &rel) {
                    continue;
                }
                let rel_path = Path::new(&rel);
                let in_dir = rel_path.is_relative()
                    && !rel_path
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                    && folder.as_ref().is_some_and(|folder| {
                        dir.join(rel_path)
                            .canonicalize()
                            .is_ok_and(|found| found.starts_with(folder))
                    });
                if in_dir {
                    if let Ok(sql) = std::fs::read_to_string(dir.join(rel_path)) {
                        let file = format!(".preview-{}.sql", files.len());
                        files.push((file.clone(), sql));
                        step["sql"] = file.into();
                    }
                }
            }
        }
        // arc stages an input in the folder it runs in, and refuses one that is
        // a link out of it, as each is in the stand-in.
        if manifest
            .get("inputs")
            .and_then(Value::as_mapping)
            .is_some_and(|inputs| !inputs.is_empty())
        {
            return Err(WithoutErr::Structural {
                why: "it declares inputs".to_string(),
                writes_a_file,
            });
        }
        // Neither is a preview's to make, and arc refuses each as a link.
        if let Some(manifest) = manifest.as_mapping_mut() {
            manifest.remove("outputs");
            manifest.remove("report");
        }
        // A preview's manifest never holds a server connection, and every kept
        // local connection is read-only.
        crate::preview_connections::without_servers(&mut manifest);

        let db = std::path::absolute(&db).unwrap_or(db);
        manifest["db"] = db.to_string_lossy().into_owned().into();
        Ok(Some(Self {
            manifest: serde_yaml::to_string(&manifest).map_err(|e| WithoutErr::Transient {
                why: e.to_string(),
                writes_a_file,
            })?,
            left_out,
            files,
            db,
            writes_a_file,
        }))
    }

    /// The steps left out that arc must run again at the next Run, now that the
    /// preview `finished` has run: one that uses a table the preview remade, which
    /// arc did not see change, and one arc knows no table of, such as an `EXPORT
    /// DATABASE`. Another is as current as it was, and marking it would repeat it
    /// for a change elsewhere in the Protocol
    /// (`a_step_that_cannot_be_repeated_runs_once_across_opens_and_runs`).
    ///
    /// A run arc refused or that was stopped has no record. What it ran is then the
    /// steps whose own records in the database are not as they were in `before`.
    fn to_run_again(
        &self,
        dir: &Path,
        finished: &Finished,
        before: &BTreeMap<String, (String, String)>,
    ) -> Result<BTreeSet<String>, String> {
        let ran = match not_skipped(finished) {
            Some(ran) => ran,
            None => crate::own_files::step_records(&self.db)?
                .into_iter()
                .filter(|(name, record)| before.get(name) != Some(record))
                .map(|(name, _)| name)
                .collect(),
        };
        if ran.is_empty() || self.left_out.is_empty() {
            return Ok(BTreeSet::new());
        }
        let reading = reading_of(dir)?;
        let follow = repeated_with(&reading, ran.into_iter());
        Ok(pipeline(&reading)
            .filter(|step| {
                let mut tables = step.reads.iter().chain(&step.creates).chain(&step.changes);
                tables.next().is_none() || follow.contains(&step.name)
            })
            .map(|step| step.name.clone())
            .filter(|name| self.left_out.contains(name))
            .collect())
    }
}

/// The pipeline steps of `reading`, in run order: its lifecycle hooks left out.
/// A preview keeps or leaves out a hook by what it reads, apart from the steps.
fn pipeline(
    reading: &arc::spec::ProtocolReading,
) -> impl Iterator<Item = &arc::spec::StepReading> + Clone {
    reading
        .steps
        .iter()
        .filter(|step| step.kind != arc::spec::StepKind::Hook)
}

/// arc's reading of the Protocol in `dir`.
fn reading_of(dir: &Path) -> Result<arc::spec::ProtocolReading, String> {
    let options = arc::spec::ReadOptions {
        duckdb: crate::run::reading_duckdb(),
    };
    arc::spec::read_protocol(dir, &options).map_err(|e| e.to_string())
}

/// The steps of the Protocol `reading` is of that a preview leaves to Run on
/// account of the files its exports write, and the tables that are not there
/// for want of them. The steps `missing` read such a file that is not on disk,
/// those `there` one that is, those `cut` write one and also make a table, a
/// repeat may harm those `once`, and those `ran` have run before.
///
/// arc judges a reader by the file in a preview, where no step makes it, and not
/// in a Run. So the next Run repeats each reader and what follows from it,
/// whether a preview ran it or not, and:
///
/// - one that has run stands as it is, or a match or a model over the file,
///   which can take hours, would run again at each open;
/// - one that changes a table in place is left out, or its rows would be added
///   twice (`a_new_step_that_adds_an_exports_rows_to_a_table_waits_for_run`).
///   Whether the step also makes that table afresh is not asked. One of `once`
///   is left out for the same reason;
/// - any other only makes tables of its own, and is previewed.
///
/// arc knows a step by its SQL, so it also repeats a step of `cut` that a preview
/// ran without its writing. One is left out when that would repeat a step of
/// `once` that has run, itself or one that follows from it
/// (`a_step_that_cannot_be_repeated_runs_once_across_opens_and_runs`).
fn held_for_run(
    reading: &arc::spec::ProtocolReading,
    missing: BTreeSet<String>,
    there: &BTreeSet<String>,
    cut: &BTreeSet<String>,
    once: &BTreeSet<String>,
    ran: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let may_harm =
        |step: &arc::spec::StepReading| once.contains(&step.name) || !step.changes.is_empty();
    let mut waiting = missing;
    let mut stand: BTreeSet<String> = there.intersection(ran).cloned().collect();
    loop {
        let before = (waiting.len(), stand.len());
        let (out, unmade) = with_what_reads_them(reading, waiting.clone());
        stand.extend(out.intersection(ran).cloned());
        stand = with_what_shares_their_tables(reading, stand, ran);
        let again = repeated_with(
            reading,
            there.iter().chain(cut).chain(&stand).chain(&out).cloned(),
        );
        for step in pipeline(reading) {
            let repeats_one_that_stands = cut.contains(&step.name) && {
                let follow = repeated_with(reading, std::iter::once(step.name.clone()));
                let mut steps = pipeline(reading);
                steps.any(|s| follow.contains(&s.name) && stand.contains(&s.name) && may_harm(s))
            };
            if again.contains(&step.name) && may_harm(step) || repeats_one_that_stands {
                // The tables of one that has run are there to be read.
                let held = if ran.contains(&step.name) {
                    &mut stand
                } else {
                    &mut waiting
                };
                held.insert(step.name.clone());
            }
        }
        if (waiting.len(), stand.len()) == before {
            stand.extend(out);
            return (stand, unmade);
        }
    }
}

/// The steps `again` of the Protocol `reading` is of, with each step arc runs
/// again after one of them: one that reads a table it makes or changes, or that
/// changes a table it makes.
fn repeated_with(
    reading: &arc::spec::ProtocolReading,
    again: impl Iterator<Item = String>,
) -> BTreeSet<String> {
    let mut again: BTreeSet<String> = again.collect();
    loop {
        let before = again.len();
        let of = || pipeline(reading).filter(|s| again.contains(&s.name));
        let made: BTreeSet<&String> = of().flat_map(|step| &step.creates).collect();
        let changed: BTreeSet<&String> = of().flat_map(|step| &step.changes).collect();
        let follows: Vec<String> = pipeline(reading)
            .filter(|step| {
                let mut reads = step.reads.iter();
                step.block.as_ref().is_some_and(|b| again.contains(b))
                    || reads.any(|table| made.contains(table) || changed.contains(table))
                    || step.changes.iter().any(|table| made.contains(table))
            })
            .map(|step| step.name.clone())
            .collect();
        again.extend(follows);
        if again.len() == before {
            return again;
        }
    }
}

/// The steps `stand` of the Protocol `reading` is of, with each step of `ran` that
/// reads, makes or changes a table one of them makes or changes, and so on from
/// those. They are left together, so their tables stay as the last run left
/// them: one that ran without the rest would add its rows to a table again, or
/// make it afresh without theirs
/// (`tables_built_from_an_export_stand_together_until_the_next_run`).
///
/// A step that has not run is not among them, since the tables it reads are there.
fn with_what_shares_their_tables(
    reading: &arc::spec::ProtocolReading,
    mut stand: BTreeSet<String>,
    ran: &BTreeSet<String>,
) -> BTreeSet<String> {
    loop {
        let tables: BTreeSet<&String> = pipeline(reading)
            .filter(|step| stand.contains(&step.name))
            .flat_map(|step| step.creates.iter().chain(&step.changes))
            .collect();
        let before = stand.len();
        for step in pipeline(reading) {
            let mut touches = step.reads.iter().chain(&step.creates).chain(&step.changes);
            let block_stands = step.block.as_ref().is_some_and(|b| stand.contains(b));
            if ran.contains(&step.name)
                && (block_stands || touches.any(|table| tables.contains(table)))
            {
                stand.insert(step.name.clone());
            }
        }
        if stand.len() == before {
            return stand;
        }
    }
}

/// The steps `out` of the Protocol `reading` is of, with each step that reads or
/// changes what one of them makes, as arc reads the Protocol; and what those
/// steps make.
fn with_what_reads_them(
    reading: &arc::spec::ProtocolReading,
    mut out: BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut unmade = BTreeSet::new();
    // In run order, so one pass meets each step after what it reads.
    for step in pipeline(reading) {
        let mut needs = step.reads.iter().chain(&step.changes);
        let block_out = step.block.as_ref().is_some_and(|b| out.contains(b));
        if out.contains(&step.name) || block_out || needs.any(|name| unmade.contains(name)) {
            out.insert(step.name.clone());
            unmade.extend(step.creates.iter().cloned());
        }
    }
    (out, unmade)
}

/// The folder a preview runs in for the Protocol's own.
struct StandIn {
    root: tempfile::TempDir,
    /// The files in it that are the preview's and not the Protocol's.
    own: BTreeSet<String>,
}

impl StandIn {
    /// The stand-in for the Protocol in `dir`, holding the manifest `without`.
    fn make(dir: &Path, without: &Without) -> Result<Self, String> {
        let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
        // arc keeps its records there, so they land in the Protocol's own.
        std::fs::create_dir_all(dir.join("build")).map_err(|e| e.to_string())?;
        let root = tempfile::Builder::new()
            .prefix("brightfield-preview-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        // Not linked, or writing them would write through to the Protocol's.
        let mut own = BTreeSet::from([arc::spec::MANIFEST_FILENAME.to_string()]);
        own.extend(without.files.iter().map(|(file, _)| file.clone()));
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !own.contains(entry.file_name().to_string_lossy().as_ref()) {
                link(&entry.path(), &root.path().join(entry.file_name()))
                    .map_err(|e| e.to_string())?;
            }
        }
        std::fs::write(
            root.path().join(arc::spec::MANIFEST_FILENAME),
            &without.manifest,
        )
        .map_err(|e| e.to_string())?;
        for (file, text) in &without.files {
            std::fs::write(root.path().join(file), text).map_err(|e| e.to_string())?;
        }
        Ok(Self { root, own })
    }

    fn folder(&self) -> &Path {
        self.root.path()
    }

    /// Put what the run made at the top of the stand-in, such as the folder a
    /// fetch writes into, in the Protocol's folder `dir`. What it wrote deeper
    /// went there through a link.
    fn bring_back(&self, dir: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(self.folder())? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            if kind.is_symlink() || self.own.contains(name.to_string_lossy().as_ref()) {
                continue;
            }
            if kind.is_dir() {
                crate::node_preview::copy_folder(&entry.path(), &dir.join(&name), &[], false)?;
            } else {
                std::fs::copy(entry.path(), dir.join(&name))?;
            }
        }
        Ok(())
    }

    /// `log` with the stand-in's path said as the Protocol's folder `dir`.
    fn in_the_protocols_words(&self, log: &str, dir: &Path) -> String {
        let dir = dir.to_string_lossy();
        let real: Option<PathBuf> = self.folder().canonicalize().ok();
        // The longer spelling first: on macOS it holds the other.
        let log = real.map_or_else(
            || log.to_string(),
            |real| log.replace(real.to_string_lossy().as_ref(), &dir),
        );
        log.replace(self.folder().to_string_lossy().as_ref(), &dir)
    }
}

/// Make `at` a link to `to`.
#[cfg(unix)]
fn link(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

/// Make `at` a link to `to`.
#[cfg(windows)]
fn link(to: &Path, at: &Path) -> std::io::Result<()> {
    if to.is_dir() {
        std::os::windows::fs::symlink_dir(to, at)
    } else {
        std::os::windows::fs::symlink_file(to, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protocol(steps: &str, models: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(
            dir.path().join("arcform.yaml"),
            format!("name: p\nengine: duckdb\ndb: p.duckdb\n{steps}"),
        )
        .unwrap();
        for (file, sql) in models {
            std::fs::write(dir.path().join("models").join(file), sql).unwrap();
        }
        dir
    }

    const TWO: &str = "steps:\n  - name: a\n    sql: models/a.sql\n  - name: b\n    \
                       sql: models/b.sql\n";

    #[test]
    fn a_protocol_that_writes_no_file_runs_as_it_stands() {
        let dir = protocol(
            TWO,
            &[
                ("a.sql", "CREATE TABLE a AS SELECT 1 AS n;"),
                ("b.sql", "-- COPY a TO 'x.csv'\nCREATE TABLE b AS FROM a;"),
            ],
        );
        assert!(Without::of(dir.path(), false).unwrap().is_none());
    }

    #[test]
    fn a_step_a_repeat_would_harm_is_left_out() {
        let a = "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;\nCOPY a TO '/nowhere/a.csv';";
        for (a, b, out) in [
            (a, "CREATE OR REPLACE TABLE b AS FROM a;", vec![]),
            (a, "CREATE TABLE b AS FROM a;", vec!["b"]),
            (a, "CREATE TABLE b AS SELECT 1 AS n;", vec![]),
            (
                "CREATE TABLE a AS SELECT 1 AS n;\nCOPY a TO '/nowhere/a.csv';",
                "CREATE OR REPLACE TABLE b AS FROM a;",
                vec!["a", "b"],
            ),
            // The next Run would export the table the preview had replaced.
            (
                "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;",
                "COPY a TO '/nowhere/a.csv';\nCREATE OR REPLACE TABLE a AS SELECT 2 AS n;",
                vec!["b"],
            ),
        ] {
            let dir = protocol(TWO, &[("a.sql", a), ("b.sql", b)]);
            let without = |a_copy| Without::of(dir.path(), a_copy).unwrap();
            let expected: BTreeSet<String> = out.into_iter().map(String::from).collect();
            assert_eq!(
                without(false).expect("it writes").left_out,
                expected,
                "{a} {b}"
            );
            // A copy runs each step once.
            let copy = without(true).expect("it writes outside the copy");
            assert_eq!(copy.left_out, BTreeSet::new(), "{a} {b}");
        }
    }

    #[test]
    fn a_step_that_also_makes_a_table_keeps_the_table() {
        let dir = protocol(
            TWO,
            &[
                (
                    "a.sql",
                    "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;\nCOPY a TO 'a.csv';\nCREATE OR REPLACE TABLE c AS FROM a;",
                ),
                ("b.sql", "COPY a TO 'b.csv';"),
            ],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(without.left_out, BTreeSet::from(["b".to_string()]));
        assert_eq!(without.files.len(), 1);
        assert_eq!(
            without.files[0].1,
            "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;\n\nCREATE OR REPLACE TABLE c AS FROM a;"
        );
    }

    #[test]
    fn a_hook_that_writes_a_file_is_left_out() {
        let dir = protocol(
            "hooks:\n  on_success:\n    name: done\n    sql: models/b.sql\nsteps:\n  - name: a\n    \
             sql: models/a.sql\n",
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;"),
                ("b.sql", "EXPORT DATABASE 'all';"),
            ],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert!(
            !without.manifest.contains("on_success"),
            "{}",
            without.manifest
        );
        assert!(without.left_out.is_empty());
    }

    #[test]
    fn a_path_that_climbs_out_of_the_folder_holds_the_preview() {
        let dir = protocol(
            TWO,
            &[
                (
                    "a.sql",
                    "CREATE OR REPLACE TABLE a AS FROM read_csv('../in.csv');",
                ),
                ("b.sql", "COPY a TO 'b.csv';"),
            ],
        );
        assert!(Without::of(dir.path(), false).is_err());
    }

    #[test]
    fn a_hook_that_climbs_out_and_a_declared_input_hold_the_preview() {
        let models = [
            (
                "a.sql",
                "CREATE OR REPLACE TABLE a AS FROM read_csv('../in.csv');",
            ),
            ("b.sql", "COPY (SELECT 1) TO 'b.csv';"),
        ];
        let step = "steps:\n  - name: b\n    sql: models/b.sql\n";
        let alone = protocol(step, &models);
        assert!(Without::of(alone.path(), false).unwrap().is_some());
        for more in [
            "hooks:\n  on_init:\n    name: first\n    sql: models/a.sql\n",
            "inputs:\n  given:\n    path: given.csv\n",
        ] {
            let dir = protocol(&format!("{more}{step}"), &models);
            arc::spec::Manifest::load(dir.path()).expect("arc loads it");
            assert!(Without::of(dir.path(), false).is_err(), "{more}");
        }
    }

    #[test]
    fn a_hook_that_reads_what_is_left_out_is_left_out() {
        for hook in [
            "CREATE OR REPLACE TABLE d AS FROM read_csv('b.csv');",
            "CREATE OR REPLACE TABLE d AS SELECT count(*) AS n FROM \"Back\";",
        ] {
            let dir = protocol(
                "hooks:\n  on_init:\n    name: first\n    sql: models/i.sql\n  on_success:\n    \
                 name: done\n    sql: models/h.sql\nsteps:\n  - name: b\n    sql: models/b.sql\n  \
                 - name: back\n    sql: models/back.sql\n",
                &[
                    ("i.sql", "CREATE OR REPLACE TABLE i AS SELECT 1 AS n;"),
                    ("h.sql", hook),
                    ("b.sql", "COPY (SELECT 1 AS n) TO 'b.csv';"),
                    (
                        "back.sql",
                        "CREATE OR REPLACE TABLE back AS FROM read_csv('b.csv');",
                    ),
                ],
            );
            let without = Without::of(dir.path(), false)
                .unwrap()
                .expect("it writes files");
            assert!(!without.manifest.contains("on_success"), "{hook}");
            assert!(without.manifest.contains("on_init"), "{hook}");
            assert!(
                without
                    .files
                    .iter()
                    .any(|(_, text)| text.contains("CREATE OR REPLACE TABLE i")),
                "kept SQL hook must be staged as a real file in the stand-in: {:?}",
                without.files
            );
            assert_eq!(
                without.left_out,
                BTreeSet::from(["b".to_string(), "back".to_string()])
            );
        }
    }

    #[test]
    fn a_step_that_depends_on_the_file_or_changes_its_table_is_left_out() {
        let dir = protocol(
            "steps:\n  - name: a\n    sql: models/a.sql\n  - name: b\n    sql: models/b.sql\n  \
             - name: count\n    command: wc b.csv\n  - name: dep\n    command: echo ok\n    \
             depends_on: [b.csv]\n  - name: other\n    command: wc ab.csv\n  - name: back\n    \
             sql: models/back.sql\n  - name: more\n    sql: models/more.sql\n",
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;"),
                ("b.sql", "COPY a TO 'b.csv';"),
                (
                    "back.sql",
                    "CREATE OR REPLACE TABLE back AS FROM read_csv('b.csv');",
                ),
                ("more.sql", "INSERT INTO back VALUES (2);"),
            ],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["b", "back", "count", "dep", "more"].map(String::from))
        );
    }

    #[test]
    fn a_step_reading_a_leading_wildcard_glob_over_an_unwritten_export_is_left_out() {
        let dir = protocol(
            "steps:\n  - name: a\n    sql: models/a.sql\n  - name: export\n    \
             sql: models/export.sql\n  - name: glob_read\n    sql: models/glob_read.sql\n  \
             - name: clean\n    sql: models/clean.sql\n",
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 'a1' AS s;"),
                ("export.sql", "COPY a TO 'big.csv';"),
                (
                    "glob_read.sql",
                    "CREATE OR REPLACE TABLE all_csv AS FROM read_csv('*.csv');",
                ),
                (
                    "clean.sql",
                    "CREATE OR REPLACE TABLE clean AS SELECT regexp_replace(s, '[^0-9]', '') \
                     AS digits, replace(s, '*', '') AS plain FROM a;",
                ),
            ],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["export", "glob_read"].map(String::from))
        );
    }

    #[test]
    fn a_command_hook_or_step_reading_an_unwritten_export_is_left_out() {
        let dir = protocol(
            "hooks:\n  on_init:\n    name: init_ok\n    command: echo ok\n  on_success:\n    \
             name: check_csv\n    command: wc b.csv\nsteps:\n  - name: b\n    sql: models/b.sql\n  \
             - name: redir\n    command: wc <b.csv\n  - name: flag\n    \
             command: python3 check.py --input=b.csv\n  - name: nested\n    \
             command: sh -c 'wc b.csv'\n  - name: py\n    \
             command: python3 -c \"open('b.csv', 'r')\"\n  - name: glob_cmd\n    \
             command: wc *.csv\n  - name: comment_only\n    \
             command: |\n      # does not touch b.csv\n      echo ok\n  - name: awk_star\n    \
             command: awk '{print $1 * 2}' other.txt\n  - name: regex_cmd\n    \
             command: grep '[^0-9]' other.txt\n  - name: suffix_diff\n    \
             command: wc b.csv.bak\n",
            &[("b.sql", "COPY (SELECT 1 AS n) TO 'b.csv';")],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert!(
            !without.manifest.contains("on_success"),
            "{}",
            without.manifest
        );
        assert!(without.manifest.contains("on_init"), "{}", without.manifest);
        assert_eq!(
            without.left_out,
            BTreeSet::from(["b", "flag", "glob_cmd", "nested", "py", "redir"].map(String::from))
        );
    }

    #[test]
    fn a_copy_writes_what_stays_inside_it() {
        let dir = protocol(
            "steps:\n  - name: b\n    sql: models/b.sql\n  - name: back\n    \
             sql: models/back.sql\n",
            &[
                (
                    "b.sql",
                    "COPY (SELECT 1 AS n) TO 'b.csv';\nCOPY (SELECT 1 AS n) TO '/nowhere/b.csv';",
                ),
                (
                    "back.sql",
                    "CREATE OR REPLACE TABLE back AS FROM read_csv('b.csv');",
                ),
            ],
        );
        let own = Without::of(dir.path(), false).unwrap().expect("it writes");
        assert_eq!(
            own.left_out,
            BTreeSet::from(["b".to_string(), "back".to_string()])
        );
        let copy = Without::of(dir.path(), true).unwrap().expect("it writes");
        assert!(copy.left_out.is_empty(), "{:?}", copy.left_out);
        assert_eq!(copy.files.len(), 1);
        assert!(copy.files[0].1.contains("TO 'b.csv'"));
        assert!(!copy.files[0].1.contains("/nowhere"));
    }

    #[test]
    fn a_file_named_as_the_previews_own_is_not_written_through() {
        let dir = protocol(
            "steps:\n  - name: a\n    sql: models/a.sql\n",
            &[(
                "a.sql",
                "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;\nCOPY a TO 'a.csv';",
            )],
        );
        let theirs = dir.path().join(".preview-0.sql");
        std::fs::write(&theirs, "theirs").unwrap();
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        StandIn::make(dir.path(), &without).unwrap();
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
    }

    #[test]
    fn a_step_that_sends_or_publishes_elsewhere_is_left_out_of_a_copy() {
        const PACK: &str = "  - name: pack\n    \
             op: archive_create@1\n    with:\n      files:\n        - models/a.sql\n      \
             dest: out/a.zip\n";
        // Listings of places no step sends a file to.
        const OTHER_LISTINGS: &str = "  - name: other\n    \
             op: opendal_list@1\n    with:\n      from: s3://example-bucket/raw/\n      \
             to: out/raw.parquet\n  - name: beside\n    \
             op: opendal_list@1\n    with:\n      from: ftp://files.example/pu\n      \
             to: out/pu.parquet\n";
        let with = |more: &str| {
            let dir = protocol(
                &format!(
                    "steps:\n  - name: a\n    sql: models/a.sql\n  - name: send\n    \
                     op: opendal_put@1\n    with:\n      from: models/a.sql\n      \
                     to: s3://example-bucket/published/a.sql\n  - name: share\n    \
                     op: google_sheets_write@1\n    with:\n      input: a\n      \
                     spreadsheet: book\n      sheet: Totals\n      \
                     credentials_env: GOOGLE_SHEETS_KEY\n  - name: back\n    \
                     sql: models/back.sql\n  - name: list\n    \
                     op: opendal_list@1\n    with:\n      from: s3://example-bucket/published/\n      \
                     to: out/files.parquet\n  - name: put\n    \
                     op: opendal_put@1\n    with:\n      from: models/a.sql\n      \
                     to: ftp://files.example/pub/a.sql\n  - name: folder\n    \
                     op: opendal_list@1\n    with:\n      from: ftp://files.example/pub\n      \
                     to: out/pub.parquet\n{more}"
                ),
                &[
                    ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;"),
                    (
                        "back.sql",
                        "CREATE OR REPLACE TABLE back AS \
                         SELECT * FROM read_text('s3://example-bucket/published/a.sql');",
                    ),
                ],
            );
            arc::spec::Manifest::load(dir.path()).expect("arc loads it");
            dir
        };
        let sent =
            || BTreeSet::from(["back", "folder", "list", "put", "send", "share"].map(String::from));
        let dir = with("");
        let copy = Without::of(dir.path(), true).unwrap().expect("it writes");
        assert_eq!(copy.left_out, sent());
        let own = Without::of(dir.path(), false).unwrap().expect("it writes");
        assert_eq!(own.left_out, sent());

        // An archive written inside the folder is left out of a run in the
        // folder itself. A copy would run it over the stand-in's links, which
        // arc refuses, so the preview is held.
        let dir = with(PACK);
        let own = Without::of(dir.path(), false).unwrap().expect("it writes");
        let mut with_pack = sent();
        with_pack.insert("pack".to_string());
        assert_eq!(own.left_out, with_pack);
        let held = Without::of(dir.path(), true).err();
        assert_eq!(
            held.as_ref().map(WithoutErr::message),
            Some("pack does not run over links")
        );

        // A listing of a place nothing is sent to is not left out, and it
        // holds the preview for the same reason.
        let dir = with(OTHER_LISTINGS);
        for a_copy in [true, false] {
            let held = Without::of(dir.path(), a_copy).err();
            assert_eq!(
                held.as_ref().map(WithoutErr::message),
                Some("other does not run over links"),
                "{a_copy}"
            );
        }
    }

    #[test]
    fn every_operator_arc_stages_as_publish_is_left_out_or_only_checks() {
        // Each reads a file, says whether it is sound, and writes nothing.
        const CHECKS: [&str; 2] = ["finetype_validate", "frictionless_validate"];
        // Left out of previews and copies by `preview_connections::written_to`.
        const DATABASE_WRITERS: [&str; 1] = ["database_write"];
        for name in arc::spec::operator_catalog_names() {
            let publishes = arc::spec::default_stage_for_operator(name) == Some("publish");
            let keys = published_by(&format!("{name}@1"));
            assert_eq!(
                keys.is_some(),
                publishes && !CHECKS.contains(&name) && !DATABASE_WRITERS.contains(&name),
                "{name}"
            );
            let writes = arc::spec::operator_roles(name)
                .unwrap_or_else(|| panic!("arc describes {name}"))
                .writes;
            if CHECKS.contains(&name) {
                assert!(writes.is_empty(), "{name} writes {writes:?}");
            }
            for role in writes {
                assert!(
                    keys.is_none_or(|keys| keys.contains(&role.name.as_str())),
                    "{name} also writes {}",
                    role.name
                );
            }
        }
    }

    #[test]
    fn an_operator_that_refuses_links_holds_the_preview() {
        let dir = protocol(
            "steps:\n  - name: b\n    sql: models/b.sql\n  - name: child\n    \
             op: run_protocol@1\n    with:\n      protocol: ./child\n",
            &[("b.sql", "COPY (SELECT 1) TO 'b.csv';")],
        );
        arc::spec::Manifest::load(dir.path()).expect("arc loads it");
        // A nested Protocol that cannot be read counts as one that sends rows, and its step
        // is left to Run.
        let without = Without::of(dir.path(), false).unwrap().expect("b writes");
        assert!(without.left_out.contains("child"), "{:?}", without.left_out);

        // One that can be read and sends nothing stays, and arc would refuse it over links.
        std::fs::create_dir_all(dir.path().join("child")).unwrap();
        std::fs::write(
            dir.path().join("child/arcform.yaml"),
            "name: c\nengine: duckdb\ndb: c.duckdb\nsteps:\n  - name: c\n    sql: models/c.sql\n",
        )
        .unwrap();
        let held = Without::of(dir.path(), false).err();
        assert_eq!(
            held.as_ref().map(WithoutErr::message),
            Some("child does not run over links")
        );
        for (name, step) in [
            (
                "forecast",
                "  - name: forecast\n    op: statsforecast@1\n    with:\n      input: data/s.parquet\n      time: ds\n      value: y\n      horizon: 3\n      out: build/forecast.parquet\n",
            ),
            (
                "rec",
                "  - name: rec\n    op: surprise@1\n    with:\n      ratings: data/r.parquet\n      user: u\n      item: i\n      rating: r\n      out: build/top.parquet\n",
            ),
            (
                "topics",
                "  - name: topics\n    op: find_topics@1\n    with:\n      input: data/t.parquet\n      column: body\n      topics: 3\n      out: build/topics.parquet\n      weights: build/weights.parquet\n",
            ),
        ] {
            let dir = protocol(
                &format!("steps:\n  - name: b\n    sql: models/b.sql\n{step}"),
                &[("b.sql", "COPY (SELECT 1) TO 'b.csv';")],
            );
            arc::spec::Manifest::load(dir.path()).expect("arc loads it");
            let held = Without::of(dir.path(), false).err();
            assert_eq!(
                held.as_ref().map(WithoutErr::message),
                Some(format!("{name} does not run over links").as_str()),
                "{name}"
            );
        }
    }

    #[test]
    fn a_step_that_sends_rows_to_a_service_is_left_to_run_with_what_reads_it() {
        let steps = "steps:\n  - name: a\n    sql: models/a.sql\n  \
                     - name: match\n    op: reconcile@1\n    with:\n      input: a\n      \
                     column: n\n      output: a_matched\n      \
                     service: https://service.example/api\n      threshold: 90\n  \
                     - name: after\n    sql: models/after.sql\n  \
                     - name: more\n    sql: models/more.sql\n";
        let dir = protocol(
            steps,
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 'x' AS n;"),
                (
                    "after.sql",
                    "CREATE OR REPLACE TABLE after AS FROM a_matched;",
                ),
                ("more.sql", "CREATE OR REPLACE TABLE more AS FROM a;"),
            ],
        );
        for a_copy in [false, true] {
            let without = Without::of(dir.path(), a_copy)
                .unwrap()
                .expect("it sends rows out");
            assert_eq!(
                without.left_out,
                BTreeSet::from(["match", "after"].map(String::from)),
                "a copy: {a_copy}"
            );
            assert!(
                !without.manifest.contains("reconcile"),
                "{}",
                without.manifest
            );
        }
    }

    #[test]
    fn a_step_that_runs_a_protocol_that_sends_rows_is_left_to_run() {
        let parent = "steps:\n  - name: a\n    sql: models/a.sql\n  \
                      - name: nested\n    op: run_protocol@1\n    with:\n      \
                      protocol: ./child\n";
        let dir = protocol(
            parent,
            &[("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;")],
        );
        let child = dir.path().join("child");
        let grandchild = child.join("deeper");
        std::fs::create_dir_all(&grandchild).unwrap();
        let write = |folder: &Path, steps: &str| {
            std::fs::write(
                folder.join("arcform.yaml"),
                format!("name: c\nengine: duckdb\ndb: c.duckdb\n{steps}"),
            )
            .unwrap();
        };
        let sends =
            "steps:\n  - name: match\n    op: reconcile@1\n    with:\n      input: a\n      \
                     column: n\n      output: m\n      service: https://service.example/api\n      \
                     threshold: 90\n";
        let quiet = "steps:\n  - name: b\n    sql: models/b.sql\n";
        let left_out = |a_copy| {
            let mut only_run = false;
            let without = Without::reading(dir.path(), a_copy, &BTreeSet::new(), &mut only_run);
            without
                .map(|without| {
                    without.map(|without| {
                        assert!(only_run, "a step is left to Run");
                        assert!(!without.writes_a_file, "no step writes a file");
                        without.left_out
                    })
                })
                .map_err(|err| err.message().to_string())
        };
        let nested = || Ok(Some(BTreeSet::from(["nested".to_string()])));

        // The child sends rows itself.
        write(&child, sends);
        for a_copy in [false, true] {
            assert_eq!(left_out(a_copy), nested(), "a copy: {a_copy}");
        }
        // A Protocol the child runs does.
        write(&child, "steps:\n  - name: deeper\n    op: run_protocol@1\n    with:\n      protocol: ./deeper\n");
        write(&grandchild, sends);
        assert_eq!(left_out(false), nested());
        // One that cannot be read, or is not a folder beside this one, counts as sending.
        std::fs::remove_file(child.join("arcform.yaml")).unwrap();
        assert_eq!(left_out(false), nested());
        assert!(sends_rows(
            dir.path(),
            "run_protocol@1",
            Some("namespace/name")
        ));
        assert!(sends_rows(dir.path(), "run_protocol@1", None));

        // A nested Protocol that sends nothing is run by a preview as before.
        write(&child, quiet);
        assert!(!sends_rows(dir.path(), "run_protocol@1", Some("./child")));
        assert_eq!(left_out(false), Ok(None));
    }

    #[test]
    fn a_step_that_reads_a_pack_this_machine_lacks_is_left_to_run_with_what_reads_it() {
        let steps = "steps:\n  - name: a\n    sql: models/a.sql\n  \
                     - name: addressed\n    op: parse_international_address@1\n    with:\n      \
                     input: a\n      column: n\n      output: a_addressed\n  \
                     - name: after\n    sql: models/after.sql\n";
        let dir = protocol(
            steps,
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 'x' AS n;"),
                (
                    "after.sql",
                    "CREATE OR REPLACE TABLE after AS FROM a_addressed;",
                ),
            ],
        );
        // With the pack on this machine, the Protocol runs as it stands.
        assert!(Without::of(dir.path(), false).unwrap().is_none());

        let packless = BTreeSet::from(["addressed".to_string()]);
        let mut only_run = false;
        let without = Without::reading(dir.path(), false, &packless, &mut only_run)
            .unwrap()
            .expect("a step waits for its pack");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["addressed", "after"].map(String::from))
        );
        assert!(only_run && !without.writes_a_file);
        assert_eq!(
            said(without.writes_a_file, only_run),
            NOT_PREVIEWED_ONLY_RUN
        );
    }

    #[test]
    fn sql_that_may_write_and_cannot_be_read_holds_the_preview_as_writing() {
        let dir = protocol(
            "steps:
  - name: a
    sql: models/a.sql
",
            &[("a.sql", "COPY (SELECT 'unterminated) TO 'a.csv';")],
        );
        let held = Without::of(dir.path(), false)
            .err()
            .expect("the preview is held");
        assert!(held.writes_a_file(), "since the step may write a file");
    }

    #[test]
    fn a_preview_arc_refuses_for_a_missing_pack_is_one_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let finished = |succeeded, log: &str| Finished {
            record: None,
            log: log.to_string(),
            succeeded,
        };
        let refused = "error: local assets: this run may not download packs\n  cause: needs \
                       libpostal, which is not installed";
        let told = past_a_missing_pack(dir.path(), finished(false, refused));
        assert_eq!(told.log, NOT_PREVIEWED_ONLY_RUN);
        assert!(!told.succeeded);
        // Any other failure, and a run that succeeded, are told as they are.
        let other = past_a_missing_pack(dir.path(), finished(false, "Catalog Error: no table"));
        assert_eq!(other.log, "Catalog Error: no table");
        assert!(past_a_missing_pack(dir.path(), finished(true, refused)).succeeded);
        // A run with a record ran steps before a nested Protocol was refused.
        let mut ran = finished(false, refused);
        ran.record = Some(dir.path().join("run.json"));
        assert_eq!(past_a_missing_pack(dir.path(), ran).log, refused);
    }

    #[test]
    fn a_refused_file_the_pack_check_met_is_named_to_the_window() {
        let why =
            "failed to read /Users/a/p/models/a.sql\n  cause: Permission denied (os error 13)";
        let log = names_a_refused_file(why).expect("a refused file");
        assert_eq!(
            crate::refusal::refusal_in_engine_text(&log),
            Some(PathBuf::from("/Users/a/p/models/a.sql"))
        );
        assert_eq!(names_a_refused_file("database is locked"), None);
    }

    #[test]
    fn a_held_preview_says_why_it_was_not_run() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(said(true, false), NOT_PREVIEWED);
        assert_eq!(said(true, true), NOT_PREVIEWED);
        assert_eq!(said(false, true), NOT_PREVIEWED_ONLY_RUN);
        assert_eq!(said(false, false), NOT_PREVIEWED_DATABASE);
        let held = held(dir.path(), "why", said(false, true));
        assert_eq!(held.log, NOT_PREVIEWED_ONLY_RUN);
        assert!(!held.succeeded);
        for sentence in [
            NOT_PREVIEWED,
            NOT_PREVIEWED_DATABASE,
            NOT_PREVIEWED_ONLY_RUN,
        ] {
            assert!(is_not_previewed(sentence));
        }
        assert!(!is_not_previewed("Catalog Error"));
    }

    #[test]
    fn a_copy_runs_an_operator_that_writes_inside_it() {
        let dir = protocol(
            "steps:\n  - name: export\n    op: parquet_export@1\n    with:\n      \
             input: a\n      dest: out/a.parquet\n  - name: away\n    op: parquet_export@1\n    \
             with:\n      input: a\n      dest: /elsewhere/a.parquet\n  - name: publish\n    \
             op: ducklake_publish@1\n    with:\n      file: out/a.parquet\n      \
             catalog: lake.ducklake\n      table: a\n",
            &[],
        );
        let without = Without::of(dir.path(), true)
            .unwrap()
            .expect("it writes outside");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["away", "publish"].map(String::from))
        );
    }

    /// A file sent to a store and a table sent to a spreadsheet leave the machine, so no copy
    /// runs them, though a spreadsheet's id has the look of a file in the folder.
    #[test]
    fn a_copy_runs_no_operator_that_sends_to_a_service() {
        let steps = "steps:\n  - name: export\n    op: parquet_export@1\n    with:\n      \
                     input: a\n      dest: out/all.parquet\n  \
                     - name: send\n    op: opendal_put@1\n    with:\n      \
                     from: out/all.parquet\n      to: s3://bucket/all.parquet\n  \
                     - name: sheet\n    op: google_sheets_write@1\n    with:\n      input: a\n      \
                     spreadsheet: 1AbCdEfGhIjKlMnOpQrStUvWxYz\n      sheet: Totals\n      \
                     credentials_env: GOOGLE_SHEETS_KEY\n";
        let dir = protocol(steps, &[]);
        let in_a_copy = Without::of(dir.path(), true)
            .unwrap()
            .expect("it sends to a service");
        assert_eq!(
            in_a_copy.left_out,
            BTreeSet::from(["send", "sheet"].map(String::from))
        );
        // In the Protocol's own folder each of the three is the analyst's to run.
        let in_place = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(
            in_place.left_out,
            BTreeSet::from(["export", "send", "sheet"].map(String::from))
        );
    }

    /// An archive, a Stata file and a store's listing are each written through a folder arc
    /// will not follow a link out of, so a preview that would run one over links is held. So
    /// is an extraction that removes what an earlier one left, and a fetch that sends a file
    /// as its body, while an extraction and a fetch without those settings are previewed.
    #[test]
    fn a_step_that_writes_through_a_folder_arc_checks_holds_the_preview() {
        let export = "  - name: export\n    op: parquet_export@1\n    with:\n      \
                      input: a\n      dest: /elsewhere/a.parquet\n";
        for (name, step) in [
            (
                "unpack",
                "  - name: unpack\n    op: archive_extract@1\n    with:\n      \
                 archive: raw/a.zip\n      members: [a.csv]\n      dest: raw/unpacked\n      \
                 remove_stale: true\n",
            ),
            (
                "ask",
                "  - name: ask\n    op: http_fetch@1\n    with:\n      \
                 url: https://example.invalid/ask\n      method: POST\n      \
                 body_file: ask.xml\n      out: raw/answer.xml\n",
            ),
            (
                "listing",
                "  - name: listing\n    op: opendal_list@1\n    with:\n      \
                 from: s3://bucket/raw/\n      to: raw/listing.parquet\n",
            ),
            (
                "pack",
                "  - name: pack\n    op: archive_create@1\n    with:\n      \
                 files: [README.md]\n      dest: out/all.zip\n",
            ),
            (
                "stata",
                "  - name: stata\n    op: stata_write@1\n    with:\n      input: a\n      \
                 dest: out/a.dta\n",
            ),
        ] {
            let dir = protocol(&format!("steps:\n{step}{export}"), &[]);
            std::fs::write(dir.path().join("README.md"), "").unwrap();
            arc::spec::Manifest::load(dir.path()).expect("arc loads it");
            let held = Without::of(dir.path(), true).err();
            assert_eq!(
                held.as_ref().map(WithoutErr::message),
                Some(format!("{name} does not run over links")).as_deref(),
                "{name}"
            );
        }
        // Without the setting that has arc check a folder, each is run over the links, and
        // the export beside it is what the preview leaves out.
        for (name, step) in [
            (
                "unpack",
                "  - name: unpack\n    op: archive_extract@1\n    with:\n      \
                 archive: raw/a.zip\n      members: [a.csv]\n      dest: raw/unpacked\n",
            ),
            (
                "unpack",
                "  - name: unpack\n    op: archive_extract@1\n    with:\n      \
                 archive: raw/a.zip\n      members: [a.csv]\n      dest: raw/unpacked\n      \
                 remove_stale: false\n",
            ),
            (
                "ask",
                "  - name: ask\n    op: http_fetch@1\n    with:\n      \
                 url: https://example.invalid/ask\n      method: POST\n      \
                 body: '{\"item\": 1}'\n      out: raw/answer.json\n",
            ),
        ] {
            let dir = protocol(&format!("steps:\n{step}{export}"), &[]);
            arc::spec::Manifest::load(dir.path()).expect("arc loads it");
            let previewed = Without::of(dir.path(), true)
                .unwrap_or_else(|why| panic!("{name} is previewed: {}", why.message()))
                .expect("the export is left out");
            assert_eq!(
                previewed.left_out,
                BTreeSet::from(["export".to_string()]),
                "{name}"
            );
        }
    }

    #[test]
    fn an_operator_that_publishes_is_left_out_with_what_reads_its_file() {
        let steps = "steps:\n  - name: a\n    sql: models/a.sql\n  \
                     - name: export\n    op: parquet_export@1\n    with:\n      input: a\n      \
                     dest: ./out/a.parquet\n  \
                     - name: check\n    op: finetype_validate@1\n    with:\n      \
                     parquet: out/a.parquet\n      schema: a.json\n  \
                     - name: publish\n    op: ducklake_publish@1\n    with:\n      \
                     file: out/a.parquet\n      catalog: ducklake:lake.ducklake\n      table: a\n  \
                     - name: back\n    sql: models/back.sql\n  \
                     - name: lake\n    sql: models/lake.sql\n  \
                     - name: more\n    sql: models/more.sql\n";
        let dir = protocol(
            steps,
            &[
                ("a.sql", "CREATE OR REPLACE TABLE a AS SELECT 1 AS n;"),
                (
                    "back.sql",
                    "CREATE OR REPLACE TABLE back AS FROM read_parquet('out/a.parquet');",
                ),
                (
                    "lake.sql",
                    "ATTACH 'ducklake:lake.ducklake' AS l; CREATE OR REPLACE TABLE lake AS FROM l.a;",
                ),
                ("more.sql", "CREATE OR REPLACE TABLE more AS FROM a;"),
            ],
        );
        let left_out = || {
            Without::of(dir.path(), false)
                .unwrap()
                .expect("it publishes")
                .left_out
        };
        assert_eq!(
            left_out(),
            BTreeSet::from(["export", "check", "publish", "back", "lake"].map(String::from))
        );

        // Once a Run has written them, what reads them is previewed over them.
        std::fs::create_dir_all(dir.path().join("out")).unwrap();
        std::fs::write(dir.path().join("out/a.parquet"), "").unwrap();
        std::fs::write(dir.path().join("lake.ducklake"), "").unwrap();
        assert_eq!(
            left_out(),
            BTreeSet::from(["export", "publish"].map(String::from))
        );
    }

    #[test]
    fn a_step_that_also_reads_an_unwritten_file_waits_with_what_reads_it() {
        let dir = protocol(
            "hooks:\n  on_success:\n    name: after\n    sql: models/after.sql\nsteps:\n  \
             - name: b\n    sql: models/b.sql\n  - name: c\n    sql: models/c.sql\n  \
             - name: back\n    sql: models/back.sql\n  - name: new\n    sql: models/new.sql\n",
            &[
                ("b.sql", "COPY (SELECT 1 AS n) TO 'b.csv';"),
                ("c.sql", "COPY (SELECT 1 AS n) TO 'c.csv';"),
                (
                    "back.sql",
                    "CREATE OR REPLACE TABLE back AS FROM read_csv(['b.csv', 'c.csv']);",
                ),
                ("new.sql", "CREATE OR REPLACE TABLE new AS FROM back;"),
                ("after.sql", "CREATE OR REPLACE TABLE after AS FROM back;"),
            ],
        );
        std::fs::write(dir.path().join("b.csv"), "n\n1\n").unwrap();
        let db = arc::spec::protocol_db_path(dir.path()).unwrap();
        if let Some(folder) = db.parent() {
            std::fs::create_dir_all(folder).unwrap();
        }
        duckdb::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TABLE _arcform_state AS SELECT 'back' AS step_name, 'success' AS status, \
                 current_timestamp AS last_run_at;",
            )
            .unwrap();
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["b", "c", "back", "new"].map(String::from))
        );
        assert!(
            !without.manifest.contains("on_success"),
            "{}",
            without.manifest
        );
    }

    #[test]
    fn a_database_that_cannot_be_read_holds_the_preview() {
        let dir = protocol(
            "steps:\n  - name: b\n    sql: models/b.sql\n  - name: c\n    sql: models/c.sql\n",
            &[
                ("b.sql", "COPY (SELECT 1 AS n) TO 'b.csv';"),
                (
                    "c.sql",
                    "CREATE OR REPLACE TABLE c AS FROM read_csv('b.csv');",
                ),
            ],
        );
        std::fs::write(dir.path().join("b.csv"), "n\n1\n").unwrap();
        assert!(Without::of(dir.path(), false).unwrap().is_some());
        let db = arc::spec::protocol_db_path(dir.path()).unwrap();
        if let Some(folder) = db.parent() {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(&db, "not a database".repeat(1000)).unwrap();
        assert!(Without::of(dir.path(), false).is_err());
    }

    #[test]
    fn a_glob_reading_an_unwritten_directory_export_is_left_out() {
        let dir = protocol(
            "steps:\n  - name: a\n    sql: models/a.sql\n  - name: partitioned\n    \
             sql: models/partitioned.sql\n  - name: dump\n    sql: models/dump.sql\n  \
             - name: read_sub\n    sql: models/read_sub.sql\n  - name: read_deep\n    \
             sql: models/read_deep.sql\n  - name: read_dump_star\n    \
             sql: models/read_dump_star.sql\n  - name: read_dump_deep\n    \
             sql: models/read_dump_deep.sql\n  - name: unrelated\n    \
             sql: models/unrelated.sql\n",
            &[
                (
                    "a.sql",
                    "CREATE OR REPLACE TABLE a AS SELECT 'north' AS region;",
                ),
                (
                    "partitioned.sql",
                    "COPY a TO 'out/2025' (FORMAT PARQUET, PARTITION_BY (region));",
                ),
                ("dump.sql", "EXPORT DATABASE 'exports' (FORMAT PARQUET);"),
                (
                    "read_sub.sql",
                    "CREATE OR REPLACE TABLE r1 AS FROM read_parquet('out/*/*.parquet');",
                ),
                (
                    "read_deep.sql",
                    "CREATE OR REPLACE TABLE r2 AS FROM read_parquet('out/**/*.parquet');",
                ),
                (
                    "read_dump_star.sql",
                    "CREATE OR REPLACE TABLE r3 AS FROM read_parquet('*/*.parquet');",
                ),
                (
                    "read_dump_deep.sql",
                    "CREATE OR REPLACE TABLE r4 AS FROM read_parquet('**/*.parquet');",
                ),
                (
                    "unrelated.sql",
                    "CREATE OR REPLACE TABLE u AS FROM read_parquet('other/*/*.parquet');",
                ),
            ],
        );
        let without = Without::of(dir.path(), false)
            .unwrap()
            .expect("it writes files");
        assert_eq!(
            without.left_out,
            BTreeSet::from(
                [
                    "dump",
                    "partitioned",
                    "read_deep",
                    "read_dump_deep",
                    "read_dump_star",
                    "read_sub",
                ]
                .map(String::from)
            )
        );
    }

    #[test]
    fn a_literal_names_the_file_the_folder_or_a_glob_over_it() {
        for (read, file, expected) in [
            ("ducklake:./l.ducklake", "l.ducklake", true),
            ("./out/a.csv", "out/a.csv", true),
            ("out/a.csv", "out/b.csv", false),
            ("out/parts/x.parquet", "out/parts", true),
            ("out/partsy", "out/parts", false),
            ("out/*.csv", "./out/a.csv", true),
            ("out/*.csv", "out/a.parquet", false),
            ("**/*.csv", "out/a.parquet", false),
            ("in/*.csv", "out/a.csv", false),
            ("*.csv", "big.csv", true),
            ("*.csv", "out/big.csv", false),
            ("**/*.csv", "big.csv", true),
            ("**/*.csv", "out/big.csv", true),
            ("**/*.csv", "/tmp/big.csv", false),
            ("**/*.csv", "s3://bucket/big.csv", false),
            ("big?.csv", "big1.csv", true),
            ("[^0-9]", "big.csv", false),
            ("*", "big.csv", false),
            ("**", "big.csv", false),
            ("out/*/*.parquet", "out/2025/", true),
            ("out/**/*.parquet", "out/2025/", true),
            ("out/*/", "out/2025/", true),
            ("*/*.parquet", "exports/", true),
            ("**/*.parquet", "exports/", true),
            ("*/", "exports/", true),
            ("in/*/*.parquet", "out/2025/", false),
            ("[^0-9]", "exports/", false),
        ] {
            assert_eq!(names(read, file), expected, "{read} {file}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_a_stand_in_preview_after_an_upstream_step_commits_forgets_left_out_exports() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = protocol(
            "steps:\n  - name: build_t\n    sql: models/build_t.sql\n  \
             - name: export_t\n    sql: models/export_t.sql\n",
            &[
                ("build_t.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS n;"),
                ("export_t.sql", "COPY (SELECT * FROM t) TO 'out.csv';"),
            ],
        );
        let db = arc::spec::protocol_db_path(dir.path()).unwrap();
        if let Some(folder) = db.parent() {
            std::fs::create_dir_all(folder).unwrap();
        }
        {
            let conn = duckdb::Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE _arcform_state (step_name VARCHAR, sql_hash VARCHAR, status VARCHAR, \
                 last_run_at TIMESTAMP);
                 INSERT INTO _arcform_state VALUES
                   ('build_t', 'old-hash', 'success', TIMESTAMP '2026-01-01 00:00:00'),
                   ('export_t', 'export-hash', 'success', TIMESTAMP '2026-01-01 00:00:00');",
            )
            .unwrap();
        }

        // Fake runner that simulates step 1 (`build_t`) committing to the
        // Protocol's DuckDB database and then stalling before exiting, at
        // which point cancellation kills it.
        let gate = tempfile::tempdir().unwrap();
        let committed = gate.path().join("committed");
        let started = gate.path().join("started");
        let script = gate.path().join("fake-arc");
        // Mutate `_arcform_state` from the test thread once the fake runner
        // signals it has started so this unit test needs no external CLI binary.
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.01; done\nexec sleep 60\n",
                started.display(),
                committed.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let worker_cancelled = std::sync::Arc::clone(&cancelled);
        let worker_dir = dir.path().to_path_buf();
        let runner = Runner::at(&script);
        let worker = std::thread::spawn(move || {
            run_unless_cancelled(&worker_dir, &runner, &worker_cancelled)
        });

        let wait_start = std::time::Instant::now();
        while !started.is_file() {
            assert!(
                wait_start.elapsed() < std::time::Duration::from_secs(10),
                "fake-arc never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Simulate step 1 committing a newer `last_run_at` to `_arcform_state`
        // before cancellation kills the child.
        {
            let conn = duckdb::Connection::open(&db).unwrap();
            conn.execute_batch(
                "UPDATE _arcform_state SET last_run_at = TIMESTAMP '2026-01-02 00:00:00' \
                 WHERE step_name = 'build_t';",
            )
            .unwrap();
        }
        std::fs::write(&committed, "done").unwrap();
        cancelled.store(true, Ordering::Release);

        let result = worker.join().expect("worker joined cleanly");
        assert!(result.is_none(), "cancelled preview must return None");

        let conn = duckdb::Connection::open(&db).unwrap();
        let hash: String = conn
            .query_row(
                "SELECT sql_hash FROM _arcform_state WHERE step_name = 'export_t'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            hash, "left out of a preview",
            "left-out export step must be forgotten in _arcform_state when a cancelled stand-in \
             preview already committed an upstream step"
        );
    }

    #[test]
    fn dropping_a_block_leaves_out_downstream_readers_of_inner_tables() {
        // 1. Block whose `only_if` reads an unwritten export: the block is dropped,
        //    so its inner table `u` is unmade and downstream reader `v` must wait
        //    for Run while unrelated step `w` stays in the preview.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models");
        std::fs::write(
            dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/export.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/t.csv' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/make_u.sql"),
            "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/read_u.sql"),
            "CREATE OR REPLACE TABLE v AS SELECT * FROM u;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE w AS SELECT * FROM seed;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "\
name: block_export_dep
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: export
    sql: models/export.sql
  - name: gate
    only_if: \"SELECT count(*) > 0 FROM read_csv('exports/t.csv')\"
    steps:
      - name: make_u
        sql: models/make_u.sql
  - name: read_u
    sql: models/read_u.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let without = Without::of(dir.path(), false)
            .expect("plans without export")
            .expect("stripped export and dependent block");
        assert!(
            without.left_out.contains("export"),
            "{:?}",
            without.left_out
        );
        assert!(without.left_out.contains("gate"), "{:?}", without.left_out);
        assert!(
            without.left_out.contains("make_u"),
            "{:?}",
            without.left_out
        );
        assert!(
            without.left_out.contains("read_u"),
            "downstream reader of dropped block's inner table must be left out: {:?}",
            without.left_out
        );
        assert!(
            !without.left_out.contains("unrelated"),
            "unrelated step must remain in preview: {:?}",
            without.left_out
        );

        // 2. Block whose `only_if` reads a server connection: dropping the block
        //    leaves out its inner step and downstream reader `read_u`, keeping `unrelated`.
        let conn_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(conn_dir.path().join("models")).expect("models");
        std::fs::write(
            conn_dir.path().join("models/make_u.sql"),
            "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            conn_dir.path().join("models/read_u.sql"),
            "CREATE OR REPLACE TABLE v AS SELECT * FROM u;\n",
        )
        .unwrap();
        std::fs::write(
            conn_dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE w AS SELECT 42 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            conn_dir.path().join("arcform.yaml"),
            "\
name: block_conn_dep
db: build/p.duckdb
connections:
  pg:
    type: postgres
    host: localhost
    database: app
steps:
  - name: gate
    only_if: \"SELECT count(*) > 0 FROM pg.flags\"
    steps:
      - name: make_u
        sql: models/make_u.sql
  - name: read_u
    sql: models/read_u.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let conn_without = Without::of(conn_dir.path(), false)
            .expect("plans without server connection")
            .expect("stripped server block");
        assert!(
            conn_without.left_out.contains("gate"),
            "{:?}",
            conn_without.left_out
        );
        assert!(
            conn_without.left_out.contains("make_u"),
            "{:?}",
            conn_without.left_out
        );
        assert!(
            conn_without.left_out.contains("read_u"),
            "downstream reader of server-blocked block's inner table must be left out: {:?}",
            conn_without.left_out
        );
        assert!(
            !conn_without.left_out.contains("unrelated"),
            "unrelated step must remain in preview: {:?}",
            conn_without.left_out
        );
    }

    #[test]
    fn emptying_a_for_each_block_leaves_out_readers_of_its_items_table_until_landed() {
        // 1. A `for_each` block whose sole inner step writes a file is emptied;
        //    its `<block>_items` table has not landed, so `summary` reading it is left out
        //    while `unrelated` stays in the preview.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models");
        std::fs::write(
            dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/export_item.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/summary.sql"),
            "CREATE OR REPLACE TABLE summary AS SELECT * FROM load_each_items;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/read_a.sql"),
            "CREATE OR REPLACE TABLE a_rows AS SELECT * FROM read_csv('exports/a.csv');\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE w AS SELECT * FROM seed;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("models/hook_summary.sql"),
            "SELECT count(*) FROM load_each_items;\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("arcform.yaml"),
            "\
name: list_items_unlanded
db: build/p.duckdb
hooks:
  on_success:
    name: hook_summary
    sql: models/hook_summary.sql
steps:
  - name: seed
    sql: models/seed.sql
  - name: load_each
    for_each:
      values: [a, b]
      key: ticker
    steps:
      - name: export_item
        sql: models/export_item.sql
  - name: summary
    sql: models/summary.sql
  - name: read_a
    sql: models/read_a.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let without = Without::of(dir.path(), false)
            .expect("plans without emptied list block")
            .expect("emptied block stripped");
        assert!(
            without.left_out.contains("load_each"),
            "{:?}",
            without.left_out
        );
        assert!(
            !without.manifest.contains("on_success"),
            "hook reading unlanded load_each_items must be stripped:\n{}",
            without.manifest
        );
        assert!(
            without.left_out.contains("summary"),
            "reader of emptied for_each block's items table must wait for Run: {:?}",
            without.left_out
        );
        assert!(
            without.left_out.contains("read_a"),
            "reader of unwritten for_each export exports/a.csv must wait for Run: {:?}",
            without.left_out
        );
        assert!(
            !without.left_out.contains("unrelated"),
            "unrelated step stays in preview: {:?}",
            without.left_out
        );

        // Once `load_each_items` has landed and `exports/a.csv` is on disk, both readers and the
        // hook preview.
        let db_path = dir.path().join("build/p.duckdb");
        std::fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        {
            let conn = duckdb::Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE load_each_items AS SELECT 'a' AS ticker;")
                .unwrap();
        }
        std::fs::create_dir_all(dir.path().join("exports")).unwrap();
        std::fs::write(dir.path().join("exports/a.csv"), "id\n1\n").unwrap();
        let landed_without = Without::of(dir.path(), false)
            .expect("plans with landed items table and existing export file")
            .expect("emptied block still stripped");
        assert!(
            landed_without.manifest.contains("on_success"),
            "hook reading landed load_each_items must stay:\n{}",
            landed_without.manifest
        );
        assert!(
            !landed_without.left_out.contains("summary"),
            "reader previews once load_each_items has landed: {:?}",
            landed_without.left_out
        );
        assert!(
            !landed_without.left_out.contains("read_a"),
            "reader previews once exports/a.csv exists on disk: {:?}",
            landed_without.left_out
        );

        // 2. A `for_each` block emptied by a server connection leaves out `summary` too.
        let srv_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(srv_dir.path().join("models")).expect("models");
        std::fs::write(
            srv_dir.path().join("models/pull.sql"),
            "CREATE OR REPLACE TABLE pulled AS SELECT * FROM pg.prices;\n",
        )
        .unwrap();
        std::fs::write(
            srv_dir.path().join("models/summary.sql"),
            "CREATE OR REPLACE TABLE summary AS SELECT * FROM load_each_items;\n",
        )
        .unwrap();
        std::fs::write(
            srv_dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE w AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            srv_dir.path().join("arcform.yaml"),
            "\
name: list_items_server
db: build/p.duckdb
connections:
  pg:
    type: postgres
    host: localhost
    database: app
steps:
  - name: load_each
    for_each:
      values: [a, b]
      key: ticker
    steps:
      - name: pull
        sql: models/pull.sql
  - name: summary
    sql: models/summary.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let srv_without = Without::of(srv_dir.path(), false)
            .expect("plans without server-emptied list block")
            .expect("server block stripped");
        assert!(
            srv_without.left_out.contains("load_each"),
            "{:?}",
            srv_without.left_out
        );
        assert!(
            srv_without.left_out.contains("summary"),
            "reader of server-emptied for_each block's items table must wait for Run: {:?}",
            srv_without.left_out
        );
        assert!(
            !srv_without.left_out.contains("unrelated"),
            "unrelated step stays in preview: {:?}",
            srv_without.left_out
        );

        // 3. Inline `for_each` where a second inner step reads the same `{{ticker}}` export
        //    template written by the first inner step: the inner reader waits in `left_out`
        //    while the files are absent.
        let inner_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(inner_dir.path().join("models")).expect("models");
        std::fs::write(
            inner_dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            inner_dir.path().join("models/export_item.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            inner_dir.path().join("models/read_item.sql"),
            "CREATE OR REPLACE TABLE item_rows AS SELECT * FROM read_csv('exports/{{ticker}}.csv');\n",
        )
        .unwrap();
        std::fs::write(
            inner_dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE w AS SELECT * FROM seed;\n",
        )
        .unwrap();
        std::fs::write(
            inner_dir.path().join("arcform.yaml"),
            "\
name: list_inner_template_reader
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: load_each
    for_each:
      values: [a, b]
      key: ticker
    steps:
      - name: export_item
        sql: models/export_item.sql
      - name: read_item
        sql: models/read_item.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let inner_without = Without::of(inner_dir.path(), false)
            .expect("plans inner template reader")
            .expect("export stripped");
        assert!(
            inner_without.left_out.contains("read_item"),
            "inner step reading unwritten exports/{{{{ticker}}}}.csv must be left out: {:?}",
            inner_without.left_out
        );
        assert!(
            !inner_without.left_out.contains("unrelated"),
            "unrelated step stays in preview: {:?}",
            inner_without.left_out
        );

        // 4. File-backed `for_each` where `exports/a.csv` exists on disk while `exports/b.csv`
        //    is missing: `read_a` previews while `read_b` is left out.
        let file_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(file_dir.path().join("models")).expect("models");
        std::fs::create_dir_all(file_dir.path().join("exports")).expect("exports");
        std::fs::write(file_dir.path().join("tickers.txt"), "a\nb\n").unwrap();
        std::fs::write(file_dir.path().join("exports/a.csv"), "id\n1\n").unwrap();
        std::fs::write(
            file_dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            file_dir.path().join("models/export_item.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            file_dir.path().join("models/read_a.sql"),
            "CREATE OR REPLACE TABLE a_rows AS SELECT * FROM read_csv('exports/a.csv');\n",
        )
        .unwrap();
        std::fs::write(
            file_dir.path().join("models/read_b.sql"),
            "CREATE OR REPLACE TABLE b_rows AS SELECT * FROM read_csv('exports/b.csv');\n",
        )
        .unwrap();
        std::fs::write(
            file_dir.path().join("arcform.yaml"),
            "\
name: list_file_partial_disk
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: load_each
    for_each:
      file: tickers.txt
      key: ticker
    steps:
      - name: export_item
        sql: models/export_item.sql
  - name: read_a
    sql: models/read_a.sql
  - name: read_b
    sql: models/read_b.sql
",
        )
        .unwrap();
        let file_without = Without::of(file_dir.path(), false)
            .expect("plans file-backed partial export")
            .expect("export stripped");
        assert!(
            !file_without.left_out.contains("read_a"),
            "reader of existing exports/a.csv must preview: {:?}",
            file_without.left_out
        );
        assert!(
            file_without.left_out.contains("read_b"),
            "reader of missing exports/b.csv must be left out even though exports/a.csv exists: {:?}",
            file_without.left_out
        );

        // 5. File-backed `for_each` writing partitioned directories (`exports/{{region}}`) with
        //    `exports/US/year=2024/a.parquet` present and `exports/EU` absent: a reader of
        //    `exports/EU/**/*.parquet` waits until EU's files exist on disk.
        let part_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(part_dir.path().join("models")).expect("models");
        std::fs::create_dir_all(part_dir.path().join("exports/US/year=2024")).expect("US dir");
        std::fs::write(part_dir.path().join("regions.txt"), "US\nEU\n").unwrap();
        std::fs::write(
            part_dir.path().join("exports/US/year=2024/a.parquet"),
            "placeholder",
        )
        .unwrap();
        std::fs::write(
            part_dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 2024 AS year, 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            part_dir.path().join("models/export_region.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/{{region}}' (FORMAT PARQUET, PARTITION_BY (year));\n",
        )
        .unwrap();
        std::fs::write(
            part_dir.path().join("models/read_eu.sql"),
            "CREATE OR REPLACE TABLE eu_rows AS SELECT * FROM read_parquet('exports/EU/**/*.parquet');\n",
        )
        .unwrap();
        std::fs::write(
            part_dir.path().join("arcform.yaml"),
            "\
name: list_partitioned_dir
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: export_each
    for_each:
      file: regions.txt
      key: region
    steps:
      - name: export_region
        sql: models/export_region.sql
  - name: read_eu
    sql: models/read_eu.sql
",
        )
        .unwrap();
        let part_missing = Without::of(part_dir.path(), false)
            .expect("plans partitioned dir with EU missing")
            .expect("export stripped");
        assert!(
            part_missing.left_out.contains("read_eu"),
            "reader of exports/EU/**/*.parquet must wait while EU folder is absent: {:?}",
            part_missing.left_out
        );
        std::fs::create_dir_all(part_dir.path().join("exports/EU/year=2024")).expect("EU dir");
        std::fs::write(
            part_dir.path().join("exports/EU/year=2024/b.parquet"),
            "placeholder",
        )
        .unwrap();
        let part_present = Without::of(part_dir.path(), false)
            .expect("plans partitioned dir with EU present")
            .expect("export still stripped");
        assert!(
            !part_present.left_out.contains("read_eu"),
            "reader of exports/EU/**/*.parquet must preview once EU files exist: {:?}",
            part_present.left_out
        );

        // 6. Two inline `for_each` blocks using the same template text `exports/{{ticker}}.csv`:
        //    block 1 exports `[a, b]` with just `a` on disk, while block 2 reads `[a]`. Block 2's
        //    reader expands to `exports/a.csv` alone and stays in preview instead of matching
        //    block 1's missing `b` via raw template text.
        let two_blocks_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(two_blocks_dir.path().join("models")).expect("models");
        std::fs::create_dir_all(two_blocks_dir.path().join("exports")).expect("exports");
        std::fs::write(two_blocks_dir.path().join("exports/a.csv"), "id\n1\n").unwrap();
        std::fs::write(
            two_blocks_dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )
        .unwrap();
        std::fs::write(
            two_blocks_dir.path().join("models/export_item.sql"),
            "COPY (SELECT * FROM seed) TO 'exports/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            two_blocks_dir.path().join("models/read_item.sql"),
            "CREATE OR REPLACE TABLE got AS SELECT * FROM read_csv('exports/{{ticker}}.csv');\n",
        )
        .unwrap();
        std::fs::write(
            two_blocks_dir.path().join("arcform.yaml"),
            "\
name: two_inline_lists
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: write_ab
    for_each:
      values: [a, b]
      key: ticker
    steps:
      - name: export_item
        sql: models/export_item.sql
  - name: read_a_only
    for_each:
      values: [a]
      key: ticker
    steps:
      - name: read_item
        sql: models/read_item.sql
",
        )
        .unwrap();
        let two_blocks_without = Without::of(two_blocks_dir.path(), false)
            .expect("plans two inline blocks")
            .expect("export stripped");
        assert!(
            !two_blocks_without.left_out.contains("read_item"),
            "inline reader over [a] must preview when exports/a.csv exists: {:?}",
            two_blocks_without.left_out
        );

        // 7. File-backed `for_each` exporting to a bare `'{{path}}'` destination: an unrelated
        //    step with plain SQL literals (`WHERE status = 'active'`) and `depends_on: [seed]`
        //    must stay in preview, while an inner step reading `'{{path}}'` waits in `left_out`.
        let bare_dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(bare_dir.path().join("models")).expect("models");
        std::fs::write(bare_dir.path().join("paths.txt"), "exports/a.csv\n").unwrap();
        std::fs::write(
            bare_dir.path().join("models/seed.sql"),
            "CREATE OR REPLACE TABLE seed AS SELECT 'active' AS status;\n",
        )
        .unwrap();
        std::fs::write(
            bare_dir.path().join("models/export_bare.sql"),
            "COPY (SELECT * FROM seed) TO '{{path}}' (HEADER, FORMAT CSV);\n",
        )
        .unwrap();
        std::fs::write(
            bare_dir.path().join("models/read_bare.sql"),
            "CREATE OR REPLACE TABLE bare_rows AS SELECT * FROM read_csv('{{path}}');\n",
        )
        .unwrap();
        std::fs::write(
            bare_dir.path().join("models/unrelated.sql"),
            "CREATE OR REPLACE TABLE active_rows AS SELECT * FROM seed WHERE status = 'active';\n",
        )
        .unwrap();
        std::fs::write(
            bare_dir.path().join("arcform.yaml"),
            "\
name: bare_template_export
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: export_each
    for_each:
      file: paths.txt
      key: path
    steps:
      - name: export_bare
        sql: models/export_bare.sql
      - name: read_bare
        sql: models/read_bare.sql
  - name: unrelated
    depends_on: [seed]
    sql: models/unrelated.sql
",
        )
        .unwrap();
        let bare_without = Without::of(bare_dir.path(), false)
            .expect("plans bare template export")
            .expect("export stripped");
        assert!(
            !bare_without.left_out.contains("unrelated"),
            "unrelated step with plain literal and depends_on must not match bare *: {:?}",
            bare_without.left_out
        );
        assert!(
            bare_without.left_out.contains("read_bare"),
            "inner reader of same bare '{{{{path}}}}' template must wait in left_out: {:?}",
            bare_without.left_out
        );
    }
}
