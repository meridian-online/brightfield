//! **A preview run writes no file for the analyst.** Brightfield runs a
//! Protocol by itself to make the tables it shows: when an own-files Protocol
//! opens, when a file or a join is added to it, and when the canvas moves to a
//! node no run has reached. A step whose SQL is `COPY ... TO` or `EXPORT
//! DATABASE` would write or overwrite its file on each of those, so such a
//! preview leaves the writing out, and only the analyst's Run writes the file.
//!
//! arc runs a whole manifest, and runs the manifest of the folder it works in.
//! So a preview of a Protocol that writes a file runs in a **stand-in** folder:
//! links to everything in the Protocol's own, an `arcform.yaml` without the
//! writing, and the Protocol's database named by its path. The tables land where
//! the Protocol reads them, and the run's record under the Protocol's `build/`.
//! arc never records the step as done, so the next Run does not skip it as
//! current.
//!
//! What is left out:
//!
//! - a step whose SQL only writes a file;
//! - the writing statements of a step that also makes a table, which runs
//!   without them;
//! - a step that reads a file one of those would write and that is not on disk
//!   yet, and each step that reads what such a step makes, since the run would
//!   stop at it.
//!
//! The names of the steps left out are kept with the mark that the run is a
//! preview ([`crate::run::mark_preview_without`]), so the window still takes the
//! record on and shows them as not run. A Protocol that writes no file is
//! previewed in its own folder as it stands.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use brightfield_protocol::sql_assets::{file_writes, string_literals};
use serde_yaml::Value;

use crate::run::{Finished, Run, Runner};

/// What a preview says when it cannot run without writing a file.
pub const NOT_PREVIEWED: &str =
    "This Protocol has a step that writes a file, so Brightfield could not preview it. Click Run \
     to run it.";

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
    let without = match Without::of(dir) {
        Ok(Some(without)) => without,
        Ok(None) => {
            let finished = Run::begin(runner, dir, || {}).wait();
            crate::run::mark_preview(dir, &finished);
            return finished;
        }
        Err(why) => return held(dir, &why),
    };
    // The stand-in is at a path no trust record names, so the Protocol's own
    // folder is asked: a refused run ends at once, unrun, saying why.
    if crate::trust::refuses_run(dir) {
        return Run::begin(runner, dir, || {}).wait();
    }
    let stand_in = match StandIn::make(dir, &without) {
        Ok(stand_in) => stand_in,
        Err(why) => return held(dir, &why),
    };
    // A run waits for this process's reads of the database, and holds the
    // folders the Protocol reads, by the folder it is given.
    crate::protocol_panels::wait_for_db_reads(dir);
    let _hold = crate::run::hold_for(dir);
    let mut finished = Run::begin(runner, stand_in.folder(), || {}).wait();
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
    finished
}

/// A preview not run because it could write a file; `why` goes to the console.
fn held(dir: &Path, why: &str) -> Finished {
    eprintln!("no preview of {}: {why}", dir.display());
    Finished {
        record: None,
        log: NOT_PREVIEWED.to_string(),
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
}

/// `path` without a leading `./`.
fn plain(path: &str) -> &str {
    path.trim_start_matches("./")
}

/// The name of the step `step`.
fn name_of(step: &Value) -> &str {
    step.get("name").and_then(Value::as_str).unwrap_or_default()
}

/// The text of `sql` without the statements at `ranges`.
fn cut(sql: &str, ranges: impl DoubleEndedIterator<Item = (usize, usize)>) -> String {
    let mut text = sql.to_string();
    for (start, end) in ranges.rev() {
        // The semicolon goes too, so no empty statement is left.
        let rest = &sql[end..];
        let gap = rest.len() - rest.trim_start().len();
        let end = if rest.trim_start().starts_with(';') {
            end + gap + 1
        } else {
            end
        };
        text.replace_range(start..end, "");
    }
    text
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
    /// The manifest of the Protocol in `dir` without its writing, or `None`
    /// when no step or hook writes a file, or when arc would refuse to load it
    /// and so runs nothing.
    fn of(dir: &Path) -> Result<Option<Self>, String> {
        if arc::spec::Manifest::load(dir).is_err() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME))
            .map_err(|e| e.to_string())?;
        let mut manifest: Value = serde_yaml::from_str(&text).map_err(|e| e.to_string())?;
        let mut left_out = BTreeSet::new();
        let mut files = Vec::new();
        // Where the statements left out write, when that is known.
        let mut unwritten = Vec::new();
        let mut writes_a_file = false;

        // The step `step` without its writing; whether any of it is left.
        let mut strip = |step: &mut Value| -> Result<bool, String> {
            let Some(rel) = step.get("sql").and_then(Value::as_str) else {
                return Ok(true);
            };
            // arc says what is wrong with a file it cannot read.
            let Ok(sql) = std::fs::read_to_string(dir.join(rel)) else {
                return Ok(true);
            };
            let found = file_writes(&sql).ok_or_else(|| format!("{rel} could not be read"));
            let found = match found {
                Ok(found) => found,
                // A file that says neither word writes none, whatever it is.
                Err(_) if !may_write(&sql) => return Ok(true),
                Err(why) => return Err(why),
            };
            if found.writes.is_empty() {
                return Ok(true);
            }
            writes_a_file = true;
            unwritten.extend(found.writes.iter().filter_map(|w| w.to.clone()));
            if !found.makes_more {
                return Ok(false);
            }
            let file = format!(".preview-{}.sql", files.len());
            files.push((
                file.clone(),
                cut(&sql, found.writes.iter().map(|w| w.range)),
            ));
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
                if strip(&mut step)? {
                    kept.push(step);
                } else {
                    left_out.insert(name_of(&step).to_string());
                }
            }
            *steps = kept;
        }
        if !writes_a_file {
            return Ok(None);
        }

        // An address cannot be looked for, so it counts as not there.
        unwritten.retain(|to| to.contains("://") || !dir.join(plain(to)).exists());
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
        if let Some(steps) = manifest.get_mut("steps").and_then(Value::as_sequence_mut) {
            let waiting: BTreeSet<String> = steps
                .iter()
                .filter(|step| {
                    let mut read = string_literals(&sql_of(step));
                    if let Some(with) = step.get("with") {
                        strings(with, &mut read);
                    }
                    read.iter()
                        .any(|read| unwritten.iter().any(|to| names(read, to)))
                })
                .map(|step| name_of(step).to_string())
                .collect();
            if !waiting.is_empty() {
                left_out.extend(with_what_reads_them(dir, waiting)?);
                steps.retain(|step| !left_out.contains(name_of(step)));
            }
            // A path that climbs out of the folder would climb out of the
            // stand-in instead, and reach another place.
            for step in steps.iter() {
                let mut read = vec![sql_of(step)];
                strings(step, &mut read);
                if read.iter().any(|text| text.contains("../")) {
                    return Err(format!("{} reads a path outside the folder", name_of(step)));
                }
            }
        }

        let db = arc::spec::protocol_db_path(dir).map_err(|e| e.to_string())?;
        let db = std::path::absolute(&db).unwrap_or(db);
        manifest["db"] = db.to_string_lossy().into_owned().into();
        Ok(Some(Self {
            manifest: serde_yaml::to_string(&manifest).map_err(|e| e.to_string())?,
            left_out,
            files,
        }))
    }
}

