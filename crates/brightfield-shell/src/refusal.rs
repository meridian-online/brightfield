//! **A read or a write the system refused, named by its path**: what the window's refused-access
//! banner reports and what makes the headless capture exit 3.
//!
//! A refusal reaches Brightfield in two shapes. The protocol graph classes a model file it could
//! not open as unreadable ([`brightfield_protocol::Degradation::ModelUnreadable`]), and
//! [`refusals_in_graph`] reads those back. A child that was refused (arc, DuckDB's CLI, dovetail)
//! says so in its own text, and [`refusal_in_engine_text`] finds the path in it.
//!
//! Both editions report a refusal: in the managed edition it is usually a folder no grant covers,
//! and in the full edition macOS's privacy controls refuse reads too. [`Refusal::remedy`] says
//! what to do in each.

use std::path::{Path, PathBuf};

use brightfield_protocol::graph::{degrades, AssetGraph, Degradation};

use crate::edition::{self, Capability};

/// What the banner calls the system that refused a read.
#[cfg(target_os = "macos")]
pub const SYSTEM: &str = "macOS";
/// What the banner calls the system that refused a read.
#[cfg(not(target_os = "macos"))]
pub const SYSTEM: &str = "the system";

/// Exit status of the headless capture when a model read was refused. The PNG is still written;
/// 1 stays "no image was produced" and 2 a usage error.
pub const EXIT_REFUSED: u8 = 3;

/// What was being done when the system refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedDuring {
    /// Reading a `sql:` step's model file to draw the Protocol.
    ModelRead,
    /// Reading a source a step names.
    SourceRead,
    /// Saving, exporting, or writing a run's outputs.
    Write,
    /// A run, whose child said it was refused.
    Run,
    /// Opening a Protocol, which failed for it.
    Open,
    /// A step's file in the Protocol's folder, which the preview run an open makes could not
    /// read. The Protocol still opens, over the tables its last run made.
    StepFile,
}

impl RefusedDuring {
    /// Whether a run's log reported this refusal, rather than the model read that draws the
    /// Protocol: such a refusal stands until the next run lands.
    #[must_use]
    pub const fn from_a_run(self) -> bool {
        matches!(self, Self::Run | Self::StepFile)
    }
}

/// One refused path, and what was being done when it was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The path the system refused.
    pub path: PathBuf,
    /// What was being done.
    pub during: RefusedDuring,
}

impl Refusal {
    /// The folder to grant so that `path` can be read: the folder holding it, or the nearest one
    /// above that exists, since a folder at mode `000` refuses whatever is inside.
    #[must_use]
    pub fn folder(&self) -> PathBuf {
        self.path
            .parent()
            .and_then(|parent| parent.ancestors().find(|a| a.exists()))
            .map_or_else(|| self.path.clone(), Path::to_path_buf)
    }

    /// What the banner says of this refusal: what was refused, what it cost, and the remedy.
    /// Only a model read is drawn without; a refusal during a run or a write stopped it.
    #[must_use]
    pub fn sentence(&self) -> String {
        let path = self.path.display();
        match self.during {
            RefusedDuring::ModelRead | RefusedDuring::SourceRead => format!(
                "The system refused {path}, so the Protocol is drawn without it. {}",
                self.remedy()
            ),
            RefusedDuring::Run | RefusedDuring::Write => format!(
                "The system refused {path}, so the run could not finish. {}",
                self.remedy()
            ),
            RefusedDuring::Open => format!(
                "The system refused {path}, so the Protocol could not open. {}",
                self.remedy()
            ),
            RefusedDuring::StepFile => format!(
                "Brightfield cannot read {}: {SYSTEM} refused it. Check the file's permissions, \
                 then open the Protocol again.",
                self.in_its_protocol().display()
            ),
        }
    }

    /// The refused path as the Protocol spells it: relative to the folder of the Protocol it is
    /// in, or whole when it is in none.
    #[must_use]
    pub fn in_its_protocol(&self) -> PathBuf {
        manifest_above(&self.path)
            .as_deref()
            .and_then(Path::parent)
            .and_then(|dir| self.path.strip_prefix(dir).ok())
            .map_or_else(|| self.path.clone(), Path::to_path_buf)
    }

