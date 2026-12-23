//! Brightfield's addition to libduckdb-sys: a store of finished bundled builds.
//!
//! The bundled build compiles DuckDB's C++ into a static library, and the
//! result depends only on the source, the files a feature set selects, and the
//! compiler and its flags. Every checkout of Brightfield has its own `target/`,
//! so without a store each one compiles the same library for itself, and one
//! checkout compiles it again whenever Cargo gives the build script's run a new
//! name.
//!
//! The store is a directory outside any checkout. An entry is named by the hash
//! of a [`Recipe`], the inputs that decide the compiled output, and holds the
//! finished libraries. `build_bundled_cc.rs` works the recipe out, links the
//! entry when there is one, and otherwise compiles as the published crate does
//! and stores the result.
//!
//! This file uses only `std` and `sha2` and reads no environment, so
//! Brightfield's `xtask` includes it by path and tests it without compiling
//! DuckDB.

use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

/// The variable that names the store's directory, or turns the store off.
pub const SETTING: &str = "BRIGHTFIELD_DUCKDB_BUILD_CACHE";
/// How long an entry no build has linked is kept.
pub const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The modification time every stored library is given. Cargo runs a build
/// script again when a file it was told to watch is newer than the script's
/// last start, and a build that waited for another to store the entry started
/// before the entry was written. An entry never changes once stored, so only
/// its absence has to be seen, and a time older than any build shows that.
pub fn stored_time() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800)
}

/// Variables a compiler reads for itself, which choose the headers or change
/// the output without appearing among its arguments.
pub const INHERITED: [&str; 10] = [
    "SDKROOT",
    "DEVELOPER_DIR",
    "MACOSX_DEPLOYMENT_TARGET",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "OBJC_INCLUDE_PATH",
    "OBJCPLUS_INCLUDE_PATH",
    "CCC_OVERRIDE_OPTIONS",
    "SOURCE_DATE_EPOCH",
];

/// Written last into an entry, so an entry without it is never linked.
const COMPLETE: &str = ".complete";
/// Rewritten each time a build links the entry; its age is the entry's.
const USED: &str = ".used";
/// The text that was hashed into the entry's name, for a person to read.
const RECIPE: &str = "recipe.txt";
/// The start of the name of a directory an entry is assembled in.
const STAGING: &str = ".staging-";
/// What the unpacked source's own path is replaced with in a recipe.
const SOURCE_WORD: &str = "<src>";

/// Where the store is, or `None` when this build does not use one.
///
/// `setting` is [`SETTING`]'s value: `off`, `0` or empty turns the store off,
/// and an absolute path names its directory. Unset, the store is under `home`,
/// but not when `ci` is set to anything, so a hosted runner neither reads nor
/// fills one unless a directory is named. A target that is not Unix has no
/// store.
pub fn store_root(
    setting: Option<&OsStr>,
    ci: Option<&OsStr>,
    home: Option<&OsStr>,
    unix: bool,
) -> Option<PathBuf> {
    if !unix {
        return None;
    }
    match setting {
        Some(value) if value.is_empty() || value == "off" || value == "0" => None,
        Some(value) => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
        None if ci.is_some_and(|value| !value.is_empty()) => None,
        None => home
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| home.join(".cache/meridian/brightfield/duckdb-bundled")),
    }
}

/// The inputs that decide a bundled build's output, as labelled parts in a
/// fixed order.
pub struct Recipe {
    hasher: Sha256,
    text: String,
}

impl Recipe {
    pub fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            text: String::new(),
        }
    }

    /// Add one part. The label and each length are hashed with the bytes, so
    /// two parts cannot run together into the bytes of one.
    pub fn push(&mut self, label: &str, bytes: &[u8]) {
        self.hasher.update((label.len() as u64).to_le_bytes());
        self.hasher.update(label.as_bytes());
        self.hasher.update((bytes.len() as u64).to_le_bytes());
        self.hasher.update(bytes);
        let shown = match std::str::from_utf8(bytes) {
            Ok(text) if bytes.len() <= 16 * 1024 => text.to_owned(),
            _ => format!(
                "sha256 {} of {} bytes",
                hex(&Sha256::digest(bytes)),
                bytes.len()
            ),
        };
        self.text.push_str(&format!("== {label}\n{shown}\n"));
    }

    /// The entry's name: the hash of every part added so far.
    pub fn key(&self) -> String {
        hex(&self.hasher.clone().finalize())
    }

    /// The parts as text, large or binary ones as their hash.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Add each of [`INHERITED`] to `recipe`, unset told apart from empty.
pub fn push_inherited(recipe: &mut Recipe, value_of: impl Fn(&str) -> Option<std::ffi::OsString>) {
    for name in INHERITED {
        match value_of(name) {
            Some(value) => recipe.push(&format!("{name} set"), value.as_encoded_bytes()),
            None => recipe.push(&format!("{name} unset"), b""),
        }
    }
}

