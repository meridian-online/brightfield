//! Letting a gate lane reuse the DuckDB it compiled in an earlier run.
//!
//! The tree patches in `libduckdb-sys` by path, and its build compiles
//! DuckDB's C++ from source. cargo decides whether a path package is fresh
//! by its files' modification times, and each gate run checks out a new
//! worktree whose files all carry new ones, so every run compiled DuckDB
//! again in each step that builds (clippy, check-release, doc and warm-cache).
//!
//! So before a run builds, [`settle`] gives the vendored crate's files one
//! modification time and records it in the lane with the git tree id of the
//! crate's folder, and after the run [`finish`] records when it ended. When a
//! later run's tree has the same id, its files get the recorded time back,
//! and cargo finds the lane's DuckDB build newer than them and reuses it.
//! Otherwise the files get the current time, cargo rebuilds, and that time
//! and id are recorded.
//!
//! What keeps it correct: a run reuses only when the record holds an end and
//! no DuckDB build in the lane is newer than that end. A run that does not
//! reuse records its start, with no end, before it builds anything, so
//! every DuckDB build made between the recorded start and end came from the
//! files the recorded id names. A build older than the start is from other
//! files, and cargo rebuilds it, since the files are newer. A build newer
//! than the end was made by something that keeps no record, such as a gate
//! started from a checkout without this module, so the run does not reuse.
//! A run that was compiling DuckDB afresh and was killed wrote no end, so the
//! next run does not reuse either. A run that reuses keeps the end it found
//! until [`finish`] moves it on, so stopping it leaves the build to the next
//! run (`a_reusing_run_that_was_stopped_leaves_the_build_to_the_next`).
//! If it had begun to build libduckdb-sys again, for a new feature set say,
//! cargo had already written to the unit's fingerprint when it was stopped, or
//! had left the unit without one: the first is newer than the end, so the next
//! run does not reuse, and the second cargo builds again itself.
//! The prune keeps the crate's artifacts so there is something to reuse:
//! see `prune::REUSED`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The vendored crate's folder in the tree.
pub const VENDORED: &str = "vendor/libduckdb-sys";

/// The package's name, as the target directory's `.fingerprint` names it.
const PACKAGE: &str = "libduckdb-sys";

/// The record's file name in the lane's folder.
const RECORD: &str = "libduckdb-sys.times";

/// What [`settle`] did, for the run's first lines.
#[derive(Debug, PartialEq)]
pub enum Settled {
    /// The id matched a finished run's record, so the files took its time.
    Reused,
    /// No finished run's record matched, so the files took the current time.
    Changed,
}

impl Settled {
    pub fn line(&self) -> &'static str {
        match self {
            Settled::Reused => {
                "the vendored libduckdb-sys is the one this lane last built, so the run reuses that DuckDB build"
            }
            Settled::Changed => {
                "the vendored libduckdb-sys is not one this lane has a finished build of, so the run compiles DuckDB"
            }
        }
    }
}

/// The lane's record: the folder's id, the time its files were given, the
/// process that last settled it, and the time up to which the lane's DuckDB
/// builds are known to come from those files, if any run got that far.
#[derive(Debug, PartialEq)]
struct Record {
    id: String,
    start: SystemTime,
    owner: u32,
    end: Option<SystemTime>,
}

/// Set the times of the vendored crate's files in `tree` from the record in
/// `lane_dir`, as the module's documentation says. On an error the record is
/// removed, so no later run reuses a build on its word, and the files keep
/// whatever times they have, which at worst makes cargo rebuild.
pub fn settle(tree: &Path, lane_dir: &Path) -> Result<Settled, String> {
    let record = lane_dir.join(RECORD);
    let settled = settle_inner(tree, &record, &lane_dir.join("target"));
    if settled.is_err() {
        let _ = fs::remove_file(&record);
    }
    settled
}

