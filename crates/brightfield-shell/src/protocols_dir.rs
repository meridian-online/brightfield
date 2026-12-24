//! The folder new Protocols are made in, and how a new one is named.
//!
//! An open makes a Protocol, so they accumulate somewhere the analyst can see and reach with
//! the Finder: `~/Documents/Protocols`, or the folder chosen in Preferences, or the folder
//! `BRIGHTFIELD_PROTOCOLS_DIR` names. Tests point the variable, or the setting, at a temporary
//! folder so none of them writes under the home directory.
//!
//! The setting is kept in its own small file in the config directory, beside the layout file,
//! rather than in the layout: the layout is read once at launch and written by the window, while
//! the Protocols folder is read wherever a Protocol is made. A build that predates the setting
//! never reads the file, and a rewrite of one field keeps every other, so a later build's fields
//! survive an earlier build's change of folder.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value};

use crate::rename::FolderOps;

/// The environment variable that relocates the Protocols folder, for tests and portable installs.
pub const PROTOCOLS_DIR_VAR: &str = "BRIGHTFIELD_PROTOCOLS_DIR";

/// Why a Protocol's folder could not be claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// The system refused the write in this folder, which on macOS means Brightfield has not been
    /// given access to it.
    Refused(PathBuf),
    /// A failure other than a refusal, in the file system's words.
    Io(String),
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(parent) => write!(
                f,
                "Brightfield cannot create a Protocol in {}. {}, then open the file again.",
                parent.display(),
                how_to_allow(cfg!(target_os = "macos"))
            ),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ClaimError {}

/// What to do about a folder the system would not let Brightfield write in, as the opening of a
/// sentence that goes on to say what to try again: the privacy setting a Mac refuses a write by
/// (`on_macos`), and the folder's permissions on a system that has no such setting
/// (`a_refused_folder_names_system_settings_only_on_a_mac`).
#[must_use]
pub const fn how_to_allow(on_macos: bool) -> &'static str {
    if on_macos {
        "Allow Brightfield to use it in System Settings > Privacy & Security > Files and Folders"
    } else {
        "Check the folder's permissions"
    }
}

/// The file in the config directory that keeps the Preferences.
pub const PREFERENCES_FILE: &str = "preferences.json";

/// The field of the Preferences file that holds the Protocols folder the analyst chose.
const PROTOCOLS_DIR_FIELD: &str = "protocols_dir";

/// The file an unreadable Preferences file is set aside as, once a folder is chosen again.
pub const UNREADABLE_SUFFIX: &str = "unreadable";

/// How the Preferences file was found when it was read: its path, the moment and size it had
/// then, and the setting it held, or why it could not be read.
type Held = (
    PathBuf,
    Option<(std::time::SystemTime, u64)>,
    Result<Option<PathBuf>, String>,
);

/// The setting as last read or written, so the door, which asks for the folder on each frame it
/// draws, does not read the file each time. A file changed since it was read is read again.
static SETTING: Mutex<Option<Held>> = Mutex::new(None);

