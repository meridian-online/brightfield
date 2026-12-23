//! The earlier versions of the example Protocols on this computer, and
//! clearing the ones the analyst never changed.
//!
//! An example is written to `protocols/v{revision}/{id}` under
//! [`starts::datasets_dir`], and a build that changes it writes the new
//! revision beside the old one ([`starts::protocol_path`]). The older folder
//! is an ordinary Protocol an analyst may have edited, so nothing removes it
//! on its own. The Downloaded assets sheet shows what the older folders take
//! as one row under Runtime artefacts, and its Clear removes those that are
//! provably as Brightfield and a run left them. Any other is kept.
//!
//! A folder is unchanged when both hold:
//!
//! - Its files, less what a run makes, hash to the value recorded for that
//!   revision in [`SHIPPED_FOLDER_HASHES`]. An edit, a saved chart or any
//!   other added file changes the hash.
//! - Each file its steps fetched or unpacked is as the run left it: no newer
//!   than the first successful run's record, or matching the SHA-256 arc
//!   noted beside a fetched file.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::assets::{RuntimeArtefactItem, StorageSummary};
use crate::starts;

/// The storage category the sheet's Clear names for these folders. It is
/// Brightfield's own: arc knows nothing of the examples.
pub const CLEAR_CATEGORY: &str = "earlier-examples";

/// The row's name in the Downloaded assets sheet.
pub const ROW_NAME: &str = "Earlier versions of examples";

/// What a folder being removed is renamed to first, so a removal that stops
/// part way leaves a folder the next Clear finishes rather than one that
/// looks edited.
const REMOVING_SUFFIX: &str = ".removing";

/// The file arc notes the Protocol's folder in, beside its working database.
const DB_MARKER: &str = "protocol-path";

