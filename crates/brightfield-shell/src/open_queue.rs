//! The window's ways in, as one queue: what was asked to open, in the order it was asked.
//!
//! The front door's picker pushes a request here, and so does a folder, workbook, database,
//! Protocol manifest (`arcform.yaml`), or own-files Protocol named on the command line, through
//! [`crate::window::Boot::open_later`].
//! Later the Mac's own open events and the `brightfield://open` link push here too. The window
//! takes the requests at the start of its next frame, so a CSV and a folder of tables chosen at
//! the door open by one route. A lone flat file named on the command line does not come here: it
//! opens at once through [`crate::window::Boot::data_file`], which is the route the capture
//! harness and its baselines are drawn through.
//!
//! The queue is cheap to clone and safe to push from another thread, because the operating
//! system delivers its open events outside the frame, sometimes before the first one. Once the
//! window has drawn a frame, a push asks for another, so a request does not wait for input.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// One thing asked to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenRequest {
    /// A file or folder on this Mac: data to make a Protocol of, or a Protocol to open.
    Path(PathBuf),
    /// Several files or folders handed over by one gesture, such as files chosen together in
    /// Finder or dropped together on the door: one Protocol is made of them all.
    Paths(Vec<PathBuf>),
    /// A `brightfield://open` link.
    Link(String),
    /// A file or folder to add as a source to the Protocol open now.
    AddSource(PathBuf),
    /// Several files or folders handed over by one gesture, added together as sources to the
    /// Protocol open now.
    AddSources(Vec<PathBuf>),
    /// What the sources browser adds to the Protocol open now: these files and folders, with the
    /// joins the analyst accepted on a folder's canvas written into its model.
    AddJoined(Vec<PathBuf>, Vec<crate::own_files::AcceptedJoin>),
    /// Files explicitly chosen in the sources browser from a dropped or opened
    /// folder, added to the open Protocol with accepted joins and using
    /// `name_as` to name an Untitled Protocol when the chosen files come from
    /// that folder.
    AddFromFolder {
        paths: Vec<PathBuf>,
        joins: Vec<crate::own_files::AcceptedJoin>,
        name_as: Option<PathBuf>,
    },
    /// Files explicitly chosen in the sources browser from a dropped or opened
    /// folder, opened as a new Protocol with accepted joins and named after
    /// `name_as` when the chosen files come from that folder.
    MakeFromSources {
        paths: Vec<PathBuf>,
        joins: Vec<crate::own_files::AcceptedJoin>,
        name_as: Option<PathBuf>,
    },
    /// A table read from the clipboard, to write into the Protocol open now under this name and
    /// add as a source.
    AddPasted(Arc<crate::paste_table::PastedTable>, String),
}

/// Where a path goes when it is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// A Protocol directory, opened where it is.
    Existing(PathBuf),
    /// Data that a new Protocol is made of, in the Protocols folder.
    New(PathBuf),
    /// A zip of a Protocol directory.
    Archive(PathBuf),
}

/// The manifest that makes a folder a Protocol.
const MANIFEST: &str = "arcform.yaml";

/// Resolve `path` to an absolute path with `.` and `..` folded, following symlinks only when
/// `..` traverses a symlink (so an absolute path without `.` or `..` keeps its spelled name).
fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.as_os_str().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut folded = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if folded.is_symlink() {
                    if let Ok(target) = std::fs::canonicalize(&folded) {
                        folded = target;
                    }
                }
                folded.pop();
            }
            other => folded.push(other),
        }
    }
    folded
}