    /// The sentence saying how to let Brightfield in, for this edition: grant the folder in the
    /// managed edition, or allow it in System Settings in the full one. A folder the managed
    /// edition already holds a grant for was refused by its permissions, which a grant cannot
    /// lift, so the sentence says to change them.
    #[must_use]
    pub fn remedy(&self) -> String {
        let folder = self.folder();
        if !edition::current().allows(Capability::UngrantedPaths)
            && crate::grants::store()
                .needs(std::slice::from_ref(&folder))
                .is_empty()
        {
            return format!(
                "Brightfield may read {}, but the system still refused it: change its \
                 permissions, then open the Protocol again.",
                folder.display()
            );
        }
        if edition::current().allows(Capability::UngrantedPaths) {
            format!(
                "Allow Brightfield to read {} under System Settings → Privacy & Security → Files \
                 and Folders, or change its permissions, then open the Protocol again.",
                self.folder().display()
            )
        } else {
            format!(
                "Grant access to {}, then try again.",
                self.folder().display()
            )
        }
    }
}

/// The sentence the panel shows when a refused read asks for `folder`.
#[must_use]
pub fn why_refused(folder: &Path) -> String {
    format!(
        "Brightfield was refused {}. Grant access to it to draw the Protocol in full.",
        folder.display()
    )
}

/// The `arcform.yaml` of the Protocol a refused `path` is in: the nearest folder above it that
/// holds one, which is the Protocol to open again once the refused folder is granted.
#[must_use]
pub fn manifest_above(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .map(|dir| dir.join(arc::spec::MANIFEST_FILENAME))
        .find(|manifest| manifest.is_file())
}

/// Every model read the graph classes as refused, in node-id order, one per path. A path the
/// degrade names relative to the Protocol's folder, as arc's reading names a model, is joined to
/// `dir`, the folder the manifest is in, so the banner names the file and the managed edition can
/// ask for the folder it sits in.
#[must_use]
pub fn refusals_in_graph(graph: &AssetGraph, dir: Option<&Path>) -> Vec<Refusal> {
    let mut out: Vec<Refusal> = Vec::new();
    for degrade in degrades(graph) {
        if degrade.class != Degradation::ModelUnreadable {
            continue;
        }
        let Some(path) = unreadable_path(&degrade.detail, dir) else {
            continue;
        };
        if out.iter().all(|r| r.path != path) {
            out.push(Refusal {
                path,
                during: RefusedDuring::ModelRead,
            });
        }
    }
    out
}

/// The path in an `unreadable:` degrade's text, which the model read writes as
/// `unreadable: <path>: <io error> — <guidance>`, its path already joined to the manifest's
/// folder, and arc's reading of the Protocol as
/// `unreadable: could not read <path>: <io error> — <guidance>`, its path as the manifest names
/// it, which is joined to `dir` here.
fn unreadable_path(detail: &str, dir: Option<&Path>) -> Option<PathBuf> {
    let rest = detail.strip_prefix("unreadable: ")?;
    let (rest, from_arc) = match rest.strip_prefix("could not read ") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let before_guidance = rest.split_once(" — ").map_or(rest, |(head, _)| head);
    let (path, _io_error) = before_guidance.rsplit_once(": ")?;
    if path.is_empty() {
        return None;
    }
    let path = PathBuf::from(path);
    Some(match dir {
        Some(dir) if from_arc && path.is_relative() => dir.join(path),
        _ => path,
    })
}

/// **The refusal a run that ended in `finished` reports**: the path its child's text says the
/// system refused, as a refusal during the run. `None` for a run that succeeded, and for one that
/// failed for another reason.
#[must_use]
pub fn refusal_in_run(finished: &crate::run::Finished) -> Option<Refusal> {
    if finished.succeeded {
        return None;
    }
    refusal_in_engine_text(&finished.log).map(|path| Refusal {
        path,
        during: RefusedDuring::Run,
    })
}

/// The words a refused read or write is reported with: the OS's for `EACCES` and `EPERM`, which
/// DuckDB's and arc's errors carry through.
const REFUSED_WORDS: [&str; 2] = ["Permission denied", "Operation not permitted"];