/// Where the Preferences file is: in the config directory the layout file is in, which
/// `BRIGHTFIELD_CONFIG_DIR` moves. `None` on a machine with no config directory.
pub(crate) fn preferences_path() -> Option<PathBuf> {
    brightfield_workbench::persist::config_dir(
        std::env::var(crate::startup::CONFIG_DIR_VAR)
            .ok()
            .as_deref(),
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
    .map(|dir| dir.join(PREFERENCES_FILE))
}

/// The moment the file at `path` was last changed and its size; `None` for a missing file.
fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The Preferences file's fields, read as an object so that writing one field back keeps every
/// other, including any a later build wrote. A missing file holds none.
///
/// # Errors
///
/// Why a file that is there could not be read, or is not a JSON object.
pub(crate) fn read_preferences(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e.to_string()),
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(fields)) => Ok(fields),
        Ok(_) => Err("it does not hold a set of named settings".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// The Protocols folder Preferences holds, `Ok(None)` when none has been chosen, or why the file
/// that should hold it could not be read.
fn read_setting() -> Option<Result<Option<PathBuf>, String>> {
    let path = preferences_path()?;
    let now = stamp(&path);
    let mut held = SETTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((from, when, setting)) = held.as_ref() {
        if *from == path && *when == now {
            return Some(setting.clone());
        }
    }
    let setting = read_preferences(&path).map(|fields| {
        fields
            .get(PROTOCOLS_DIR_FIELD)
            .and_then(Value::as_str)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
    });
    *held = Some((path, now, setting.clone()));
    Some(setting)
}

/// The Protocols folder Preferences holds, when one has been chosen and its file reads.
fn setting() -> Option<PathBuf> {
    read_setting().and_then(Result::ok).flatten()
}

/// What to say when the Preferences file is there but could not be read: new Protocols then go to
/// the default folder for now, which is not what the analyst chose. `None` when it reads, when
/// the file is missing, and while `BRIGHTFIELD_PROTOCOLS_DIR` decides the folder anyway.
#[must_use]
pub fn setting_problem() -> Option<String> {
    if std::env::var_os(PROTOCOLS_DIR_VAR).is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let why = read_setting()?.err()?;
    let path = preferences_path()?;
    Some(format!(
        "The Protocols folder setting in {} could not be read ({why}), so new Protocols go to {} \
         for now. Choose the folder again in Preferences to set it; the file is then kept beside \
         it as {}.{UNREADABLE_SUFFIX}.",
        path.display(),
        root().display(),
        PREFERENCES_FILE
    ))
}

/// Where new Protocols are made: `$BRIGHTFIELD_PROTOCOLS_DIR`, else the folder chosen in
/// Preferences, else `~/Documents/Protocols`.
///
/// In the managed edition, prefer [`granted_root`], which answers `None` until the analyst has
/// granted a folder; this answers the default then, which under App Sandbox is
/// inside the app's container, so that a caller written for the full edition still has a folder.
#[must_use]
pub fn root() -> PathBuf {
    granted_root().unwrap_or_else(default_root)
}

/// The Protocols folder new Protocols are made in, when this edition may use one.
///
/// `$BRIGHTFIELD_PROTOCOLS_DIR` wins in every edition. Otherwise the full edition always has one:
/// the folder chosen in Preferences, else `~/Documents/Protocols`. The managed edition has one
/// once the analyst has chosen it and the grant store covers it ([`PROPOSED_NAME`]); until then
/// cold launch asks for nothing, opened raw data files stage inside [`staging_root`], and first
/// Save or New Protocol asks for the folder
/// (`cancelling_leaves_the_door_open_and_asks_again_on_new_protocol`,
/// `opening_raw_data_stages_in_container_and_defers_folder_grant_until_save`).
#[must_use]
pub fn granted_root() -> Option<PathBuf> {
    // A grant that did not open at launch, its drive since plugged back in, is tried again here.
    granted_with(|dir| crate::grants::store().covering(dir).is_some())
}

/// [`root`] for a caller that asks on each frame it draws, such as the door's tree: it does not
/// try again a grant that did not open, so a folder on a drive that is not plugged in is not
/// resolved again as each frame is drawn. [`granted_root`], asked by whatever acts on the folder,
/// tries it again.
#[must_use]
pub fn root_now() -> PathBuf {
    granted_with(|dir| crate::grants::store().covers_now(dir)).unwrap_or_else(default_root)
}

/// The Protocols folder the Preferences sheet shows, which it asks on each frame it draws: the
/// folder [`root_now`] answers once this edition may use one, else the folder Preferences holds
/// though it is out of reach this launch, else `None`: the managed edition before the analyst
/// chooses a folder (`opening_raw_data_stages_in_container_and_defers_folder_grant_until_save`). Like [`root_now`], it does not try again a grant that did not open.
#[must_use]
pub fn shown_now() -> Option<PathBuf> {
    granted_with(|dir| crate::grants::store().covers_now(dir)).or_else(chosen)
}

/// [`granted_root`], with `covered` saying whether the grant store covers the chosen folder.
fn granted_with(covered: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    use crate::edition::{self, Capability};
    if let Some(dir) = std::env::var_os(PROTOCOLS_DIR_VAR).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let chosen = setting();
    if edition::current().allows(Capability::UngrantedPaths) {
        return Some(chosen.unwrap_or_else(default_root));
    }
    chosen.filter(|dir| covered(dir))
}

/// The Protocols folder Preferences holds, whether or not this edition may reach it now: `None`
/// until one is chosen. `$BRIGHTFIELD_PROTOCOLS_DIR` is not consulted.
#[must_use]
pub fn chosen() -> Option<PathBuf> {
    setting()
}

/// **The Protocols folder chosen before but out of reach now**, in the managed edition: one
/// Preferences holds that the grant store does not cover this launch, because its drive is not
/// plugged in or its grant no longer resolves. It is the analyst's folder, so it is asked for
/// again as it is, not replaced by the first launch's proposal
/// (`a_chosen_folder_out_of_reach_is_asked_for_again_not_replaced`). `None` in the full edition,
/// while `$BRIGHTFIELD_PROTOCOLS_DIR` sets the folder, when the folder is reachable, and before
/// one is chosen.
#[must_use]
pub fn out_of_reach() -> Option<PathBuf> {
    if std::env::var_os(PROTOCOLS_DIR_VAR).is_some_and(|v| !v.is_empty())
        || crate::edition::current().allows(crate::edition::Capability::UngrantedPaths)
    {
        return None;
    }
    setting().filter(|dir| crate::grants::store().covering(dir).is_none())
}

/// `~/Documents/Protocols`, the full edition's Protocols folder until another is chosen.
fn default_root() -> PathBuf {
    // A launch from the Mac's desktop always has a home directory.
    std::env::home_dir()
        .unwrap_or_default()
        .join("Documents")
        .join("Protocols")
}

/// The folder inside the app's own data container where the managed edition stages Protocols made
/// from opened or dropped raw data files until the explorer first saves or creates a persistent
/// Protocol. Under App Sandbox this sits inside the app's container and needs no folder grant.
#[must_use]
pub fn staging_root() -> PathBuf {
    crate::startup::config_dir()
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("brightfield-staged-{}", std::process::id()))
        })
        .join("staged-protocols")
}