/// Where `path` goes: [`Route::Existing`] with the normalised Protocol directory when `path` or
/// its parent holds `arcform.yaml`, [`Route::Archive`] for a `.zip` whose single top-level folder
/// holds one, and [`Route::New`] otherwise.
///
/// The parent counts so that a data file an earlier Brightfield saved a Protocol beside, and the
/// manifest itself, open that Protocol rather than making another.
#[must_use]
pub fn route(path: &Path) -> Route {
    if path.is_dir() && path.join(MANIFEST).is_file() {
        return Route::Existing(normalize_path(path));
    }
    if !path.as_os_str().is_empty() {
        let normalized = normalize_path(path);
        if let Some(parent) = normalized.parent() {
            if parent.join(MANIFEST).is_file() {
                return Route::Existing(parent.to_path_buf());
            }
        }
    }
    if is_protocol_archive(path) {
        return Route::Archive(path.to_path_buf());
    }
    Route::New(path.to_path_buf())
}

/// Whether an open may go ahead under the grants the analyst has given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenOutcome {
    /// Everything the open reads is covered by a grant, or the edition reads ungranted paths:
    /// the open goes ahead.
    Opened,
    /// These folders are still to grant, in the order to ask for them. Nothing is opened until
    /// they are, so no Protocol is drawn half-read.
    NeedsGrant(Vec<PathBuf>),
}

/// **What opening `paths` needs granted first**, checked against `grants` before anything reads
/// them. Each path counts as [`route`] places it:
///
/// - a Protocol, by its folder, its `arcform.yaml` or a file in it, needs its folder, and then
///   the folders of the sources its record of sources names outside it
///   (`a_protocol_with_an_ungranted_source_folder_asks_for_it`). A lone `arcform.yaml` granted on
///   its own is not enough: its folder is asked for (`a_lone_manifest_asks_for_its_folder`). A
///   source that is not there is not asked for, since a grant cannot bring it back: the open goes
///   ahead and says the file is missing
///   (`a_source_whose_folder_is_gone_is_reported_missing_not_asked_for`). It needs the folder of
///   each Protocol one of its steps runs too, where that folder is there, since the open reads
///   that Protocol's steps (`a_protocol_whose_step_runs_one_in_an_ungranted_folder_asks_for_it`),
///   and of each Protocol those run in turn, as far as a grant lets them be read
///   (`a_protocol_run_through_another_asks_for_its_folder_too`);
/// - an archive needs the archive file, which a grant on that file alone covers;
/// - data needs itself: a data file the system granted on its own opens with that grant
///   (`a_lone_data_file_opens_with_its_own_grant`), and a folder needs a grant on it.
///
/// The sources are read from the Protocol's folder, so while the folder is ungranted only the
/// folder is asked for; once it is granted, the next check names any source folder still to ask.
/// [`OpenOutcome::Opened`] in an edition that reads ungranted paths, with nothing read
/// (`a_lone_manifest_asks_for_its_folder` checks that half in the full edition's build).
#[must_use]
pub fn admit(paths: &[PathBuf], grants: &crate::grants::Grants) -> OpenOutcome {
    use crate::edition::{self, Capability};
    // Nothing to check, and so nothing read, in an edition that reads ungranted paths.
    if edition::current().allows(Capability::UngrantedPaths) {
        return OpenOutcome::Opened;
    }
    let mut wanted: Vec<PathBuf> = Vec::new();
    for path in paths {
        match route(path) {
            Route::Existing(dir) => {
                if !grants.needs(std::slice::from_ref(&dir)).is_empty() {
                    wanted.push(dir);
                    continue;
                }
                for file in crate::own_files::source_files(&dir).unwrap_or_default() {
                    let file = if file.is_absolute() {
                        file
                    } else {
                        dir.join(file)
                    };
                    // A source that is gone is not asked for, since no grant brings it back: the
                    // open goes ahead and names the missing file.
                    if !crate::own_files::is_missing(&file) {
                        wanted.push(file);
                    }
                }
                // The folder of each Protocol a step of this one runs, and of each those run in
                // turn, which the open reads to say whether this edition runs their steps.
                wanted.extend(protocols_it_reaches(&dir, grants));
                wanted.push(dir);
            }
            Route::Archive(archive) => wanted.push(archive),
            Route::New(data) => wanted.push(data),
        }
    }
    let needed = grants.needs(&wanted);
    if needed.is_empty() {
        OpenOutcome::Opened
    } else {
        OpenOutcome::NeedsGrant(needed)
    }
}