/// The directories a compiler searches for headers, from what it prints for
/// `-E -v`: the lines between its two markers. `None` when the markers are not
/// there. The lines around them name the directory the compiler was run in,
/// which differs between checkouts, and so are left out.
pub fn include_search_list(verbose: &str) -> Option<String> {
    let (_, after) = verbose.split_once("#include <...> search starts here:")?;
    let (list, _) = after.split_once("End of search list.")?;
    Some(
        list.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `argument` with the unpacked source's absolute path replaced by a fixed
/// word, so two checkouts that unpack the same source in different places
/// make the same recipe.
pub fn relative_to_source(argument: &str, source_root: &Path) -> String {
    argument.replace(&*source_root.to_string_lossy(), SOURCE_WORD)
}

/// Take the lock one build holds while it looks an entry up and, on a miss,
/// compiles and stores it. A second build wanting the same entry waits here
/// and then finds it. The lock is released when the file is dropped or its
/// process ends.
pub fn lock(root: &Path, key: &str) -> io::Result<fs::File> {
    fs::create_dir_all(root)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path(root, key))?;
    file.lock()?;
    Ok(file)
}

fn is_whole(entry: &Path, libraries: &[&str]) -> bool {
    entry.join(COMPLETE).is_file() && libraries.iter().all(|name| entry.join(name).is_file())
}

/// The entry for `key`, when it is complete and holds each file named in
/// `libraries`. A hit marks the entry as used now.
pub fn lookup(root: &Path, key: &str, libraries: &[&str]) -> Option<PathBuf> {
    let entry = root.join(key);
    if !is_whole(&entry, libraries) {
        return None;
    }
    let _ = mark_used(&entry);
    Some(entry)
}

fn mark_used(entry: &Path) -> io::Result<()> {
    // Bytes that differ from the last write, since a write of nothing over an
    // empty file need not move its modification time.
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    fs::write(entry.join(USED), format!("{now}\n"))
}

/// Copy `libraries` into a new entry for `key` and return it. The entry is
/// assembled beside its final place and renamed into it, so a reader sees a
/// whole entry or none. If a whole entry is already there it is kept and this
/// copy discarded.
pub fn store(root: &Path, key: &str, recipe: &str, libraries: &[&Path]) -> io::Result<PathBuf> {
    let names = libraries
        .iter()
        .map(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .ok_or_else(|| io::Error::other(format!("{} has no file name", path.display())))
        })
        .collect::<io::Result<Vec<&str>>>()?;
    let entry = root.join(key);
    if is_whole(&entry, &names) {
        return Ok(entry);
    }

    fs::create_dir_all(root)?;
    let staging = Staging::new(root)?;
    for (path, name) in libraries.iter().zip(&names) {
        let copy = staging.0.join(name);
        fs::copy(path, &copy)?;
        fs::File::options()
            .write(true)
            .open(&copy)?
            .set_modified(stored_time())?;
    }
    fs::write(staging.0.join(RECIPE), recipe)?;
    mark_used(&staging.0)?;
    fs::write(staging.0.join(COMPLETE), b"")?;

    // A rename onto a directory with anything in it fails, so a whole entry
    // another build stored first is never written over or removed.
    for _ in 0..3 {
        if fs::rename(&staging.0, &entry).is_ok() || is_whole(&entry, &names) {
            return Ok(entry);
        }
        // What is there is not whole: an entry someone damaged, say with a
        // library removed. Move it aside, so that no reader finds it half
        // removed, and try again.
        let aside = Staging::new(root)?;
        fs::rename(&entry, aside.0.join("replaced"))?;
    }
    Err(io::Error::other(format!(
        "{} could not be replaced",
        entry.display()
    )))
}

/// Remove the entries other than `keep` that no build has linked for `max_age`,
/// and the staging directories that old, which a build that died left behind.
///
/// An entry is removed under its own lock, taken without waiting, and its age
/// read again once the lock is held, so an entry a build is looking up or has
/// just marked as used is left. Lock files stay: removing one another build
/// holds would let a third build lock a new file of the same name.
///
/// [`SETTING`] may name a directory that holds other things, so a folder the
/// store did not make is left as it is, with no lock file made for it.
pub fn prune(root: &Path, keep: &str, max_age: Duration, now: SystemTime) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if name == keep || !path.is_dir() {
            continue;
        }
        if is_staging_name(name) {
            if is_old(&path, max_age, now) {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        }
        if !is_entry(name, &path) {
            continue;
        }
        let used = path.join(USED);
        if !is_old(&used, max_age, now) {
            continue;
        }
        let Ok(lock) = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path(root, name))
        else {
            continue;
        };
        if lock.try_lock().is_ok() && is_old(&used, max_age, now) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Whether `path`, a folder called `name`, is an entry the store made: named
/// by a key, with at least one of the store's own files in it. The name alone
/// is not enough, since other caches name folders by a SHA-256 too. Any one of
/// the files will do, so an entry that lost some of them is still pruned.
fn is_entry(name: &str, path: &Path) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && [RECIPE, USED, COMPLETE]
            .iter()
            .any(|file| path.join(file).is_file())
}

/// Whether `name` is one [`Staging::new`] gives: a process id and a number.
fn is_staging_name(name: &str) -> bool {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_prefix(STAGING)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(process, id)| is_number(process) && is_number(id))
}

fn lock_path(root: &Path, key: &str) -> PathBuf {
    root.join(format!("{key}.lock"))
}

/// Whether `marker` was last modified more than `max_age` before `now`. An
/// entry with no marker is as old as its directory.
fn is_old(marker: &Path, max_age: Duration, now: SystemTime) -> bool {
    let modified = fs::metadata(marker)
        .or_else(|_| fs::metadata(marker.parent().unwrap_or(marker)))
        .and_then(|metadata| metadata.modified());
    modified.is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age > max_age))
}

/// A directory an entry is assembled in, removed when dropped unless it was
/// renamed into place.
struct Staging(PathBuf);

impl Staging {
    fn new(root: &Path) -> io::Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("{STAGING}{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