/// Where a newly opened raw data file's Protocol is created: the granted Protocols folder when one
/// is available (the full edition's folder, or the managed edition's once chosen), or
/// [`staging_root`] in the managed edition before the explorer grants a Protocols folder.
#[must_use]
pub fn new_protocol_parent() -> PathBuf {
    granted_root().unwrap_or_else(staging_root)
}

/// Resolve `path`'s nearest existing ancestor through symbolic links while keeping any trailing
/// segments, so `/var/...` and `/private/var/...` compare equal even before the folder exists.
fn resolve_for_prefix(path: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return tail.iter().rev().fold(real, |p, c| p.join(c));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                at = parent;
            }
            _ => return std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
        }
    }
}

/// Whether `dir` sits inside [`staging_root`], meaning it is a container-staged Protocol waiting
/// for its first Save to move into a persistent Protocols folder.
#[must_use]
pub fn is_staged(dir: &Path) -> bool {
    let root = resolve_for_prefix(&staging_root());
    let path = resolve_for_prefix(dir);
    path.starts_with(&root) && path != root
}

/// The name the first launch's panel proposes for the Protocols folder.
pub const PROPOSED_NAME: &str = "Protocols";

/// The folder the first launch's panel opens on: the analyst's own Documents folder.
///
/// Under App Sandbox the Documents folder of the home directory the app is given is not the
/// analyst's own, so it is the one in [`home`].
#[must_use]
pub fn documents() -> PathBuf {
    home().join("Documents")
}