/// The folder of each Protocol the open of the one in `dir` reads: those its steps run, then
/// those the steps of each of them run, as [`crate::beyond_edition`] follows them, to the depth
/// arc runs them ([`crate::beyond_edition::MAX_CHILD_DEPTH`]). A folder is followed into where
/// `grants` covers it, since its Protocol file cannot be read before that: one still to grant is
/// listed and its own steps are asked about by the check after it is granted, so each open asks
/// for the next folder. A folder that is not there is left out, as a source is, and one met
/// before is not read again, so Protocols that run each other end the walk.
fn protocols_it_reaches(dir: &Path, grants: &crate::grants::Grants) -> Vec<PathBuf> {
    // A folder is known by where it resolves, or by its path with `.` and `..` taken out where
    // the system will not resolve it.
    let known_as = |folder: &Path| {
        folder
            .canonicalize()
            .unwrap_or_else(|_| crate::grants::lexical(folder))
    };
    let mut met: Vec<PathBuf> = vec![known_as(dir)];
    let mut reached: Vec<PathBuf> = Vec::new();
    let mut to_read: VecDeque<(PathBuf, usize)> = VecDeque::from([(dir.to_path_buf(), 0)]);
    while let Some((at, depth)) = to_read.pop_front() {
        if depth >= crate::beyond_edition::MAX_CHILD_DEPTH {
            continue;
        }
        for folder in protocols_it_runs(&at) {
            if crate::own_files::is_missing(&folder) {
                continue;
            }
            let key = known_as(&folder);
            if met.contains(&key) {
                continue;
            }
            met.push(key);
            if grants.needs(std::slice::from_ref(&folder)).is_empty() {
                to_read.push_back((folder.clone(), depth + 1));
            }
            reached.push(folder);
        }
    }
    reached
}

/// Whether `reference` is a path that starts `./` or `../` and goes on to name a folder. A bare
/// `./` or `../`, or one with space around it, is a reference arc refuses, and asking for the
/// folder it would resolve to is asking for the folder around the Protocol's
/// (`a_reference_that_names_no_folder_is_not_asked_for`).
fn names_a_folder(reference: &str) -> bool {
    reference.trim() == reference
        && reference
            .strip_prefix("./")
            .or_else(|| reference.strip_prefix("../"))
            .is_some_and(|rest| !rest.trim().is_empty())
}