fn settle_inner(tree: &Path, record: &Path, target: &Path) -> Result<Settled, String> {
    let id = folder_id(tree)?;
    let folder = tree.join(VENDORED);
    let reusable = read_record(record).filter(|found| {
        found.id == id
            && found
                .end
                .is_some_and(|end| newest_build(target).is_none_or(|newest| newest <= end))
    });
    // A run that compiles DuckDB names no end while it is under way, so one
    // killed part way leaves none for the next to trust. A run that reuses
    // keeps the end, which still vouches for the build it found.
    let (start, end, settled) = match reusable {
        Some(found) => (found.start, found.end, Settled::Reused),
        None => (SystemTime::now(), None, Settled::Changed),
    };
    remove_record(record)?;
    set_times(&folder, start)?;
    write_record(
        record,
        &Record {
            id,
            start,
            owner: std::process::id(),
            end,
        },
    )?;
    Ok(settled)
}

/// Record that the run this process began in `lane_dir` with [`settle`] has
/// ended, so the next run may reuse its build. Call it once the run's builds
/// have stopped, still holding the lane, and before the prune. A record this
/// process did not begin is left as it is, so a run that stopped before it
/// settled never vouches for another run's build.
pub fn finish(lane_dir: &Path) -> Result<(), String> {
    let record = lane_dir.join(RECORD);
    let Some(found) = read_record(&record) else {
        return Ok(());
    };
    if found.owner != std::process::id() {
        return Ok(());
    }
    write_record(
        &record,
        &Record {
            end: Some(SystemTime::now()),
            ..found
        },
    )
}

/// The newest modification time among the files cargo keeps for
/// libduckdb-sys's fingerprints in `target`, which it writes each time it
/// builds the crate or runs its build script; `None` when the lane holds no such file.
fn newest_build(target: &Path) -> Option<SystemTime> {
    let mut newest = None;
    for profile in crate::prune::profile_dirs(target) {
        let units = fs::read_dir(profile.join(".fingerprint"))
            .into_iter()
            .flatten()
            .flatten();
        for unit in units {
            let is_ours = unit.file_name().to_str().is_some_and(|name| {
                name.strip_prefix(PACKAGE)
                    .is_some_and(|rest| rest.starts_with('-') && rest.len() == 17)
            });
            if !is_ours {
                continue;
            }
            for file in fs::read_dir(unit.path()).into_iter().flatten().flatten() {
                if let Ok(time) = file.metadata().and_then(|meta| meta.modified()) {
                    newest = newest.max(Some(time));
                }
            }
        }
    }
    newest
}

fn remove_record(record: &Path) -> Result<(), String> {
    match fs::remove_file(record) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", record.display())),
    }
}