/// The analyst's own home folder, which is what `~` means in a path they type or read. Under App
/// Sandbox the home directory the app is given is its container,
/// `~/Library/Containers/<bundle id>/Data`, so this is the home directory the container sits in
/// ([`home_outside_container`]). Empty when there is no home directory.
#[must_use]
pub fn home() -> PathBuf {
    home_outside_container(&std::env::home_dir().unwrap_or_default())
}

/// The home directory `home` is, or the one its App Sandbox container sits in when `home` is a
/// container's `Data` folder (`<home>/Library/Containers/<bundle id>/Data`).
#[must_use]
pub fn home_outside_container(home: &Path) -> PathBuf {
    let parts: Vec<_> = home.components().collect();
    let n = parts.len();
    let in_container = n >= 4
        && parts[n - 1].as_os_str() == "Data"
        && parts[n - 3].as_os_str() == "Containers"
        && parts[n - 4].as_os_str() == "Library";
    if in_container {
        parts[..n - 4].iter().collect()
    } else {
        home.to_path_buf()
    }
}

/// The folders of an App Sandbox container's `Data` that macOS makes as links to the analyst's own.
const LINKED_IN_CONTAINER: [&str; 6] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Movies",
    "Music",
    "Pictures",
];

/// `path` as the analyst knows it: a path through one of a container's links to the analyst's own
/// folders (`<home>/Library/Containers/<bundle id>/Data/Downloads/x.csv`) is the path in that
/// folder (`<home>/Downloads/x.csv`), and any other is `path` itself. Case is ignored in the
/// folder names, as arc records an asset's path in lower case.
#[must_use]
pub fn outside_container(path: &Path) -> PathBuf {
    let parts: Vec<_> = path.components().collect();
    let named = |at: usize, name: &str| {
        parts
            .get(at)
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(name))
    };
    let container = (0..parts.len()).find(|&at| {
        named(at, "Library")
            && named(at + 1, "Containers")
            && named(at + 3, "Data")
            && LINKED_IN_CONTAINER.iter().any(|f| named(at + 4, f))
    });
    match container {
        Some(at) => parts[..at].iter().chain(&parts[at + 4..]).collect(),
        None => path.to_path_buf(),
    }
}

/// `path` as a row shows it: out of a container's links ([`outside_container`]), and from `~`
/// where it is in the home folder `home`, whose case is ignored.
#[must_use]
pub fn shown_from_home(path: &Path, home: &Path) -> String {
    let path = outside_container(path);
    let mut rest = path.components();
    let in_home = !home.as_os_str().is_empty()
        && home.components().all(|h| {
            rest.next()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(h.as_os_str()))
        });
    let below = rest.as_path();
    if !in_home {
        path.display().to_string()
    } else if below.as_os_str().is_empty() {
        "~".to_string()
    } else {
        format!("~/{}", below.display())
    }
}

/// **Make `dir` the Protocols folder the first launch asked for**: make the folder if the panel
/// named a new one, grant it, and keep it in Preferences ([`set_root_saying`]). The managed
/// edition's [`granted_root`] answers it from then on, this launch and the next.
///
/// # Errors
///
/// A sentence saying why, as [`set_root_saying`] gives one, or the grant store's reason; the
/// setting is then left as it was.
pub fn adopt(dir: &Path) -> Result<Option<String>, String> {
    std::fs::create_dir_all(dir).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!(
                "Brightfield cannot create {} as the Protocols folder: {} blocked access. Choose \
                 a different folder.",
                dir.display(),
                crate::refusal::SYSTEM
            )
        } else {
            format!("{}: {e}", dir.display())
        }
    })?;
    let use_grants = !crate::edition::current().allows(crate::edition::Capability::UngrantedPaths);
    if use_grants {
        crate::grants::store().grant(dir).map_err(|e| {
            format!(
                "Brightfield could not keep access to {}: {e}",
                dir.display()
            )
        })?;
    }
    set_root_saying(dir)
}

