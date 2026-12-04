//! Letting a gate lane reuse the DuckDB it compiled in an earlier run.
//!
//! The tree patches in `libduckdb-sys` by path, and its build compiles
//! DuckDB's C++ from source. cargo decides whether a path package is fresh
//! by its files' modification times, and each gate run checks out a new
//! worktree whose files all carry new ones, so every run compiled DuckDB
//! again in each step that builds (clippy, check-release, doc and warm-cache).
//!
//! So before a run starts, [`settle`] gives the vendored crate's files one
//! modification time (`a_tree_with_the_recorded_folder_takes_the_recorded_time`), and records it in the lane beside the git tree id
//! of the crate's folder. When a later run's tree has the same id, its files
//! get the recorded time back, and cargo finds the lane's DuckDB build newer
//! than them and reuses it. When the id differs, or nothing is recorded, the
//! files get the current time, so cargo rebuilds, and that time is recorded.
//!
//! What keeps it correct: the record `(id, time)` is written before the run
//! builds anything, and only runs holding the lane's lock build into its
//! target directory, so whatever DuckDB build there is newer than the
//! recorded time was made from the files the recorded id names. A build
//! older than that time is from other files, and cargo rebuilds it, since the
//! files are newer. A run that stops before building leaves an older build
//! behind, which the next run with the same id rebuilds for that reason. The
//! prune keeps the crate's artifacts for the same reason it may: see
//! `prune::REUSED`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The vendored crate's folder in the tree.
pub const VENDORED: &str = "vendor/libduckdb-sys";

/// The record's file name in the lane's folder.
const RECORD: &str = "libduckdb-sys.times";

/// What [`settle`] did, for the run's first lines.
#[derive(Debug, PartialEq)]
pub enum Settled {
    /// The id matched the record, so the files took the recorded time.
    Reused,
    /// No record matched, so the files took the current time.
    Changed,
}

impl Settled {
    pub fn line(&self) -> &'static str {
        match self {
            Settled::Reused => {
                "the vendored libduckdb-sys is unchanged since this lane last built it, so the run reuses that DuckDB build"
            }
            Settled::Changed => {
                "the vendored libduckdb-sys differs from the one this lane last built, or the lane has none, so the run compiles DuckDB"
            }
        }
    }
}

/// Set the times of the vendored crate's files in `tree` from the record in
/// `lane_dir`, as the module's documentation says. On an error the record is
/// removed, so no later run reuses a build on its word, and the files keep
/// whatever times they have, which at worst makes cargo rebuild.
pub fn settle(tree: &Path, lane_dir: &Path) -> Result<Settled, String> {
    let record = lane_dir.join(RECORD);
    let settled = settle_inner(tree, &record);
    if settled.is_err() {
        let _ = fs::remove_file(&record);
    }
    settled
}

fn settle_inner(tree: &Path, record: &Path) -> Result<Settled, String> {
    let id = folder_id(tree)?;
    let folder = tree.join(VENDORED);
    if let Some(time) = read_record(record)
        .filter(|(recorded, _)| *recorded == id)
        .map(|(_, time)| time)
    {
        set_times(&folder, time)?;
        return Ok(Settled::Reused);
    }
    match fs::remove_file(record) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot remove {}: {e}", record.display())),
    }
    let now = SystemTime::now();
    set_times(&folder, now)?;
    write_record(record, &id, now)?;
    Ok(Settled::Changed)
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

/// The record's id and time; `None` when the record is missing or unreadable.
fn read_record(record: &Path) -> Option<(String, SystemTime)> {
    let text = fs::read_to_string(record).ok()?;
    let (id, nanos) = text.trim().split_once(' ')?;
    let nanos: u64 = nanos.parse().ok()?;
    Some((id.to_owned(), UNIX_EPOCH + Duration::from_nanos(nanos)))
}

/// Write the record whole or not at all, through a file renamed into place.
fn write_record(record: &Path, id: &str, time: SystemTime) -> Result<(), String> {
    let nanos = time
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("the clock reads before 1970: {e}"))?
        .as_nanos();
    let partial = record.with_extension("partial");
    fs::write(&partial, format!("{id} {nanos}\n"))
        .map_err(|e| format!("cannot write {}: {e}", partial.display()))?;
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

    #[test]
    fn a_tree_with_the_recorded_folder_takes_the_recorded_time() {
        let (first, second, lane) = trees("same");
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        let recorded = modified(&first.join(VENDORED).join("src/lib.rs"));
        assert_eq!(modified(&first.join(VENDORED).join("build.rs")), recorded);

        std::thread::sleep(Duration::from_millis(20));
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

        fs::write(second.join(VENDORED).join("build.rs"), "fn main() { }\n").unwrap();
        git(&second, &["commit", "--quiet", "-am", "two"]);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(settle(&second, &lane), Ok(Settled::Changed));
        let second_time = modified(&second.join(VENDORED).join("build.rs"));
        assert!(second_time > first_time);

        // Back to the first folder: the record now names the second, so the
        // first rebuilds too rather than reuse a build of other files.
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(settle(&first, &lane), Ok(Settled::Changed));
        assert!(modified(&first.join(VENDORED).join("build.rs")) > second_time);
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
        // With no record, the next run takes a new time.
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