/// The folder of each Protocol a step or a hook of the Protocol in `dir` runs by a path that
/// starts `./` or `../`, as its file writes it, read without arc's validation of the file. The
/// hooks are read because the edition's check reads them too
/// (`a_protocol_a_hook_runs_is_asked_for_too`). Nothing for
/// a file that does not read or parse: the open says what is wrong with it. The Protocols those
/// Protocols run in turn are followed by [`protocols_it_reaches`].
fn protocols_it_runs(dir: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(dir.join(MANIFEST)) else {
        return Vec::new();
    };
    let Ok(raw) = serde_yaml::from_str::<serde_yaml::Value>(&text) else {
        return Vec::new();
    };
    let steps = raw
        .get("steps")
        .and_then(serde_yaml::Value::as_sequence)
        .into_iter()
        .flatten();
    // A hook is one step, written as a mapping under its name.
    let hooks = ["on_init", "on_success", "on_failure", "on_exit"]
        .into_iter()
        .filter_map(|hook| raw.get("hooks").and_then(|hooks| hooks.get(hook)));
    let mut folders: Vec<PathBuf> = Vec::new();
    for step in steps.chain(hooks) {
        let runs_a_protocol = step
            .get("op")
            .and_then(serde_yaml::Value::as_str)
            .is_some_and(|op| op.split('@').next() == Some("run_protocol"));
        let reference = step
            .get("with")
            .and_then(|with| with.get("protocol"))
            .and_then(serde_yaml::Value::as_str)
            .filter(|reference| names_a_folder(reference));
        if let (true, Some(reference)) = (runs_a_protocol, reference) {
            let folder = dir.join(reference);
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders
}

/// The Protocol `path` is itself, rather than data: the Protocol directory, for that directory or
/// its `arcform.yaml`, and the archive, for an archive of one. `None` for data, which includes a
/// data file or a folder inside a Protocol's folder: a drop onto an open Protocol adds those as
/// sources, where [`route`] would open the Protocol they sit in.
#[must_use]
pub fn protocol_named(path: &Path) -> Option<PathBuf> {
    match route(path) {
        Route::Existing(dir)
            if (path.is_dir() && path.join(MANIFEST).is_file())
                || path.file_name().is_some_and(|n| n == MANIFEST) =>
        {
            Some(dir)
        }
        Route::Archive(archive) => Some(archive),
        Route::Existing(_) | Route::New(_) => None,
    }
}

/// Whether `path` is a `.zip` whose entries all sit under one top-level folder holding
/// `arcform.yaml`. A zip that will not read is not one.
fn is_protocol_archive(path: &Path) -> bool {
    let zipped = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !zipped || !path.is_file() {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    let mut top: Option<String> = None;
    let mut manifest = false;
    for name in archive.file_names() {
        let mut parts = name.split('/').filter(|p| !p.is_empty());
        let Some(first) = parts.next() else {
            continue;
        };
        match &top {
            Some(t) if t != first => return false,
            Some(_) => {}
            None => top = Some(first.to_string()),
        }
        let rest: Vec<&str> = parts.collect();
        if rest == [MANIFEST] {
            manifest = true;
        }
    }
    manifest
}

impl OpenRequest {
    /// The request for `paths`, handed over by one gesture: [`Self::Path`] for one, [`Self::Paths`]
    /// for several, and `None` for an empty list.
    #[must_use]
    pub fn of_paths(mut paths: Vec<PathBuf>) -> Option<Self> {
        match paths.len() {
            0 => None,
            1 => paths.pop().map(Self::Path),
            _ => Some(Self::Paths(paths)),
        }
    }

    /// The request to add the files or folders `paths` to the open Protocol as sources:
    /// [`Self::AddSource`] for one, [`Self::AddSources`] for several, and `None` for an empty list.
    #[must_use]
    pub fn of_sources(mut paths: Vec<PathBuf>) -> Option<Self> {
        match paths.len() {
            0 => None,
            1 => paths.pop().map(Self::AddSource),
            _ => Some(Self::AddSources(paths)),
        }
    }
}

/// The queue the window's ways in fill, shared by clone.
///
/// It carries the Mac's quit as well as its opens: the app menu's Quit and the Dock's arrive
/// outside the frame from the same Apple Event handler the opens do, and the window answers a
/// quit with the close question when a draft is pending.
#[derive(Clone)]
pub struct OpenQueue {
    requests: Arc<Mutex<VecDeque<(OpenRequest, crate::telemetry::events::OpenHow)>>>,
    /// Whether quitting was asked for since the window last looked.
    quit: Arc<AtomicBool>,
    /// Whether Preferences was asked for from the app menu since the window last looked.
    preferences: Arc<AtomicBool>,
    /// Whether Downloaded Assets was asked for from the app menu since the window last looked.
    downloaded_assets: Arc<AtomicBool>,
    /// Whether Credentials was asked for from the app menu since the window last looked.
    credentials: Arc<AtomicBool>,
    /// Whether the app has finished launching, by which the files the launch was asked to open
    /// are on the queue: see [`Self::awaiting_launch`].
    launched: Arc<AtomicBool>,
    /// The commands chosen from a menu since the window last looked, oldest first.
    verbs: Arc<Mutex<Vec<&'static str>>>,
    /// The window's context, once it has drawn, so a push can ask for a frame.
    wake: Arc<OnceLock<egui::Context>>,
}

/// A queue whose launch has finished, as one with no system launch to wait for is: a build
/// without the Mac's open events, and a headless window.
impl Default for OpenQueue {
    fn default() -> Self {
        Self {
            requests: Arc::default(),
            quit: Arc::default(),
            preferences: Arc::default(),
            downloaded_assets: Arc::default(),
            credentials: Arc::default(),
            launched: Arc::new(AtomicBool::new(true)),
            verbs: Arc::default(),
            wake: Arc::default(),
        }
    }
}

impl OpenQueue {
    /// A queue whose launch has not finished: the files a launch by double-click delivers are
    /// still to come, and [`Self::mark_launched`] says when they have. The Mac's open events are
    /// listened for on this one ([`crate::mac_open::install`]), whose observer of the app having
    /// finished launching marks it.
    #[must_use]
    pub fn awaiting_launch() -> Self {
        let queue = Self::default();
        queue.launched.store(false, Ordering::SeqCst);
        queue
    }

    /// Say the app has finished launching, and ask for a frame, so a window waiting on it decides.
    pub fn mark_launched(&self) {
        self.launched.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Whether the app has finished launching ([`Self::awaiting_launch`]).
    #[must_use]
    pub fn has_launched(&self) -> bool {
        self.launched.load(Ordering::SeqCst)
    }

    /// Ask for `request` to open on the window's next frame, after anything asked before it.
    pub fn push(&self, request: OpenRequest) {
        self.push_with_how(request, crate::telemetry::events::OpenHow::Finder);
    }

    /// Ask for `request` to open on the window's next frame, tagging how it arrived
    /// (picker, drop, CLI, or Finder) so the tag travels with the request.
    pub fn push_with_how(&self, request: OpenRequest, how: crate::telemetry::events::OpenHow) {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back((request, how));
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Take the oldest request waiting, if there is one.
    #[must_use]
    pub fn pop(&self) -> Option<OpenRequest> {
        self.pop_with_how().map(|(request, _)| request)
    }

    /// Take the oldest request waiting together with how it arrived.
    #[must_use]
    pub fn pop_with_how(&self) -> Option<(OpenRequest, crate::telemetry::events::OpenHow)> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    /// Whether no request is waiting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }

    /// Take every request waiting, oldest first, leaving the queue empty.
    #[must_use]
    pub fn drain(&self) -> Vec<OpenRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .map(|(request, _)| request)
            .collect()
    }

    /// Ask the window to quit on its next frame, as the Mac's Quit does.
    pub fn ask_quit(&self) {
        self.quit.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Whether quitting was asked for since the last take, clearing the ask.
    #[must_use]
    pub fn take_quit(&self) -> bool {
        self.quit.swap(false, Ordering::SeqCst)
    }

    /// Ask the window to open Preferences on its next frame, as the app menu's Preferences… does.
    pub fn ask_preferences(&self) {
        self.preferences.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Whether Preferences was asked for since the last take, clearing the ask.
    #[must_use]
    pub fn take_preferences(&self) -> bool {
        self.preferences.swap(false, Ordering::SeqCst)
    }

    /// Ask the window to open Downloaded assets on its next frame, as the app menu's
    /// Downloaded Assets… does.
    pub fn ask_downloaded_assets(&self) {
        self.downloaded_assets.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Whether Downloaded assets was asked for since the last take, clearing the ask.
    #[must_use]
    pub fn take_downloaded_assets(&self) -> bool {
        self.downloaded_assets.swap(false, Ordering::SeqCst)
    }

    /// Ask the window to open Credentials on its next frame, as the app menu's
    /// Credentials… does.
    pub fn ask_credentials(&self) {
        self.credentials.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// Whether Credentials was asked for since the last take, clearing the ask.
    #[must_use]
    pub fn take_credentials(&self) -> bool {
        self.credentials.swap(false, Ordering::SeqCst)
    }

    /// Ask the window to perform the command `longname` on its next frame, as a menu item
    /// chosen does. The window refuses one it cannot take, saying why.
    pub fn ask_verb(&self, longname: &'static str) {
        self.verbs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(longname);
        if let Some(ctx) = self.wake.get() {
            ctx.request_repaint();
        }
    }

    /// The commands asked for since the last take, oldest first, clearing the asks.
    #[must_use]
    pub fn take_verbs(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.verbs.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Wake `ctx` on each later push. The first context given is kept.
    pub fn wake_with(&self, ctx: &egui::Context) {
        let _ = self.wake.set(ctx.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step that runs `../shared` has its folder asked for, and one whose reference is a bare
    /// `../`, a bare `./` or padded with space has none.
    #[test]
    fn a_reference_that_names_no_folder_is_not_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let steps: String = ["../shared", "../", "./", " ../padded"]
            .iter()
            .enumerate()
            .map(|(i, reference)| {
                format!(
                    "  - name: s{i}\n    op: run_protocol@1\n    with:\n      \
                     protocol: \"{reference}\"\n"
                )
            })
            .collect();
        std::fs::write(
            dir.path().join(MANIFEST),
            format!("name: p\nsteps:\n{steps}"),
        )
        .unwrap();
        assert_eq!(
            protocols_it_runs(dir.path()),
            vec![dir.path().join("../shared")]
        );
    }

    /// What one open panel's choice becomes: one path or several, opened or added as sources, and
    /// nothing for an empty choice.
    #[test]
    fn a_choice_of_paths_becomes_one_request() {
        let a = PathBuf::from("/data/a.csv");
        let b = PathBuf::from("/data/folder");
        assert_eq!(OpenRequest::of_paths(Vec::new()), None);
        assert_eq!(
            OpenRequest::of_paths(vec![a.clone()]),
            Some(OpenRequest::Path(a.clone()))
        );
        assert_eq!(
            OpenRequest::of_paths(vec![a.clone(), b.clone()]),
            Some(OpenRequest::Paths(vec![a.clone(), b.clone()]))
        );
        assert_eq!(OpenRequest::of_sources(Vec::new()), None);
        assert_eq!(
            OpenRequest::of_sources(vec![b.clone()]),
            Some(OpenRequest::AddSource(b.clone()))
        );
        assert_eq!(
            OpenRequest::of_sources(vec![a.clone(), b.clone()]),
            Some(OpenRequest::AddSources(vec![a, b]))
        );
    }

    /// A Protocol is named by its folder, its manifest or an archive of it; a file or a folder
    /// inside a Protocol's folder is data.
    #[test]
    fn a_protocol_is_named_by_its_folder_its_manifest_or_an_archive() {
        use std::io::Write as _;
        let root = std::env::temp_dir().join(format!("bf-protocol-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let protocol = root.join("quakes");
        std::fs::create_dir_all(protocol.join("data")).expect("a Protocol folder");
        std::fs::write(protocol.join(MANIFEST), "name: quakes\n").expect("its manifest");
        std::fs::write(protocol.join("beside.csv"), "id\n1\n").expect("a CSV in it");
        let archive = root.join("quakes.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).expect("the zip"));
        zip.start_file(
            "quakes/arcform.yaml",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("an entry");
        zip.write_all(b"name: quakes\n").expect("the manifest");
        zip.finish().expect("the zip is written");
        let loose = root.join("loose.csv");
        std::fs::write(&loose, "id\n1\n").expect("a CSV");

        assert_eq!(protocol_named(&protocol), Some(protocol.clone()));
        assert_eq!(
            protocol_named(&protocol.join(MANIFEST)),
            Some(protocol.clone())
        );
        assert_eq!(protocol_named(&archive), Some(archive.clone()));
        assert_eq!(
            protocol_named(&protocol.join("beside.csv")),
            None,
            "a file beside the manifest is data"
        );
        assert_eq!(
            protocol_named(&protocol.join("data")),
            None,
            "and so is a folder in the Protocol"
        );
        assert_eq!(protocol_named(&loose), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