/// Make `dir` the Protocols folder in Preferences, after checking Brightfield may write in it:
/// the folder is made if it is missing, and a folder is made and removed in it. A folder inside
/// the Protocols folder now is refused, since moving the Protocols across would move them into
/// themselves. A folder holding it is accepted, so a subfolder set by mistake can be put right:
/// the Protocols are inside the new folder already ([`count_to_move`]). Choosing the folder it is
/// already is accepted and changes nothing.
///
/// `BRIGHTFIELD_PROTOCOLS_DIR` still wins over the setting while it is set.
///
/// # Errors
///
/// A sentence saying why, and the setting is left as it was: a refused folder names System
/// Settings → Privacy & Security → Files and Folders, as making a Protocol does.
pub fn set_root(dir: &Path) -> Result<(), String> {
    set_root_saying(dir).map(|_| ())
}

/// [`set_root`], answering what else it did that the analyst should be told: a Preferences file
/// that could not be read is not written over, but set aside beside it as
/// `preferences.json.unreadable` before the new one is written, and the sentence says so.
///
/// # Errors
///
/// As [`set_root`], and a file that could not be read and could not be set aside either, which is
/// then left as it is.
pub fn set_root_saying(dir: &Path) -> Result<Option<String>, String> {
    let dir = std::path::absolute(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // The folder Protocols are kept in now: in the managed edition, the one chosen before even
    // when it is out of reach, and none before one is chosen, rather than the default it never
    // used.
    let old = granted_root().or_else(chosen);
    let refused = || {
        format!(
            "Brightfield cannot use {} as the Protocols folder. {}, then choose it again.",
            dir.display(),
            how_to_allow(cfg!(target_os = "macos"))
        )
    };
    let check = |e: &std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            refused()
        } else {
            format!("{}: {e}", dir.display())
        }
    };
    std::fs::create_dir_all(&dir).map_err(|e| check(&e))?;
    let canonical = dir.canonicalize().map_err(|e| check(&e))?;
    if let Some((old, Ok(was))) = old.as_ref().map(|o| (o, o.canonicalize())) {
        if was != canonical && canonical.starts_with(&was) {
            return Err(format!(
                "{} is inside the Protocols folder now, {}, so its Protocols cannot move \
                 there. Choose a folder outside it.",
                dir.display(),
                old.display()
            ));
        }
    }
    // A folder the system lets Brightfield list may still refuse a write, so one is tried.
    let probe = dir.join(format!(".brightfield-check-{}", std::process::id()));
    std::fs::create_dir(&probe).map_err(|e| check(&e))?;
    let _ = std::fs::remove_dir(&probe);

    let path = preferences_path()
        .ok_or_else(|| "This Mac has no folder to keep Preferences in.".to_string())?;
    let mut said = None;
    let mut preferences = match read_preferences(&path) {
        Ok(fields) => fields,
        Err(why) => {
            let aside = set_aside(&path).map_err(|e| {
                format!(
                    "{} could not be read ({why}) and could not be set aside ({e}), so it was \
                     left as it is and the Protocols folder was not changed.",
                    path.display()
                )
            })?;
            said = Some(format!(
                "The Preferences file that could not be read was kept as {}.",
                aside.display()
            ));
            Map::new()
        }
    };
    preferences.insert(
        PROTOCOLS_DIR_FIELD.to_string(),
        Value::String(dir.to_string_lossy().into_owned()),
    );
    write_preferences(&path, preferences)?;
    let now = stamp(&path);
    *SETTING.lock().unwrap_or_else(PoisonError::into_inner) = Some((path, now, Ok(Some(dir))));
    Ok(said)
}