/// Whether `sql`, which does not read as SQL, holds a word that writes a file.
fn may_write(sql: &str) -> bool {
    let sql = sql.to_ascii_lowercase();
    sql.contains("copy") || sql.contains("export")
}

/// The steps `out` of the Protocol in `dir`, with each step that reads what one
/// of them makes, as arc reads the Protocol.
fn with_what_reads_them(dir: &Path, mut out: BTreeSet<String>) -> Result<BTreeSet<String>, String> {
    let options = arc::spec::ReadOptions {
        duckdb: crate::run::reading_duckdb(),
    };
    let reading = arc::spec::read_protocol(dir, &options).map_err(|e| e.to_string())?;
    let mut unmade: BTreeSet<&str> = BTreeSet::new();
    // In run order, so one pass meets each step after what it reads.
    for step in &reading.steps {
        if out.contains(&step.name) || step.reads.iter().any(|r| unmade.contains(r.as_str())) {
            out.insert(step.name.clone());
            unmade.extend(step.creates.iter().map(String::as_str));
        }
    }
    Ok(out)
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
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name() != arc::spec::MANIFEST_FILENAME {
                link(&entry.path(), &root.path().join(entry.file_name()))
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut own = BTreeSet::from([arc::spec::MANIFEST_FILENAME.to_string()]);
        std::fs::write(
            root.path().join(arc::spec::MANIFEST_FILENAME),
            &without.manifest,
        )
        .map_err(|e| e.to_string())?;
        for (file, text) in &without.files {
            std::fs::write(root.path().join(file), text).map_err(|e| e.to_string())?;
            own.insert(file.clone());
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
        assert!(Without::of(dir.path()).unwrap().is_none());
    }

    #[test]
    fn a_step_that_also_makes_a_table_keeps_the_table() {
        let dir = protocol(
            TWO,
            &[
                (
                    "a.sql",
                    "CREATE TABLE a AS SELECT 1 AS n;\nCOPY a TO 'a.csv';\nCREATE TABLE c AS FROM a;",
                ),
                ("b.sql", "COPY a TO 'b.csv';"),
            ],
        );
        let without = Without::of(dir.path()).unwrap().expect("it writes files");
        assert_eq!(without.left_out, BTreeSet::from(["b".to_string()]));
        assert_eq!(without.files.len(), 1);
        assert_eq!(
            without.files[0].1,
            "CREATE TABLE a AS SELECT 1 AS n;\n\nCREATE TABLE c AS FROM a;"
        );
    }

    #[test]
    fn a_hook_that_writes_a_file_is_left_out() {
        let dir = protocol(
            "hooks:\n  on_success:\n    name: done\n    sql: models/b.sql\nsteps:\n  - name: a\n    \
             sql: models/a.sql\n",
            &[
                ("a.sql", "CREATE TABLE a AS SELECT 1 AS n;"),
                ("b.sql", "EXPORT DATABASE 'all';"),
            ],
        );
        let without = Without::of(dir.path()).unwrap().expect("it writes files");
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
                ("a.sql", "CREATE TABLE a AS FROM read_csv('../in.csv');"),
                ("b.sql", "COPY a TO 'b.csv';"),
            ],
        );
        assert!(Without::of(dir.path()).is_err());
    }

    #[test]
    fn a_literal_names_the_file_the_folder_or_a_glob_over_it() {
        for (read, file, expected) in [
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