/// The content hash ([`folder_hash`]) of each example's folder at each
/// revision that has shipped, as `(start id, revision, sha256)`.
///
/// Rows are added, never replaced: an older row is how an older folder is
/// known to be unchanged.
pub const SHIPPED_FOLDER_HASHES: &[(&str, u32, &str)] = &[
    (
        starts::PALMER_PENGUINS,
        1,
        "22be6ee482cd01180e1e04505e7bc71797f3e618225e5d97a612668d20bfd78e",
    ),
    (
        starts::PALMER_PENGUINS,
        2,
        "b0ae6b126cd5573eaa0f8d041cf5d5a2dccea408af3bb50fc8d093e39cb030e3",
    ),
    (
        starts::PALMER_PENGUINS,
        3,
        "a89a64817b9776ab4638a4cb1d91a0c8368624c2236b41a482ee6a30f8f4f42c",
    ),
    (
        starts::PALMER_PENGUINS,
        4,
        "797676e2ac21cbc87c3dd29522211a7dd1628e4be86fb503afd5c6ae1026d5f1",
    ),
    (
        starts::PALMER_PENGUINS,
        5,
        "8bc159e49669807756ef60c39d55aa05fde53e8379d4f6f910e28ee460125e7c",
    ),
    (
        starts::USGS_EARTHQUAKES,
        1,
        "3deb5fa0f2e1a92fcd563a17f06f44f509f7066145ee5a30061d5344bce0806f",
    ),
    (
        starts::USGS_EARTHQUAKES,
        2,
        "4a08d94abcce1c0ad4226c5dd25fddaeee42dadbea7d548248875c894e752a00",
    ),
    (
        starts::USGS_EARTHQUAKES,
        3,
        "6d3edd1cdc37a25c2f9d1bbd6f71599b231599e264ea6bb284a9489ccb8ae205",
    ),
    (
        starts::USGS_EARTHQUAKES,
        4,
        "3c20157c9eb88796ffb6fb464d1f96c3ebfdef288476f15290643bfc72085ca8",
    ),
    (
        starts::USGS_EARTHQUAKES,
        5,
        "1488f1ac93665e43a08a2ca0cdcd76d64eb831c32e8d6567f00cd761d42ae50b",
    ),
    (
        starts::USGS_EARTHQUAKES,
        6,
        "37393bacc90d44e85f45e6aaafd0fc28cf116fc4f62f115fe125a2fb64131c1f",
    ),
    (
        starts::USGS_EARTHQUAKES,
        7,
        "b59f8f4d44b1cae3ba84eb8e009e02d6cea1c2fa1cc9bb88c12072ecd819e591",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        1,
        "dd27c9c29c6ea30aa4c003b58bb6011fd4cbc0a311d046541ea4f629aa384961",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        2,
        "a7a45b3f14415f977d17eb9474f809fb24d57151f966dbf30aa05ccf81287206",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        3,
        "e7aaa5387fcb69af263478aaf1d7d0280534f95055f9556cba58ec93ea6a9f5d",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        4,
        "f538e91c361da0527d0fa6b797b2922c03b89ff074135afbf229adad703ff4ee",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        5,
        "c90e4253a8bd509bd454e9288020fbf5f3f6ffec7bf70f4739cdc5cd238e48a9",
    ),
    (
        starts::NYC_YELLOW_TAXI,
        6,
        "dde787bfaa116acde7d973ed0e8913bbc2046dbfda145303c2a870b7c275e5a3",
    ),
    (
        starts::ONLINE_RETAIL,
        1,
        "d640c3f69524fbd629e6335f12e12da3342626244727b811495dba2e3802a57f",
    ),
    (
        starts::ONLINE_RETAIL,
        2,
        "5138fdd1c2f88d4229ae3ccdf886cdba4d25abc859cd5438a9ad81f9bdc2d271",
    ),
    (
        starts::ONLINE_RETAIL,
        3,
        "30e01bedf39cdfc29eb908c59184077b31f0242018f20e030ee40f17cd982e9c",
    ),
    (
        starts::ONLINE_RETAIL,
        4,
        "10b9e918370a7ce857368aa62cbc713e9a60569a08a332a4e9d7c16b0b343f63",
    ),
    (
        starts::ONLINE_RETAIL,
        5,
        "243d8ee567dd982d9e405b0f4f94bb45ca8bd0e746ca3f925ff78d1a67917c5a",
    ),
    (
        starts::ONLINE_RETAIL,
        6,
        "5bdc0e8367ee8c9c3f6de7b1a30f4540bcb0da0fe25fb27c4c95f5ef6fa5299f",
    ),
    (
        starts::EPOCH_AI_MODELS,
        1,
        "64562e7e18ceb65c19b6d12a289d6188e32548b72fc8630fd5ac5619d1781866",
    ),
    (
        starts::EPOCH_AI_MODELS,
        2,
        "e0b32a200e4641a74767c5e266a33bda069b2d3b92596ec32fbcb2c4ae1232e0",
    ),
    (
        starts::EPOCH_AI_MODELS,
        3,
        "bb3989295c574ebcd42f0982c615378aa5d23e69f7317ffb452e03750f908e2e",
    ),
    (
        starts::EPOCH_AI_MODELS,
        4,
        "0df6032c962bcf526039c06cb3b5c4a0ed2877fa4fe1c722baf210d35c30fb70",
    ),
    (
        starts::EPOCH_AI_MODELS,
        5,
        "c1babd293aa74d83c4b79fa86bd959e646d9abc9d0bc876e45c431a4c40d8987",
    ),
    (
        starts::EPOCH_AI_MODELS,
        6,
        "438ee28e53ea0fbccde164b123a410e62fdc6b40456a189aebdee4026f1bd03c",
    ),
];

/// The SHA-256 of a folder's files: each path, a NUL, its length and its
/// bytes, in path order.
#[must_use]
pub fn folder_hash<P: AsRef<str>, B: AsRef<[u8]>>(files: &[(P, B)]) -> String {
    let mut files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, bytes)| (path.as_ref(), bytes.as_ref()))
        .collect();
    files.sort_by_key(|(path, _)| *path);
    let mut hasher = Sha256::new();
    for (path, bytes) in files {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    format!("{:x}", hasher.finalize())
}

/// The earlier versions of the examples on this computer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EarlierExamples {
    /// The folders Clear removes, each with its size on disk.
    pub removable: Vec<(PathBuf, u64)>,
    /// How many Clear keeps: open in the window, or not provably unchanged.
    pub kept: usize,
}

impl EarlierExamples {
    /// The bytes Clear gives back.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.removable.iter().map(|(_, bytes)| bytes).sum()
    }

    /// The sheet's row, or `None` when no earlier version is on disk.
    #[must_use]
    pub fn row(&self) -> Option<RuntimeArtefactItem> {
        if self.removable.is_empty() && self.kept == 0 {
            return None;
        }
        let note = match self.kept {
            0 => None,
            1 => Some("1 is kept because it is open or may hold your changes.".to_string()),
            n => Some(format!(
                "{n} are kept because they are open or may hold your changes."
            )),
        };
        Some(RuntimeArtefactItem {
            id: "earlier_examples".to_string(),
            name: ROW_NAME.to_string(),
            bytes: self.bytes(),
            path: Some(examples_root()),
            clearable: true,
            clear_category: Some(CLEAR_CATEGORY.to_string()),
            note,
        })
    }
}

