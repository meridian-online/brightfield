//! The tree of the Protocols folder the front door draws beneath Recents, and the run state each
//! of its rows says.
//!
//! The tree is read from disk, and nothing about it is kept anywhere else: an ordinary folder is a
//! group and a folder holding `arcform.yaml` is a Protocol. Groups nest to any depth. A Protocol is
//! a leaf, and nothing inside one is looked at for others, so a Protocol that keeps a copy of
//! another among its files is still one row. Arranging Protocols is the Finder's work; the door
//! shows the result the next time it is shown.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::Digest;

use brightfield_protocol::contract::Outcome;
use brightfield_protocol::{ContractView, SeamStatus};
use brightfield_workbench::RunState;

/// One entry of the tree: a folder of other entries, or a Protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// An ordinary folder, named as the Finder names it, with what it holds.
    Group { name: String, children: Vec<Node> },
    /// A folder holding `arcform.yaml`, named for the folder, at `dir`.
    Protocol { name: String, dir: PathBuf },
}

impl Node {
    /// The name the door draws for this entry.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Node::Group { name, .. } | Node::Protocol { name, .. } => name,
        }
    }
}

/// How many groups deep the tree is read. A folder deeper than this is not listed.
pub const MAX_DEPTH: usize = 16;

/// How many directory entries one reading of the tree looks at before it stops.
pub const MAX_ENTRIES: usize = 5_000;

/// The tree under `root`: at each level the groups first and then the Protocols, each sorted by
/// name with case ignored. Hidden folders, whose names start with a dot, are skipped, and so is
/// anything that is not a folder. A root that is missing or cannot be read is an empty tree, and
/// is not made.
///
/// It is read on the window's own thread each time the door is shown, so it is bounded. A link to
/// a folder is not followed, since a link back up the tree would be read for ever, and the walk
/// stops quietly, keeping what it has read, past [`MAX_DEPTH`] groups deep or [`MAX_ENTRIES`]
/// entries.
#[must_use]
pub fn read(root: &Path) -> Vec<Node> {
    let mut budget = MAX_ENTRIES;
    read_level(root, 0, &mut budget)
}

fn read_level(dir: &Path, depth: usize, budget: &mut usize) -> Vec<Node> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut groups = Vec::new();
    let mut protocols = Vec::new();
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // The entry's own type, not the type of what it points at: a link is neither a group
        // nor a Protocol here.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        if path.join(arc::spec::MANIFEST_FILENAME).is_file() {
            protocols.push(Node::Protocol { name, dir: path });
        } else {
            let children = if depth + 1 < MAX_DEPTH {
                read_level(&path, depth + 1, budget)
            } else {
                Vec::new()
            };
            groups.push(Node::Group { name, children });
        }
    }
    let by_name = |a: &Node, b: &Node| {
        a.name()
            .to_lowercase()
            .cmp(&b.name().to_lowercase())
            .then_with(|| a.name().cmp(b.name()))
    };
    groups.sort_by(by_name);
    protocols.sort_by(by_name);
    groups.extend(protocols);
    groups
}

/// What the Protocol in `dir` reads as on the door: what its newest finished whole run's record
/// says, read now. Runs Brightfield started itself to preview the sources
/// ([`crate::run::mark_preview`]) are not whole runs and are passed over
/// (`a_previewed_protocol_reads_previewed_not_run` in `tests/door_tree.rs`), and records of another
/// Protocol's `name:` are passed over too, since two Protocols in one folder write their records
/// into one place.
///
/// - A record arc did not finish, a run stopped or one still going, is passed over, so a stopped
///   run again does not hide the good run before it.
/// - A run whose outcome is an error or partial is [`RunState::Failed`].
/// - Otherwise the steps decide: one that failed is [`RunState::Failed`]; steps that ran or were
///   skipped as current are [`RunState::Fresh`], or [`RunState::StaleOwnEdit`] when the manifest
///   is no longer the one the run ran.
/// - With no finished whole run, a Protocol that has been previewed (a preview run, or arc's
///   working database) is [`RunState::Previewed`], and one that has not, or a folder whose
///   manifest will not read, is [`RunState::NeverRun`].
#[must_use]
pub fn run_state(dir: &Path) -> RunState {
    door_state(dir).run
}

/// What the door reads of one Protocol on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// What the Protocol reads as: see [`run_state`].
    pub run: RunState,
    /// When the run it was read from was recorded: its record's modification time, or `None` when
    /// no finished whole run is on record.
    pub ran_at: Option<SystemTime>,
    /// The state of each step, in the order they run: what the row's small spine draws. Empty
    /// for a manifest that will not read.
    pub steps: Vec<RunState>,
}