/// **The path a child's error text says was refused**, if it says one was: DuckDB's
/// `IO Error: Cannot open file "/a/b.csv": Operation not permitted`, or the OS's
/// `/a/b.csv: Permission denied (os error 13)`. The first refusal in the text wins. `None` when
/// the text names no refusal, or names one with no path in it.
#[must_use]
pub fn refusal_in_engine_text(text: &str) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let at = REFUSED_WORDS.iter().filter_map(|w| line.find(w)).min()?;
        path_before(&line[..at])
    })
}

/// The path the text before a refusal's words names: the last quoted absolute path, else the
/// last absolute path that ends at a `: `.
fn path_before(head: &str) -> Option<PathBuf> {
    for quote in ['"', '\''] {
        let parts: Vec<&str> = head.split(quote).collect();
        // Quoted runs are the odd-indexed parts of a split on the quote.
        if let Some(quoted) = parts
            .iter()
            .skip(1)
            .step_by(2)
            .take(parts.len().saturating_sub(1) / 2)
            .rev()
            .find(|p| is_absolute(p))
        {
            return Some(PathBuf::from(*quoted));
        }
    }
    let trimmed = head.trim_end().strip_suffix(':')?;
    let start = trimmed
        .match_indices(['/', '~'])
        .map(|(i, _)| i)
        .find(|&i| i == 0 || trimmed[..i].ends_with(' ') || trimmed[..i].ends_with(':'))?;
    let path = trimmed[start..].trim();
    is_absolute(path).then(|| PathBuf::from(path))
}

fn is_absolute(text: &str) -> bool {
    text.starts_with('/') || text.starts_with("~/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_text_with_permission_denied_names_the_path() {
        assert_eq!(
            refusal_in_engine_text("IO Error: Cannot open file \"/a/b.csv\": Permission denied"),
            Some(PathBuf::from("/a/b.csv"))
        );
    }

    #[test]
    fn the_os_wording_names_the_path() {
        assert_eq!(
            refusal_in_engine_text(
                "step load failed\nError: /Users/x/p/models/t.sql: Permission denied (os error 13)"
            ),
            Some(PathBuf::from("/Users/x/p/models/t.sql"))
        );
    }

    #[test]
    fn text_without_a_refusal_names_nothing() {
        assert_eq!(
            refusal_in_engine_text("Binder Error: column \"x\" not found"),
            None
        );
        assert_eq!(refusal_in_engine_text("Permission denied"), None);
    }

    #[test]
    fn the_unreadable_degrade_text_gives_its_path() {
        assert_eq!(
            unreadable_path(
                "unreadable: /p/models/t.sql: Permission denied (os error 13) — the read was \
                 refused.",
                Some(Path::new("/p"))
            ),
            Some(PathBuf::from("/p/models/t.sql"))
        );
        assert_eq!(
            unreadable_path(
                "unreadable: could not read models/t.sql: Permission denied (os error 13) — \
                 treating as opaque step",
                Some(Path::new("/p"))
            ),
            Some(PathBuf::from("/p/models/t.sql")),
            "arc's reading names the model as the manifest does, under the Protocol's folder"
        );
        assert_eq!(
            unreadable_path(
                "unreadable: p/models/t.sql: Permission denied (os error 13)",
                Some(Path::new("p"))
            ),
            Some(PathBuf::from("p/models/t.sql")),
            "a model read's path already carries the folder, relative or not"
        );
        assert_eq!(
            unreadable_path("absent: /p/models/t.sql: No such file", None),
            None
        );
    }

    #[test]
    fn a_refusal_during_a_run_says_the_run_stopped_not_that_the_drawing_lacks_it() {
        let run = Refusal {
            path: PathBuf::from("/p/out"),
            during: RefusedDuring::Run,
        };
        assert!(run.sentence().contains("the run could not finish"));
        let read = Refusal {
            during: RefusedDuring::ModelRead,
            ..run
        };
        assert!(read.sentence().contains("drawn without it"));
    }

    #[test]
    fn the_folder_to_grant_is_the_nearest_that_exists() {
        let refusal = Refusal {
            path: PathBuf::from("/nowhere-at-all/models/t.sql"),
            during: RefusedDuring::ModelRead,
        };
        assert_eq!(refusal.folder(), PathBuf::from("/"));
    }
}