fn examples_root() -> PathBuf {
    starts::datasets_dir().join(starts::PROTOCOLS_DIR)
}

/// Add the earlier examples' row to `summary` and its totals. `open` is the
/// folder of the Protocol the window shows.
pub fn add_row(summary: &mut StorageSummary, open: Option<&Path>) {
    if let Some(row) = find(&examples_root(), open).row() {
        summary.total_bytes = summary.total_bytes.saturating_add(row.bytes);
        summary.runtime_artefacts.bytes = summary.runtime_artefacts.bytes.saturating_add(row.bytes);
        summary.runtime_artefacts.items.push(row);
    }
}

/// Remove each earlier version that is unchanged and not `open`, with the
/// working database its runs made, judging each folder afresh.
///
/// # Errors
///
/// The first folder that could not be removed, after trying the rest.
pub fn clear(open: Option<&Path>) -> Result<(), String> {
    clear_under(&examples_root(), open)
}

fn clear_under(root: &Path, open: Option<&Path>) -> Result<(), String> {
    let mut failed = None;
    for (dir, _) in find(root, open).removable {
        if let Err(e) = remove(&dir) {
            failed.get_or_insert(format!("{}: {e}", dir.display()));
        }
    }
    failed.map_or(Ok(()), Err)
}

fn remove(dir: &Path) -> std::io::Result<()> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(REMOVING_SUFFIX) {
        return std::fs::remove_dir_all(dir);
    }
    // Its database is found by the folder's path, so before the rename.
    let database = database_dir(dir);
    let aside = dir.with_file_name(format!("{name}{REMOVING_SUFFIX}"));
    if aside.exists() {
        std::fs::remove_dir_all(&aside)?;
    }
    std::fs::rename(dir, &aside)?;
    let database = database.map_or(Ok(()), std::fs::remove_dir_all);
    std::fs::remove_dir_all(&aside)?;
    database
}

/// The folder arc keeps `dir`'s working database in, when arc's own marker
/// there says it is `dir`'s.
fn database_dir(dir: &Path) -> Option<PathBuf> {
    let db = arc::spec::protocol_db_path(dir).ok()?;
    let holder = db.parent()?;
    let marked = std::fs::read_to_string(holder.join(DB_MARKER)).ok()?;
    let marked = Path::new(marked.trim_end_matches('\n'))
        .canonicalize()
        .ok()?;
    (marked == dir.canonicalize().ok()?).then(|| holder.to_path_buf())
}

/// The earlier versions under `root`, which holds `v{revision}/{id}`.
///
/// Earlier than the newest revision this build knows, so a folder a newer
/// build wrote is not counted.
fn find(root: &Path, open: Option<&Path>) -> EarlierExamples {
    let open = open.and_then(|dir| dir.canonicalize().ok());
    let mut found = EarlierExamples::default();
    for (id, revision, hash) in SHIPPED_FOLDER_HASHES {
        let superseded = SHIPPED_FOLDER_HASHES
            .iter()
            .any(|(other, newer, _)| other == id && newer > revision);
        if !superseded {
            continue;
        }
        let dir = root.join(format!("v{revision}")).join(id);
        let half_removed = dir.with_file_name(format!("{id}{REMOVING_SUFFIX}"));
        if is_real_dir(&half_removed) {
            let bytes = files_under(&half_removed).map_or(0, |files| size_of(&files));
            found.removable.push((half_removed, bytes));
        }
        if !is_real_dir(&dir) {
            continue;
        }
        let is_open = open.is_some() && dir.canonicalize().ok() == open;
        match files_under(&dir) {
            Some(files) if !is_open && is_unchanged(&dir, &files, hash) => {
                found.removable.push((dir, size_of(&files)));
            }
            _ => found.kept += 1,
        }
    }
    found
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// A file in a folder: its path relative to the folder with `/` between
/// parts, its size and when it was last written.
struct Held {
    path: String,
    bytes: u64,
    modified: SystemTime,
}

fn size_of(files: &[Held]) -> u64 {
    files.iter().map(|f| f.bytes).sum()
}

/// Every file under `dir`, or `None` when one cannot be read or is not a
/// plain file, such as a link the analyst made.
fn files_under(dir: &Path) -> Option<Vec<Held>> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, prefix)) = stack.pop() {
        for entry in std::fs::read_dir(&at).ok()? {
            let entry = entry.ok()?;
            let path = format!("{prefix}{}", entry.file_name().to_str()?);
            let meta = entry.metadata().ok()?;
            if meta.is_dir() {
                stack.push((entry.path(), format!("{path}/")));
            } else if meta.is_file() {
                out.push(Held {
                    path,
                    bytes: meta.len(),
                    modified: meta.modified().ok()?,
                });
            } else {
                return None;
            }
        }
    }
    Some(out)
}