/// The states a small spine draws for the steps of `manifest`, in run order, from what a run said
/// of each step and what the whole Protocol reads as.
///
/// A step the run has no word on has not run. A record says that a manifest has changed since its
/// run and not which step did, so a changed Protocol whose every step has run marks its last one:
/// that step's output is the one the change reaches.
///
/// A run can fail with no step said to have failed. The first step it did not finish is marked, or
/// the last one when it finished them all, so a row that says its run failed shows where.
fn step_states(
    manifest: &brightfield_protocol::Manifest,
    said: impl Fn(&str) -> RunState,
    run: RunState,
) -> Vec<RunState> {
    let mut steps: Vec<RunState> = manifest
        .in_run_order()
        .into_iter()
        .map(|step| said(&step.name))
        .collect();
    if run.is_stale() && steps.iter().all(|s| *s == RunState::Fresh) {
        if let Some(last) = steps.last_mut() {
            *last = run;
        }
    }
    if run == RunState::Failed && !steps.contains(&RunState::Failed) {
        let stopped_at = steps
            .iter()
            .position(|s| *s != RunState::Fresh)
            .or(steps.len().checked_sub(1));
        if let Some(step) = stopped_at {
            steps[step] = RunState::Failed;
        }
    }
    steps
}

/// The small spine of a Protocol known by its manifest's text and what it was last seen as, with no
/// run record to read: a shipped start's. Every step reads as the Protocol does.
#[must_use]
pub fn steps_as(manifest: &str, run: RunState) -> Vec<RunState> {
    let every = if run.is_stale() { RunState::Fresh } else { run };
    brightfield_protocol::parse_manifest_str(manifest)
        .map(|manifest| step_states(&manifest, |_| every, run))
        .unwrap_or_default()
}

/// [`run_state`] for the Protocol in `dir`, with when its run was recorded and the state of each
/// of its steps. The manifest is read once and each record at most once.
#[must_use]
pub fn door_state(dir: &Path) -> Reading {
    let Ok(manifest_bytes) = std::fs::read(dir.join(arc::spec::MANIFEST_FILENAME)) else {
        return Reading::default();
    };
    let Ok(manifest) =
        brightfield_protocol::parse_manifest_str(&String::from_utf8_lossy(&manifest_bytes))
    else {
        return Reading::default();
    };
    let not_run = || {
        let previewed = !crate::run::preview_ids(dir).is_empty()
            || arc::spec::protocol_db_path(dir).is_ok_and(|db| db.is_file());
        let run = if previewed {
            RunState::Previewed
        } else {
            RunState::NeverRun
        };
        Reading {
            run,
            ran_at: None,
            steps: step_states(&manifest, |_| RunState::NeverRun, run),
        }
    };
    let Some(run) = newest_finished_whole_run(dir, &manifest.name) else {
        return not_run();
    };
    let statuses = run.view.seam_statuses();
    let state = match run.view.run.outcome {
        Outcome::Error | Outcome::Partial => RunState::Failed,
        Outcome::Success | Outcome::Unknown => {
            if statuses.values().any(|s| *s == SeamStatus::Failed) {
                RunState::Failed
            } else if statuses
                .values()
                .any(|s| matches!(s, SeamStatus::Ok | SeamStatus::Skipped))
                || run.view.run.outcome == Outcome::Success
            {
                let ran_this_manifest = run.manifest_sha256.as_ref().is_none_or(|recorded| {
                    *recorded == format!("{:x}", sha2::Sha256::digest(&manifest_bytes))
                });
                if ran_this_manifest {
                    RunState::Fresh
                } else {
                    RunState::StaleOwnEdit
                }
            } else {
                return not_run();
            }
        }
    };
    let said = |name: &str| {
        let status = statuses
            .iter()
            .find(|(id, _)| id.as_str() == name)
            .map(|(_, status)| *status);
        match status {
            Some(SeamStatus::Ok | SeamStatus::Skipped) => RunState::Fresh,
            Some(SeamStatus::Failed) => RunState::Failed,
            _ => RunState::NeverRun,
        }
    };
    Reading {
        run: state,
        ran_at: Some(run.at),
        steps: step_states(&manifest, said, state),
    }
}

/// One finished whole run, as the door reads it.
struct FinishedRun {
    view: ContractView,
    /// The SHA-256 arc recorded of the manifest the run ran, when it recorded one. A record with
    /// none is taken as having run the manifest there now, so a row is not called stale on
    /// evidence that is not there.
    manifest_sha256: Option<String>,
    /// When the record was written.
    at: SystemTime,
}

/// The newest finished whole run of the Protocol named `protocol` in `dir`. A record that will not
/// parse, or that arc did not finish, is passed over.
fn newest_finished_whole_run(dir: &Path, protocol: &str) -> Option<FinishedRun> {
    crate::run::whole_run_paths_newest_first(dir)
        .into_iter()
        .find_map(|path| {
            let bytes = std::fs::read(&path).ok()?;
            let view = brightfield_protocol::view_from_contract_bytes(&bytes).ok()?;
            if view.run.protocol != protocol || !view.run.complete {
                return None;
            }
            let manifest_sha256 = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()?
                .pointer("/run/protocol/manifest_sha256")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            let at = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some(FinishedRun {
                view,
                manifest_sha256,
                at,
            })
        })
}