/// Write `fields` as the Preferences file at `path`, making its folder if it is missing. The file
/// is written beside and renamed over, so a failed write leaves the old settings whole.
///
/// # Errors
///
/// The file system's failure, naming the file it was writing.
pub(crate) fn write_preferences(path: &Path, fields: Map<String, Value>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&Value::Object(fields)).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let partial = path.with_extension("json.partial");
    std::fs::write(&partial, text).map_err(|e| format!("{}: {e}", partial.display()))?;
    std::fs::rename(&partial, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Why a Protocol was left in the old Protocols folder rather than moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// It is open with unsaved edits, and the analyst chose to keep editing.
    Draft,
    /// A run is writing into its folder.
    Running,
}

/// Move the unreadable Preferences file at `path` aside, to `preferences.json.unreadable`, or
/// `-2`, `-3` and so on after it when that name is taken, never replacing a file kept aside
/// before. Answers the name used.
///
/// The claim is a hard link, which fails when the name is taken, so two set-asides cannot take one
/// name; the original is removed once linked. A file system without hard links is checked for the
/// name and then renamed.
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    for n in 1u32.. {
        let suffix = if n == 1 {
            UNREADABLE_SUFFIX.to_string()
        } else {
            format!("{UNREADABLE_SUFFIX}-{n}")
        };
        let aside = path.with_extension(format!("json.{suffix}"));
        match std::fs::hard_link(path, &aside) {
            Ok(()) => {
                std::fs::remove_file(path)?;
                return Ok(aside);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) if !aside.exists() => {
                std::fs::rename(path, &aside)?;
                return Ok(aside);
            }
            Err(_) => {}
        }
    }
    unreachable!("an unbounded range")
}

/// Whether `a` and `b` name one folder, as written or once both are resolved.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The Protocols a move into a new Protocols folder leaves where they are: each folder in
/// `running`, which a run is writing into, and `drafted`, the open Protocol whose analyst kept
/// editing, unless it is one of those already. Each folder is listed once however its path is
/// written (`a_folder_running_and_drafted_is_left_once`).
#[must_use]
pub fn left_behind(running: &[PathBuf], drafted: Option<&Path>) -> Vec<(PathBuf, Left)> {
    let mut leave: Vec<(PathBuf, Left)> = Vec::new();
    for dir in running {
        if !leave.iter().any(|(kept, _)| same_folder(kept, dir)) {
            leave.push((dir.clone(), Left::Running));
        }
    }
    if let Some(open) = drafted {
        if !leave.iter().any(|(kept, _)| same_folder(kept, open)) {
            leave.push((open.to_path_buf(), Left::Draft));
        }
    }
    leave
}

/// What moving the old Protocols folder's Protocols into a new one did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveReport {
    /// Each Protocol moved, as the folder it was in and the folder it is in now, in the order
    /// they moved.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// The Protocol whose move failed, which stopped the rest, and why.
    pub failed: Option<(PathBuf, String)>,
    /// The Protocols left where they are, each with why: the open one with a draft whose analyst
    /// chose to keep editing, and any a run is writing into.
    pub left: Vec<(PathBuf, Left)>,
    /// What did not follow a Protocol that moved, each in a sentence, as [`crate::rename::Moved`]
    /// words it. The moves are done all the same.
    pub warnings: Vec<String>,
}