/// Whether the folder at `dir`, holding `files`, is as it shipped (`hash`)
/// plus what its run made.
fn is_unchanged(dir: &Path, files: &[Held], hash: &str) -> bool {
    let Ok(manifest) = std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)) else {
        return false;
    };
    let made = files_steps_make(&manifest);
    let mut shipped = Vec::new();
    let mut from_steps = Vec::new();
    for file in files {
        if is_bookkeeping(&file.path) {
            continue;
        }
        let fetched = file.path.strip_suffix(".arcmeta").unwrap_or(&file.path);
        if !made.iter().any(|m| m == fetched) {
            shipped.push(file);
        } else if fetched == file.path {
            from_steps.push(file);
        }
    }
    let mut contents = Vec::new();
    for file in shipped {
        let Ok(bytes) = std::fs::read(dir.join(&file.path)) else {
            return false;
        };
        contents.push((file.path.as_str(), bytes));
    }
    if folder_hash(&contents) != hash {
        return false;
    }
    // The hash covers the manifest, so `made` is the shipped steps' own list.
    let first_run = first_success(dir);
    from_steps.iter().all(|file| {
        first_run.is_some_and(|at| file.modified <= at) || matches_fetch_note(dir, &file.path)
    })
}

/// Whether `path` is a record a run, Brightfield or Finder keeps in the
/// folder, which holds none of the analyst's work.
fn is_bookkeeping(path: &str) -> bool {
    path.starts_with("build/.arcform/")
        || path == crate::run::PREVIEWS_FILE
        || path.rsplit('/').next() == Some(".DS_Store")
}

/// The files the fetch and unpack steps of `manifest` write.
fn files_steps_make(manifest: &str) -> Vec<String> {
    let mut made: Vec<String> = starts::fetch_steps(manifest)
        .into_iter()
        .filter_map(|step| step.out)
        .collect();
    let parsed: serde_yaml::Value = serde_yaml::from_str(manifest).unwrap_or_default();
    let steps = parsed.get("steps").and_then(serde_yaml::Value::as_sequence);
    for step in steps.into_iter().flatten() {
        let op = step.get("op").and_then(serde_yaml::Value::as_str);
        if op.and_then(|op| op.split('@').next()) != Some("archive_extract") {
            continue;
        }
        let Some(with) = step.get("with") else {
            continue;
        };
        let dest = with.get("dest").and_then(serde_yaml::Value::as_str);
        let members = with.get("members").and_then(serde_yaml::Value::as_sequence);
        if let (Some(dest), Some(members)) = (dest, members) {
            made.extend(
                members
                    .iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .map(|member| format!("{dest}/{member}")),
            );
        }
    }
    made
}

/// When the first successful run of the Protocol in `dir` was recorded.
fn first_success(dir: &Path) -> Option<SystemTime> {
    crate::run::record_paths_newest_first(dir)
        .into_iter()
        .rev()
        .find(|path| {
            brightfield_protocol::load_contract(path).is_ok_and(|view| {
                view.run.outcome == brightfield_protocol::contract::Outcome::Success
            })
        })
        .and_then(|path| std::fs::metadata(path).ok()?.modified().ok())
}