/// The git tree id of the vendored folder at the tree's `HEAD`, refused when
/// the folder's files differ from it, since the id would then not name them.
fn folder_id(tree: &Path) -> Result<String, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(tree)
            .args(args)
            .output()
            .map_err(|e| format!("could not start git: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "`git {}` failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let dirty = git(&[
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--ignored",
        "--",
        VENDORED,
    ])?;
    if !dirty.is_empty() {
        return Err(format!("{VENDORED} differs from the tree's commit"));
    }
    git(&["rev-parse", &format!("HEAD:{VENDORED}")])
}

fn nanos(time: SystemTime) -> Result<u128, String> {
    time.duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .map_err(|e| format!("the clock reads before 1970: {e}"))
}

fn time_of(text: &str) -> Option<SystemTime> {
    text.parse()
        .ok()
        .map(|nanos| UNIX_EPOCH + Duration::from_nanos(nanos))
}

/// The lane's record; `None` when it is missing or unreadable.
fn read_record(record: &Path) -> Option<Record> {
    let text = fs::read_to_string(record).ok()?;
    let mut words = text.split_whitespace();
    let id = words.next()?.to_owned();
    let start = time_of(words.next()?)?;
    let owner = words.next()?.parse().ok()?;
    let end = match words.next() {
        Some(word) => Some(time_of(word)?),
        None => None,
    };
    Some(Record {
        id,
        start,
        owner,
        end,
    })
}

/// Write the record whole or not at all, through a file renamed into place.
fn write_record(record: &Path, found: &Record) -> Result<(), String> {
    let mut text = format!("{} {} {}", found.id, nanos(found.start)?, found.owner);
    if let Some(end) = found.end {
        text.push_str(&format!(" {}", nanos(end)?));
    }
    text.push('\n');
    let partial = record.with_extension("partial");
    fs::write(&partial, text).map_err(|e| format!("cannot write {}: {e}", partial.display()))?;
    fs::rename(&partial, record).map_err(|e| format!("cannot write {}: {e}", record.display()))
}

/// Give every file under `folder` the modification time `time`.
fn set_times(folder: &Path, time: SystemTime) -> Result<(), String> {
    let entries =
        fs::read_dir(folder).map_err(|e| format!("cannot read {}: {e}", folder.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", folder.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if kind.is_dir() {
            set_times(&path, time)?;
        } else if kind.is_file() {
            fs::File::open(&path)
                .and_then(|file| file.set_modified(time))
                .map_err(|e| format!("cannot set the time of {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("duckdb-times-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A repository with the vendored folder committed, and a second
    /// worktree of the same commit.
    fn trees(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = scratch(tag);
        let first = base.join("first");
        fs::create_dir_all(first.join(VENDORED).join("src")).unwrap();
        fs::write(first.join(VENDORED).join("build.rs"), "fn main() {}\n").unwrap();
        fs::write(first.join(VENDORED).join("src/lib.rs"), "\n").unwrap();
        fs::write(first.join("other.txt"), "\n").unwrap();
        git(&first, &["init", "--quiet"]);
        git(&first, &["add", "."]);
        git(&first, &["commit", "--quiet", "-m", "one"]);
        let second = base.join("second");
        git(
            &first,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                second.to_str().unwrap(),
            ],
        );
        let lane = base.join("lane");
        fs::create_dir_all(&lane).unwrap();
        (first, second, lane)
    }

    fn modified(path: &Path) -> SystemTime {
        fs::metadata(path).unwrap().modified().unwrap()
    }

    fn pause() {
        std::thread::sleep(Duration::from_millis(20));
    }

    #[test]
    fn a_tree_with_the_recorded_folder_takes_the_recorded_time() {
        let (first, second, lane) = trees("same");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        let recorded = modified(&first.join(VENDORED).join("src/lib.rs"));
        assert_eq!(modified(&first.join(VENDORED).join("build.rs")), recorded);
        assert_eq!(finish(&lane), Ok(()));

        pause();
        assert_eq!(settle(&second, &lane), Ok(Settled::Reused));
        for file in ["build.rs", "src/lib.rs"] {
            assert_eq!(
                modified(&second.join(VENDORED).join(file)),
                recorded,
                "{file}"
            );
        }
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_tree_with_another_folder_takes_a_new_time_and_replaces_the_record() {
        let (first, second, lane) = trees("changed");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        let first_time = modified(&first.join(VENDORED).join("build.rs"));
        assert_eq!(finish(&lane), Ok(()));

        fs::write(second.join(VENDORED).join("build.rs"), "fn main() { }\n").unwrap();
        git(&second, &["commit", "--quiet", "-am", "two"]);
        pause();
        assert_eq!(settle(&second, &lane), Ok(Settled::Changed));
        let second_time = modified(&second.join(VENDORED).join("build.rs"));
        assert!(second_time > first_time);
        assert_eq!(finish(&lane), Ok(()));

        // Back to the first folder: the record now names the second, so the
        // first rebuilds too rather than reuse a build of other files.
        pause();
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        assert!(modified(&first.join(VENDORED).join("build.rs")) > second_time);
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_compiling_run_that_never_finished_leaves_nothing_to_reuse() {
        let (first, second, lane) = trees("killed");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        pause();
        assert_eq!(settle(&second, &lane), Ok(Settled::Changed));
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    /// The lane's fingerprint file for one libduckdb-sys unit, written now.
    fn build(lane: &Path, unit: &str) {
        let unit = lane.join(format!("target/debug/.fingerprint/libduckdb-sys-{unit}"));
        fs::create_dir_all(&unit).unwrap();
        fs::write(unit.join("lib-libduckdb_sys"), "built").unwrap();
    }

    #[test]
    fn a_reusing_run_that_was_stopped_leaves_the_build_to_the_next() {
        let (first, second, lane) = trees("stopped");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        let recorded = modified(&first.join(VENDORED).join("build.rs"));
        build(&lane, "0123456789abcdef");
        pause();
        assert_eq!(finish(&lane), Ok(()));

        // Two runs in turn reuse the build and are stopped before they finish.
        for tree in [&second, &first] {
            pause();
            assert_eq!(settle(tree, &lane), Ok(Settled::Reused));
        }
        pause();
        assert_eq!(settle(&second, &lane), Ok(Settled::Reused));
        assert_eq!(modified(&second.join(VENDORED).join("build.rs")), recorded);
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_reusing_run_vouches_for_what_it_built_only_once_it_finishes() {
        let (first, second, lane) = trees("rebuilding");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        build(&lane, "0123456789abcdef");
        pause();
        assert_eq!(finish(&lane), Ok(()));

        // It builds another unit and finishes, which moves the end past it.
        pause();
        assert_eq!(settle(&second, &lane), Ok(Settled::Reused));
        build(&lane, "fedcba9876543210");
        pause();
        assert_eq!(finish(&lane), Ok(()));
        assert_eq!(settle(&first, &lane), Ok(Settled::Reused));

        // Stopped after it began to build, it leaves a build nothing vouches for.
        pause();
        build(&lane, "0123456789abcdef");
        assert_eq!(settle(&second, &lane), Ok(Settled::Changed));
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_build_newer_than_the_last_runs_end_is_not_reused() {
        let (first, second, lane) = trees("unrecorded");
        let unit = lane.join("target/debug/.fingerprint/libduckdb-sys-0123456789abcdef");
        fs::create_dir_all(&unit).unwrap();
        fs::write(unit.join("lib-libduckdb_sys"), "").unwrap();
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        assert_eq!(finish(&lane), Ok(()));

        // A build in the lane by something that keeps no record, such as a
        // gate from a checkout without this module.
        pause();
        fs::write(unit.join("lib-libduckdb_sys"), "rebuilt").unwrap();
        assert_eq!(settle(&second, &lane), Ok(Settled::Changed));
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_run_finishes_only_the_record_it_began() {
        let (first, _second, lane) = trees("owner");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        let mut found = read_record(&lane.join(RECORD)).unwrap();
        found.owner = std::process::id().wrapping_add(1);
        write_record(&lane.join(RECORD), &found).unwrap();
        assert_eq!(finish(&lane), Ok(()));
        assert_eq!(read_record(&lane.join(RECORD)).unwrap().end, None);
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_folder_that_differs_from_its_commit_removes_the_record() {
        let (first, second, lane) = trees("dirty");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        assert!(lane.join(RECORD).exists());

        fs::write(second.join(VENDORED).join("src/lib.rs"), "// edited\n").unwrap();
        assert!(settle(&second, &lane).is_err());
        assert!(!lane.join(RECORD).exists());
        // With no record, the next run takes a new time, and finishing a
        // run with no record writes none.
        assert_eq!(finish(&lane), Ok(()));
        assert!(!lane.join(RECORD).exists());
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_unreadable_record_counts_as_none() {
        let (first, _second, lane) = trees("garbled");
        fs::write(lane.join(RECORD), "not a record").unwrap();
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        assert!(read_record(&lane.join(RECORD)).is_some());
        fs::remove_dir_all(first.parent().unwrap()).unwrap();
    }
}