impl MoveReport {
    /// What the move did, in sentences for a banner: how many moved and which, which failed and
    /// why, and which was left open.
    #[must_use]
    pub fn said(&self) -> String {
        let name = |dir: &Path| {
            dir.file_name()
                .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into())
        };
        let names = |dirs: &[(PathBuf, PathBuf)]| {
            dirs.iter()
                .map(|(from, _)| name(from))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut said = Vec::new();
        match &self.failed {
            Some((dir, why)) => {
                let tried = self.moved.len() + 1;
                if self.moved.is_empty() {
                    said.push(format!(
                        "No Protocol moved: {} could not move. {why}",
                        name(dir)
                    ));
                } else {
                    said.push(format!(
                        "{} of {tried} tried moved ({}), then {} could not move, and the rest \
                         stayed. {why}",
                        self.moved.len(),
                        names(&self.moved),
                        name(dir)
                    ));
                }
            }
            None if self.moved.is_empty() => said.push("No Protocol moved.".to_string()),
            None => said.push(format!(
                "Moved {} Protocol{}: {}.",
                self.moved.len(),
                if self.moved.len() == 1 { "" } else { "s" },
                names(&self.moved)
            )),
        }
        for (dir, why) in &self.left {
            let place = dir
                .parent()
                .map_or_else(String::new, |p| p.display().to_string());
            said.push(match why {
                Left::Draft => format!(
                    "{} is open with unsaved edits, so it stayed in {place}.",
                    name(dir)
                ),
                Left::Running => format!(
                    "{} stayed in {place}: a run is writing into its folder. Move it with \
                     Location once the run finishes.",
                    name(dir)
                ),
            });
        }
        said.extend(self.warnings.iter().cloned());
        said.join(" ")
    }
}

/// Move each Protocol in the Protocols folder `from` into `to`, keeping the groups it is in, one
/// at a time and stopping at the first that fails. See [`move_all_with`].
#[must_use]
pub fn move_all(from: &Path, to: &Path) -> MoveReport {
    move_all_with(from, to, &[], &FolderOps::system())
}

/// [`move_all`], leaving each Protocol in `leave` where it is and naming it with its reason in
/// [`MoveReport::left`], with the folder operations `ops` so a test can make a move fail.
///
/// The Protocols are the ones the door's tree reads in `from` ([`crate::door_tree::read`]), in its
/// order. Each moves as the Location field moves one ([`crate::rename::relocate_with`]), into the
/// same group path under `to`, made if missing: it takes `-2` on a clash, its working database
/// and source paths follow, and its Recents row is the caller's to repoint from
/// [`MoveReport::moved`]. A group left empty in `from` stays, as the Finder's to tidy.
#[must_use]
pub fn move_all_with(
    from: &Path,
    to: &Path,
    leave: &[(PathBuf, Left)],
    ops: &FolderOps,
) -> MoveReport {
    let mut report = MoveReport::default();
    let mut protocols = Vec::new();
    protocols_in(&crate::door_tree::read(from), from, &mut protocols);
    let same = same_folder;
    for dir in protocols {
        if let Some((_, why)) = leave.iter().find(|(kept, _)| same(kept, &dir)) {
            report.left.push((dir, *why));
            continue;
        }
        let group = dir
            .parent()
            .and_then(|p| p.strip_prefix(from).ok())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let parent = to.join(group);
        let moved = std::fs::create_dir_all(&parent)
            .map_err(|e| classify(&e, &parent).to_string())
            .and_then(|()| crate::rename::relocate_with(&dir, &parent, ops));
        match moved {
            Ok(moved) => {
                report.warnings.extend(
                    moved
                        .warnings
                        .iter()
                        .map(|w| format!("{}: {w}.", moved.to.display())),
                );
                report.warnings.extend(moved.left_behind);
                report.moved.push((dir, moved.to));
            }
            Err(why) => {
                report.failed = Some((dir, why));
                break;
            }
        }
    }
    report
}

/// How many Protocols to offer to move when the Protocols folder changes from `from` to `to`: each
/// one the door's tree reads in `from`, or none when the two are one folder or when `to` holds
/// `from` and its tree lists them all where they are. That tree leaves some out when `from` is
/// itself a Protocol, say, since nothing inside one is looked at, and then they are all offered.
#[must_use]
pub fn count_to_move(from: &Path, to: &Path) -> usize {
    if same_folder(from, to) {
        return 0;
    }
    let mut held = Vec::new();
    protocols_in(&crate::door_tree::read(from), from, &mut held);
    if held.is_empty() {
        return 0;
    }
    if let (Ok(was), Ok(now)) = (from.canonicalize(), to.canonicalize()) {
        if was.starts_with(&now) {
            let mut listed = Vec::new();
            protocols_in(&crate::door_tree::read(&now), &now, &mut listed);
            let listed: std::collections::HashSet<PathBuf> = listed.into_iter().collect();
            let is_listed = |dir: &PathBuf| dir.canonicalize().is_ok_and(|d| listed.contains(&d));
            if held.iter().all(is_listed) {
                return 0;
            }
        }
    }
    held.len()
}

