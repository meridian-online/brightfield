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
//! A step left to the analyst's Run is left out the same way, in the same
//! stand-in: one whose operator sends rows to a service (`SENDS_ROWS`), one
//! that runs a nested Protocol holding such a step, and one that reads a
//! downloaded asset pack this machine does not have, which arc would refuse the
//! whole run for (`steps_without_their_pack`).
//!
//! What is left out:
//!
//! - a step only Run runs, and each step that reads its table;
//! - a step whose SQL only writes a file, or whose operator writes or publishes
//!   one;
//! - the writing statements of a step that also makes a table, which runs
//!   without them;
//! - such a step whole, when its SQL does not rebuild its tables from scratch
//!   ([`rebuilds`]) or a step that follows from it does not, since the next Run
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
//! A hook is left out for the same reasons.
//!
//! The names of the steps left out are kept with the mark that the run is a
//! preview ([`crate::run::mark_preview_without`]), so the window still takes the
//! record on and shows them as not run. A Protocol that writes no file and has
//! no step only Run runs is previewed in its own folder as it stands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use brightfield_protocol::sql_assets::{file_writes, mentions, rebuilds, string_literals};
use serde_yaml::Value;

use crate::run::{Finished, Run, Runner};

/// What a preview says when it cannot run without writing a file.
pub const NOT_PREVIEWED: &str =
    "This Protocol has a step that writes a file, so Brightfield could not preview it. Click Run \
     to run it.";

/// What a preview says when it cannot run without a step only Run runs, in a Protocol that
/// writes no file: one that sends values to a service, or reads a download this computer
/// does not have.
pub const NOT_PREVIEWED_ONLY_RUN: &str =
    "This Protocol has a step that only Run runs, so Brightfield could not preview it. Click \
     Run to run it.";