/// Whether the fetched file at `path` matches the SHA-256 arc noted in the
/// `.arcmeta` file beside it.
fn matches_fetch_note(dir: &Path, path: &str) -> bool {
    let note = std::fs::read_to_string(dir.join(format!("{path}.arcmeta"))).unwrap_or_default();
    let Some(noted) = note.lines().find_map(|line| line.strip_prefix("sha256: ")) else {
        return false;
    };
    let mut hasher = Sha256::new();
    std::fs::File::open(dir.join(path))
        .and_then(|mut file| std::io::copy(&mut file, &mut hasher))
        .is_ok_and(|_| format!("{:x}", hasher.finalize()) == noted.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const MANIFEST: &str = "name: sample\nsteps:\n  - name: fetch\n    op: http_fetch@1\n    \
        with: { url: 'https://example.invalid/a.zip', out: data/a.zip }\n  - name: unpack\n    \
        op: archive_extract@1\n    with: { archive: data/a.zip, dest: data, members: [a.csv] }\n";

    fn write(path: &Path, text: &str, at: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(at).unwrap();
    }

    fn record(dir: &Path, name: &str, outcome: &str, at: SystemTime) {
        let text = format!(
            r#"{{"contract_version":"b5/1","run":{{"run_id":"{name}","outcome":"{outcome}","protocol":{{"name":"sample"}}}}}}"#
        );
        let path = dir.join(format!("build/.arcform/runs/{name}.json"));
        write(&path, &text, at);
        brightfield_protocol::load_contract(&path).expect("a record the reader accepts");
    }

    fn sha(text: &str) -> String {
        format!("{:x}", Sha256::digest(text))
    }

    /// A folder that fetched and unpacked its data at `start + 10` and
    /// recorded a successful run at `start + 20`.
    fn ran(start: SystemTime) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let at = |secs| start + Duration::from_secs(secs);
        write(&dir.path().join("arcform.yaml"), MANIFEST, at(0));
        write(&dir.path().join("data/a.zip"), "zip", at(10));
        let note = format!("url: x\nsha256: {}\n", sha("zip"));
        write(&dir.path().join("data/a.zip.arcmeta"), &note, at(10));
        write(&dir.path().join("data/a.csv"), "1,2", at(10));
        record(dir.path(), "first", "success", at(20));
        dir
    }

    fn unchanged(dir: &Path) -> bool {
        let hash = folder_hash(&[("arcform.yaml", MANIFEST)]);
        files_under(dir).is_some_and(|files| is_unchanged(dir, &files, &hash))
    }

    #[test]
    fn a_folder_its_run_filled_is_unchanged() {
        let dir = ran(SystemTime::UNIX_EPOCH);
        assert!(unchanged(dir.path()));
        // What Finder and Brightfield keep there is nobody's work.
        std::fs::write(dir.path().join(".DS_Store"), "x").unwrap();
        std::fs::write(dir.path().join(crate::run::PREVIEWS_FILE), "x").unwrap();
        assert!(unchanged(dir.path()));
        std::fs::write(dir.path().join("notes.md"), "x").unwrap();
        assert!(!unchanged(dir.path()));
    }

    /// An unpacked file has no hash to check, so a later run must not make an
    /// edit to it look like the run's own work.
    #[test]
    fn an_edited_unpacked_file_is_a_change_even_after_another_run() {
        let start = SystemTime::UNIX_EPOCH;
        let dir = ran(start);
        let edited = start + Duration::from_secs(30);
        write(&dir.path().join("data/a.csv"), "mine", edited);
        assert!(!unchanged(dir.path()));
        record(
            dir.path(),
            "second",
            "success",
            start + Duration::from_secs(40),
        );
        assert!(!unchanged(dir.path()));
    }

    #[test]
    fn a_fetched_file_newer_than_the_run_is_judged_by_its_hash() {
        let start = SystemTime::UNIX_EPOCH;
        let dir = ran(start);
        let later = start + Duration::from_secs(30);
        write(&dir.path().join("data/a.zip"), "zip", later);
        assert!(unchanged(dir.path()), "fetched again, the same bytes");
        write(&dir.path().join("data/a.zip"), "mine", later);
        assert!(!unchanged(dir.path()));
    }

    #[test]
    fn a_failed_run_does_not_date_the_files() {
        let start = SystemTime::UNIX_EPOCH;
        let dir = ran(start);
        let runs = dir.path().join("build/.arcform/runs");
        std::fs::remove_file(runs.join("first.json")).unwrap();
        record(
            dir.path(),
            "failed",
            "error",
            start + Duration::from_secs(20),
        );
        assert!(!unchanged(dir.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_is_a_change() {
        let dir = ran(SystemTime::UNIX_EPOCH);
        std::os::unix::fs::symlink("/", dir.path().join("link")).unwrap();
        assert!(!unchanged(dir.path()));
    }

    /// A removal that stopped after its rename is finished by the next.
    #[test]
    fn a_half_removed_folder_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let id = starts::PALMER_PENGUINS;
        let left = root.path().join(format!("v1/{id}{REMOVING_SUFFIX}"));
        write(&left.join("data/a.csv"), "1,2", SystemTime::UNIX_EPOCH);
        clear_under(root.path(), None).unwrap();
        assert!(!left.exists());
    }

    #[test]
    fn a_folder_of_the_current_revision_is_never_counted() {
        let root = tempfile::tempdir().unwrap();
        for start in starts::STARTS {
            let Some(protocol) = &start.protocol else {
                continue;
            };
            let dir = root.path().join(format!("v{}", protocol.revision));
            write(
                &dir.join(protocol.dir_name).join("arcform.yaml"),
                "x",
                SystemTime::UNIX_EPOCH,
            );
        }
        assert_eq!(find(root.path(), None).row(), None);
    }
}