/// The Protocols' folders in `nodes`, read under `at`, groups first as the door draws them.
fn protocols_in(nodes: &[crate::door_tree::Node], at: &Path, into: &mut Vec<PathBuf>) {
    for node in nodes {
        match node {
            crate::door_tree::Node::Group { name, children } => {
                protocols_in(children, &at.join(name), into);
            }
            crate::door_tree::Node::Protocol { dir, .. } => into.push(dir.clone()),
        }
    }
}

/// Make `parent` if it is missing, then claim a new folder in it named `stem`, or `stem-2`,
/// `stem-3` and so on when that is taken. The first Protocol takes the bare name.
///
/// `create_dir` is the claim: it fails if the folder exists, so two claims at once cannot both
/// take a name. Returns the folder and its name.
///
/// # Errors
///
/// [`ClaimError::Refused`] when the system denies the write in `parent`; [`ClaimError::Io`] for
/// any other failure.
pub fn claim(parent: &Path, stem: &str) -> Result<(PathBuf, String), ClaimError> {
    std::fs::create_dir_all(parent).map_err(|e| classify(&e, parent))?;
    (1..)
        .find_map(|n| {
            let name = if n == 1 {
                stem.to_string()
            } else {
                format!("{stem}-{n}")
            };
            let dir = parent.join(&name);
            match std::fs::create_dir(&dir) {
                Ok(()) => Some(Ok((dir, name))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(classify(&e, parent))),
            }
        })
        .expect("an unbounded range")
}

fn classify(error: &std::io::Error, parent: &Path) -> ClaimError {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        ClaimError::Refused(parent.to_path_buf())
    } else {
        ClaimError::Io(format!("{}: {error}", parent.display()))
    }
}

/// Run `f` with `HOME` set to `home`, one caller at a time, and put `HOME` back after it.
#[cfg(test)]
pub(crate) fn with_home<T>(home: &Path, f: impl FnOnce() -> T) -> T {
    static HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    struct PutBack(Option<std::ffi::OsString>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            match &self.0 {
                Some(home) => std::env::set_var("HOME", home),
                None => std::env::remove_var("HOME"),
            }
        }
    }
    let _held = HOME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _put_back = PutBack(std::env::var_os("HOME"));
    std::env::set_var("HOME", home);
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_through_a_containers_link_is_the_analysts_own() {
        let data = "/Users/ana/Library/Containers/online.example.app/Data";
        let out = |p: &str| outside_container(Path::new(p));
        assert_eq!(
            out(&format!("{data}/Downloads/a/x.csv")),
            Path::new("/Users/ana/Downloads/a/x.csv")
        );
        for own in [
            format!("{data}/tmp/x.csv"),
            data.to_string(),
            "/Users/ana/Downloads/x.csv".to_string(),
        ] {
            assert_eq!(out(&own), Path::new(&own), "no link, so as it is");
        }
    }

    #[test]
    fn a_refused_folder_names_system_settings_only_on_a_mac() {
        assert!(how_to_allow(true).contains("System Settings > Privacy & Security"));
        let elsewhere = how_to_allow(false);
        assert!(!elsewhere.contains("System Settings"), "{elsewhere}");
        assert!(elsewhere.contains("permissions"), "{elsewhere}");
        let said = ClaimError::Refused(PathBuf::from("/data/protocols")).to_string();
        assert!(
            said.contains(how_to_allow(cfg!(target_os = "macos"))),
            "{said}"
        );
        assert!(said.ends_with(", then open the file again."), "{said}");
    }
}