/// Whether `log` is what a preview says when it was not run ([`NOT_PREVIEWED`],
/// [`NOT_PREVIEWED_ONLY_RUN`]).
#[must_use]
pub fn was_not_previewed(log: &str) -> bool {
    log == NOT_PREVIEWED || log == NOT_PREVIEWED_ONLY_RUN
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
/// What the preflight said, when it could not be read. The preview is then held, since a
/// run with a pack missing would be refused whole.
fn steps_without_their_pack(dir: &Path, runner: &Runner) -> Result<BTreeSet<String>, String> {
    let names_an_operator = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
        .ok()
        .and_then(|text| serde_yaml::from_str::<Value>(&text).ok())
        .is_some_and(|manifest| {
            let steps = manifest.get("steps").and_then(Value::as_sequence);
            let hooks = manifest.get("hooks").and_then(Value::as_mapping);
            steps
                .into_iter()
                .flatten()
                .chain(hooks.into_iter().flat_map(|hooks| hooks.values()))
                .any(|step| step.get("op").is_some())
        });
    if !names_an_operator || arc::spec::Manifest::load(dir).is_err() {
        return Ok(BTreeSet::new());
    }
    let report = crate::assets::PreflightJob::begin(runner, dir, || {})
        .wait()
        .map_err(|why| format!("arc could not say which packs its steps lack: {why}"))?;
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

/// What arc says of a run it refuses because a step's pack is not installed and the run may
/// not download it (`LocalAssetDownloadRefused` in arc's `error.rs`, at the revision
/// `Cargo.toml` pins).
const ARC_REFUSES_A_DOWNLOAD: &str = "this run may not download packs";

/// The preview `finished` as the window is told of it: one arc refused for a pack that is
/// not installed is a preview that was not run ([`NOT_PREVIEWED_ONLY_RUN`]), so an open
/// carries on over the tables the last run made. The preflight names the steps that lack a
/// pack by what the Protocol's own manifest would run, and the stand-in may run more: a step
/// run without its writing is new to arc, and so is each step after it. Nothing has run when
/// arc refuses, since it does so before the first step.
fn past_a_missing_pack(dir: &Path, finished: Finished) -> Finished {
    if finished.succeeded || !finished.log.contains(ARC_REFUSES_A_DOWNLOAD) {
        return finished;
    }
    held(dir, &finished.log, false)
}

/// How many Protocols deep a nested one is looked into for a step that sends rows; past it
/// the nested Protocol counts as sending.
const NESTED_DEPTH: usize = 8;

/// Whether the step `step` of the Protocol in `dir` sends rows to a service when it runs:
/// its operator is one of [`SENDS_ROWS`], or it runs a nested Protocol (`run_protocol`) with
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
    let steps = manifest.get("steps").and_then(Value::as_sequence);
    let hooks = manifest.get("hooks").and_then(Value::as_mapping);
    steps
        .into_iter()
        .flatten()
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
    run_in(dir, runner, false)
}

/// [`run`] for a scratch copy of a Protocol, `dir`: a file written inside the
/// copy is not the analyst's, so it is written, for a step that reads it. One
/// that would land outside the copy is left out, and so is any lake.
#[must_use]
pub(crate) fn run_in_a_copy(dir: &Path, runner: &Runner) -> Finished {
    run_in(dir, runner, true)
}

fn run_in(dir: &Path, runner: &Runner, a_copy: bool) -> Finished {
    // A refused run ends at once, unrun, saying why, whoever has the turn.
    if crate::trust::refuses_run(dir) {
        return Run::begin(runner, dir, || {}).wait();
    }
    // Held from before arc's record is read, which cannot be done while another
    // process runs the Protocol
    // (`a_preview_waits_its_turn_to_read_what_has_run`), until that record is
    // put right below, so a run in another Brightfield process neither meets
    // that write nor reads the record before it
    // (`a_preview_keeps_its_turn_until_the_steps_it_left_out_are_forgotten`).
    let lock = crate::run_lock::wait(dir);
    let packless = match steps_without_their_pack(dir, runner) {
        Ok(packless) => packless,
        // A file the system refuses is the window's to name, as it is when the run meets it.
        Err(why) if crate::refusal::refusal_in_engine_text(&why).is_some() => {
            return Finished {
                record: None,
                log: why,
                succeeded: false,
            };
        }
        Err(why) => return held(dir, &why, false),
    };
    // Whether a step writes a file, for what a held preview says.
    let mut writes = false;
    let without = match Without::reading(dir, a_copy, &packless, &mut writes) {
        Ok(Some(without)) => without,
        Ok(None) => {
            // The run takes its own turn, and would wait for this one.
            drop(lock);
            let finished = Run::begin(runner, dir, || {}).wait();
            crate::run::mark_preview(dir, &finished);
            return past_a_missing_pack(dir, finished);
        }
        Err(why) => return held(dir, &why, writes),
    };
    let before = match crate::own_files::step_records(&without.db) {
        Ok(before) => before,
        Err(why) => return held(dir, &why, writes),
    };
    // Asked again, since trust may have been taken back during the wait: the
    // stand-in is at a path no trust record names.
    if crate::trust::refuses_run(dir) {
        drop(lock);
        return Run::begin(runner, dir, || {}).wait();
    }
    let stand_in = match StandIn::make(dir, &without) {
        Ok(stand_in) => stand_in,
        Err(why) => return held(dir, &why, writes),
    };
    // A run waits for this process's reads of the database, and holds the
    // folders the Protocol reads, by the folder it is given.
    crate::protocol_panels::wait_for_db_reads(dir);
    let _hold = crate::run::hold_for(dir);
    let _values = crate::run_params::lend(dir, stand_in.folder());
    let mut finished = Run::finish_under(&lock, runner, stand_in.folder());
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
    past_a_missing_pack(dir, finished)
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

/// A preview not run because it could write a file (`writes`), or run a step only Run runs;
/// `why` goes to the console.
fn held(dir: &Path, why: &str, writes: bool) -> Finished {
    eprintln!("no preview of {}: {why}", dir.display());
    let said = if writes {
        NOT_PREVIEWED
    } else {
        NOT_PREVIEWED_ONLY_RUN
    };
    Finished {
        record: None,
        log: said.to_string(),
        succeeded: false,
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
}

/// The operators that write a file or publish one for others to read, each with
/// the `with:` keys that say where on this machine: the operators arc stages as
/// `publish`, less those that only check a file
/// (`every_operator_arc_stages_as_publish_is_left_out_or_only_checks`).
///
/// An operator that fetches, unpacks or models writes a file too, but as a step
/// on the way to a table, and a preview runs it.
const PUBLISHERS: [(&str, &[&str]); 5] = [
    ("parquet_export", &["dest", "descriptor_out"]),
    ("datapackage_describe", &["out"]),
    ("ducklake_write", &["local_catalog"]),
    ("ducklake_publish", &["catalog"]),
    ("lake_descriptor", &["out", "all"]),
];

/// The operators that send the analyst's rows to a host of someone else's: `reconcile` posts
/// each value of a column to a reference service. Only the analyst's Run sends them, so a
/// preview leaves such a step out wherever it would run, a copy included, with the steps that
/// read its table (`a_step_that_sends_rows_to_a_service_is_left_to_run_with_what_reads_it`),
/// and a step that runs a nested Protocol holding one ([`sends_rows`]).
pub(crate) const SENDS_ROWS: [&str; 1] = ["reconcile"];

/// The operators arc refuses to run where a folder they write under is a link
/// out of the Protocol's, as `build/` is in the stand-in.
const REFUSES_LINKS: [&str; 2] = ["run_protocol", "ydf"];

/// The operator `op` names, with or without a version.
fn op_name(op: &str) -> &str {
    op.split_once('@').map_or(op, |(name, _)| name).trim()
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

/// Whether the literal `read` names the written `file`: the same path, a file
/// inside it when it is a folder, or a glob it may match.
fn names(read: &str, file: &str) -> bool {
    let (read, file) = (plain(read), plain(file));
    let folder = file.trim_end_matches('/');
    read == file
        || read
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
        || read
            .find(['*', '?', '['])
            .is_some_and(|glob| !read[..glob].is_empty() && file.starts_with(&read[..glob]))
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

impl Without {
    /// [`Without::reading`] with no step short of its pack.
    #[cfg(test)]
    fn of(dir: &Path, a_copy: bool) -> Result<Option<Self>, String> {
        Self::reading(dir, a_copy, &BTreeSet::new(), &mut false)
    }

    /// The manifest of the Protocol in `dir` without its writing and without the steps left
    /// to Run: those that send rows to a service ([`sends_rows`]) and those named in
    /// `packless`, which read a pack this machine lacks. `None` when it has neither a step or
    /// hook that writes a file nor a step left to Run, or when arc would refuse to load it. In `a_copy`, a write
    /// that stays inside the folder is not left out. `writes` is set when a step or hook
    /// writes a file, whatever the outcome.
    fn reading(
        dir: &Path,
        a_copy: bool,
        packless: &BTreeSet<String>,
        writes: &mut bool,
    ) -> Result<Option<Self>, String> {
        if arc::spec::Manifest::load(dir).is_err() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .map_err(|e| e.to_string())?;
        let mut manifest: Value = serde_yaml::from_str(&text).map_err(|e| e.to_string())?;
        let mut left_out = BTreeSet::new();
        let mut files = Vec::new();
        // The steps that write a file and also do more.
        let mut cut = BTreeSet::new();
        // Those whose whole SQL, writing and all, a repeat may harm.
        let mut cut_once = BTreeSet::new();
        // Where the statements left out write, when that is known.
        let mut unwritten = Vec::new();
        // Whether the manifest is run from a stand-in, less some of what it says.
        let mut stands_in = false;
        // The steps only Run runs.
        let mut only_run = BTreeSet::new();

        let stays = |to: &str| a_copy && crate::node_preview::writes_inside(to);

        // The step `step` without its writing; whether any of it is left.
        let mut strip = |step: &mut Value| -> Result<bool, String> {
            let op = step.get("op").and_then(Value::as_str);
            let nested = step
                .get("with")
                .and_then(|with| with.get("protocol"))
                .and_then(Value::as_str);
            if packless.contains(name_of(step)) || op.is_some_and(|op| sends_rows(dir, op, nested))
            {
                stands_in = true;
                only_run.insert(name_of(step).to_string());
                return Ok(false);
            }
            if let Some(keys) = op.and_then(published_by) {
                let with = step.get("with");
                let to: Vec<&str> = keys
                    .iter()
                    .filter_map(|key| with?.get(key)?.as_str())
                    .collect();
                // A lake may be on a server, whatever its catalogue is named.
                let lake = op.is_some_and(|op| op_name(op).starts_with("ducklake_"));
                if a_copy && !lake && to.iter().all(|to| stays(to)) {
                    return Ok(true);
                }
                stands_in = true;
                *writes = true;
                unwritten.extend(to.into_iter().map(str::to_string));
                return Ok(false);
            }
            let Some(rel) = step.get("sql").and_then(Value::as_str) else {
                return Ok(true);
            };
            // arc says what is wrong with a file it cannot read.
            let Ok(sql) = std::fs::read_to_string(dir.join(rel)) else {
                return Ok(true);
            };
            let found = file_writes(&sql).ok_or_else(|| format!("{rel} could not be read"));
            let mut found = match found {
                Ok(found) => found,
                // A file that says neither word writes none, whatever it is.
                Err(_) if !may_write(&sql) => return Ok(true),
                Err(why) => {
                    // It may write a file, which is why the preview is held.
                    *writes = true;
                    return Err(why);
                }
            };
            let all = found.writes.len();
            found.writes.retain(|w| !w.to.as_deref().is_some_and(stays));
            // A statement that stays is work the step still does.
            found.makes_more |= found.writes.len() < all;
            if found.writes.is_empty() {
                return Ok(true);
            }
            stands_in = true;
            *writes = true;
            unwritten.extend(found.writes.iter().filter_map(|w| w.to.clone()));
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
                if let Some(step) = hooks.get_mut(hook) {
                    if !strip(step)? {
                        hooks.remove(hook);
                    }
                }
            }
        }
        if let Some(steps) = manifest.get_mut("steps").and_then(Value::as_sequence_mut) {
            let mut kept = Vec::with_capacity(steps.len());
            for mut step in std::mem::take(steps) {
                let sql = step.get("sql").cloned();
                if strip(&mut step)? {
                    if step.get("sql") != sql.as_ref() {
                        cut.insert(name_of(&step).to_string());
                        let whole = sql.as_ref().and_then(Value::as_str);
                        let whole =
                            whole.and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok());
                        if !whole.is_some_and(|sql| rebuilds(&sql)) {
                            cut_once.insert(name_of(&step).to_string());
                        }
                    }
                    kept.push(step);
                } else {
                    left_out.insert(name_of(&step).to_string());
                }
            }
            *steps = kept;
        }
        if !stands_in {
            return Ok(None);
        }

        // An address cannot be looked for, so it counts as not there.
        let (written, unwritten): (Vec<String>, Vec<String>) = unwritten
            .into_iter()
            .partition(|to| !to.contains("://") && dir.join(plain(to)).exists());
        let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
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
        let reads_one_of = |step: &Value, files: &[String]| {
            let mut read = string_literals(&sql_of(step));
            for key in ["with", "depends_on"] {
                if let Some(value) = step.get(key) {
                    strings(value, &mut read);
                }
            }
            read.iter()
                .any(|read| files.iter().any(|to| names(read, to)))
        };
        let waits = |step: &Value| reads_one_of(step, &unwritten);
        let mut unmade = BTreeSet::new();
        if let Some(steps) = manifest.get_mut("steps").and_then(Value::as_sequence_mut) {
            let reading = |files: &[String]| -> BTreeSet<String> {
                steps
                    .iter()
                    .filter(|step| reads_one_of(step, files))
                    .map(|step| name_of(step).to_string())
                    .collect()
            };
            let (mut missing, there) = (reading(&unwritten), reading(&written));
            // What reads the table of a step only Run runs waits for Run with it.
            missing.extend(only_run.iter().cloned());
            // The steps a repeat may harm. A copy has a database of its own, where
            // each step runs this once.
            let once: BTreeSet<String> = steps
                .iter()
                .filter(|step| !a_copy && step.get("sql").is_some())
                .filter(|step| {
                    // One without its writing no longer says what the writing read.
                    cut_once.contains(name_of(step)) || !rebuilds(&sql_of(step))
                })
                .map(|step| name_of(step).to_string())
                .collect();
            if once.is_empty() {
                cut.clear();
            }
            if !(missing.is_empty() && there.is_empty() && cut.is_empty()) {
                let ran = crate::own_files::recorded_steps(&db)?;
                let protocol = reading_of(dir)?;
                let held;
                (held, unmade) = held_for_run(&protocol, missing, &there, &cut, &once, &ran);
                left_out.extend(held);
            }
            steps.retain(|step| !left_out.contains(name_of(step)));
        }
        if let Some(hooks) = manifest.get_mut("hooks").and_then(Value::as_mapping_mut) {
            for hook in HOOKS {
                // arc's reading says nothing of what a hook reads.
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
        let steps = manifest.get("steps").and_then(Value::as_sequence);
        let hooks = manifest.get("hooks").and_then(Value::as_mapping);
        for step in steps
            .into_iter()
            .flatten()
            .chain(hooks.into_iter().flat_map(|hooks| hooks.values()))
        {
            let op = step.get("op").and_then(Value::as_str).map(op_name);
            if op.is_some_and(|op| REFUSES_LINKS.contains(&op)) {
                return Err(format!("{} does not run over links", name_of(step)));
            }
            let mut read = vec![sql_of(step)];
            strings(step, &mut read);
            if read.iter().any(|text| text.contains("../")) {
                return Err(format!("{} reads a path outside the folder", name_of(step)));
            }
        }
        // arc stages an input in the folder it runs in, and refuses one that is
        // a link out of it, as each is in the stand-in.
        if manifest
            .get("inputs")
            .and_then(Value::as_mapping)
            .is_some_and(|inputs| !inputs.is_empty())
        {
            return Err("it declares inputs".to_string());
        }
        // Neither is a preview's to make, and arc refuses each as a link.
        if let Some(manifest) = manifest.as_mapping_mut() {
            manifest.remove("outputs");
            manifest.remove("report");
        }

        let db = std::path::absolute(&db).unwrap_or(db);
        manifest["db"] = db.to_string_lossy().into_owned().into();
        Ok(Some(Self {
            manifest: serde_yaml::to_string(&manifest).map_err(|e| e.to_string())?,
            left_out,
            files,
            db,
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
        Ok(reading
            .steps
            .iter()
            .filter(|step| {
                let mut tables = step.reads.iter().chain(&step.creates).chain(&step.changes);
                tables.next().is_none() || follow.contains(&step.name)
            })
            .map(|step| step.name.clone())
            .filter(|name| self.left_out.contains(name))
            .collect())
    }
}

/// Whether `sql`, which does not read as SQL, holds a word that writes a file.
fn may_write(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    sql.contains("copy") || sql.contains("export")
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
        for step in &reading.steps {
            let repeats_one_that_stands = cut.contains(&step.name) && {
                let follow = repeated_with(reading, std::iter::once(step.name.clone()));
                let mut steps = reading.steps.iter();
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
        let of = || reading.steps.iter().filter(|s| again.contains(&s.name));
        let made: BTreeSet<&String> = of().flat_map(|step| &step.creates).collect();
        let changed: BTreeSet<&String> = of().flat_map(|step| &step.changes).collect();
        let follows: Vec<String> = reading
            .steps
            .iter()
            .filter(|step| {
                let mut reads = step.reads.iter();
                reads.any(|table| made.contains(table) || changed.contains(table))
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
        let tables: BTreeSet<&String> = reading
            .steps
            .iter()
            .filter(|step| stand.contains(&step.name))
            .flat_map(|step| step.creates.iter().chain(&step.changes))
            .collect();
        let before = stand.len();
        for step in &reading.steps {
            let mut touches = step.reads.iter().chain(&step.creates).chain(&step.changes);
            if ran.contains(&step.name) && touches.any(|table| tables.contains(table)) {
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
    for step in &reading.steps {
        let mut needs = step.reads.iter().chain(&step.changes);
        if out.contains(&step.name) || needs.any(|name| unmade.contains(name)) {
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
             - name: count\n    command: wc b.csv\n    depends_on: [b.csv]\n  - name: back\n    \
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
            BTreeSet::from(["b", "back", "count", "more"].map(String::from))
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
    fn every_operator_arc_stages_as_publish_is_left_out_or_only_checks() {
        // Each reads a file, says whether it is sound, and writes nothing.
        const CHECKS: [&str; 2] = ["finetype_validate", "frictionless_validate"];
        for name in arc::spec::operator_catalog_names() {
            let publishes = arc::spec::default_stage_for_operator(name) == Some("publish");
            let keys = published_by(&format!("{name}@1"));
            assert_eq!(
                keys.is_some(),
                publishes && !CHECKS.contains(&name),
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
        assert_eq!(held.as_deref(), Some("child does not run over links"));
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
            let mut writes = false;
            let without = Without::reading(dir.path(), a_copy, &BTreeSet::new(), &mut writes);
            assert!(!writes, "no step writes a file");
            without.map(|without| without.map(|without| without.left_out))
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
        let mut writes = false;
        let without = Without::reading(dir.path(), false, &packless, &mut writes)
            .unwrap()
            .expect("a step waits for its pack");
        assert_eq!(
            without.left_out,
            BTreeSet::from(["addressed", "after"].map(String::from))
        );
        assert!(!writes, "no step writes a file");
    }

    #[test]
    fn sql_that_may_write_and_cannot_be_read_holds_the_preview_as_writing() {
        let dir = protocol(
            "steps:\n  - name: a\n    sql: models/a.sql\n",
            &[("a.sql", "COPY (SELECT 'unterminated) TO 'a.csv';")],
        );
        let mut writes = false;
        let held = Without::reading(dir.path(), false, &BTreeSet::new(), &mut writes);
        assert!(held.is_err(), "the preview is held");
        assert!(writes, "since the step may write a file");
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
    }

    #[test]
    fn a_held_preview_says_whether_a_step_writes_a_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(held(dir.path(), "why", true).log, NOT_PREVIEWED);
        assert_eq!(held(dir.path(), "why", false).log, NOT_PREVIEWED_ONLY_RUN);
        assert!(was_not_previewed(NOT_PREVIEWED) && was_not_previewed(NOT_PREVIEWED_ONLY_RUN));
        assert!(!was_not_previewed("Catalog Error"));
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
    fn a_literal_names_the_file_the_folder_or_a_glob_over_it() {
        for (read, file, expected) in [
            ("ducklake:./l.ducklake", "l.ducklake", true),
            ("./out/a.csv", "out/a.csv", true),
            ("out/a.csv", "out/b.csv", false),
            ("out/parts/x.parquet", "out/parts", true),
            ("out/partsy", "out/parts", false),
            ("out/*.csv", "./out/a.csv", true),
            ("in/*.csv", "out/a.csv", false),
        ] {
            assert_eq!(names(read, file), expected, "{read} {file}");
        }
    }
}
