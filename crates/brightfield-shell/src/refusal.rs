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

/// What a sentence that opens with the system's name calls it. [`SYSTEM`] is for the middle of a
/// sentence, where "the system" keeps its lowercase.
pub const SYSTEM_AT_START: &str = system_at_start(cfg!(target_os = "macos"));

/// [`SYSTEM_AT_START`] on a Mac (`on_macos`) and elsewhere.
const fn system_at_start(on_macos: bool) -> &'static str {
    if on_macos {
        "macOS"
    } else {
        "Your system"
    }
}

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
                "{SYSTEM_AT_START} blocked access to {path}, so this Protocol is shown without \
                 it. {}",
                self.remedy()
            ),
            RefusedDuring::Run | RefusedDuring::Write => format!(
                "{SYSTEM_AT_START} blocked access to {path}, so the run could not finish. {}",
                self.remedy()
            ),
            RefusedDuring::Open => format!(
                "{SYSTEM_AT_START} blocked access to {path}, so the Protocol could not open. {}",
                self.remedy()
            ),
            RefusedDuring::StepFile => format!(
                "Brightfield cannot read {}: {SYSTEM} blocked access. Check the file's \
                 permissions, then open the Protocol again.",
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
    /// lift, so the sentence says to check them.
    #[must_use]
    pub fn remedy(&self) -> String {
        let folder = self.folder();
        if !edition::current().allows(Capability::UngrantedPaths)
            && crate::grants::store()
                .needs(std::slice::from_ref(&folder))
                .is_empty()
        {
            return covered_folder_remedy(&folder);
        }
        if edition::current().allows(Capability::UngrantedPaths) {
            full_edition_remedy(&folder, cfg!(target_os = "macos"))
        } else {
            needs_access_remedy(&folder)
        }
    }
}

/// The managed edition's remedy for a refused `folder` it has no access to yet.
fn needs_access_remedy(folder: &Path) -> String {
    format!("Allow access to {}, then try again.", folder.display())
}

/// The managed edition's remedy for a refused `folder` it already has access to: its permissions
/// refused the read, so the sentence does not ask for access again.
fn covered_folder_remedy(folder: &Path) -> String {
    format!(
        "Brightfield has folder access to {}, but {SYSTEM} still blocked it. Check the file's \
         permissions, then open the Protocol again.",
        folder.display()
    )
}

/// The full edition's remedy for a refused `folder`: the privacy setting that refuses a read on a
/// Mac (`on_macos`), and the folder's permissions anywhere.
fn full_edition_remedy(folder: &Path, on_macos: bool) -> String {
    if on_macos {
        format!(
            "Allow Brightfield to read {} in System Settings > Privacy & Security > Files and \
             Folders (or check its permissions), then open the Protocol again.",
            folder.display()
        )
    } else {
        format!(
            "Check the permissions on {}, then open the Protocol again.",
            folder.display()
        )
    }
}

/// The sentence the panel shows when a refused read asks for `folder`.
#[must_use]
pub fn why_refused(folder: &Path) -> String {
    format!(
        "Brightfield needs permission to open {} so it can load this Protocol in full. Click Open \
         to allow access.",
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
/// `IO Error: Cannot open file "/a/b.csv": Operation not permitted`, the OS's
/// `/a/b.csv: Permission denied (os error 13)`, or arc's structured diagnostic where the `error:`
/// line names the path and an indented `cause:` line carries the refusal. The first refusal in the
/// text wins. `None` when the text names no refusal, or names one with no path in it.
#[must_use]
pub fn refusal_in_engine_text(text: &str) -> Option<PathBuf> {
    let lines: Vec<&str> = text.lines().collect();
    for (i, &line) in lines.iter().enumerate() {
        let Some(at) = REFUSED_WORDS.iter().filter_map(|w| line.find(w)).min() else {
            continue;
        };
        if let Some(path) = path_before(&line[..at]) {
            return Some(path);
        }
        if let Some(path) = path_in_diagnostic_block(&lines, i) {
            return Some(path);
        }
    }
    None
}

/// The path the text before a refusal's words names: the last quoted absolute path, else the
/// absolute path that ends at a `: `.
fn path_before(head: &str) -> Option<PathBuf> {
    if let Some(quoted) = quoted_absolute_path(head) {
        return Some(quoted);
    }
    let trimmed = head.trim_end().strip_suffix(':')?;
    unquoted_absolute_path(trimmed).map(PathBuf::from)
}

/// The path named by the `error:` or `warning:` diagnostic block that contains the indented
/// `refusal_line` (such as `  cause: Permission denied (os error 13)`). Walks back over indented
/// lines within the same diagnostic up to its non-indented header, stopping at blank lines or
/// non-diagnostic lines so an unrelated path earlier in the log is never blamed.
fn path_in_diagnostic_block(lines: &[&str], refusal_line: usize) -> Option<PathBuf> {
    if !lines[refusal_line].starts_with("  ") {
        return None;
    }
    let mut candidates = Vec::new();
    for &prev in lines[..refusal_line].iter().rev() {
        if prev.trim().is_empty() {
            return None;
        }
        if prev.starts_with("  ") {
            candidates.push(prev);
            continue;
        }
        if !is_diagnostic_header(prev) {
            return None;
        }
        candidates.push(prev);
        return candidates.into_iter().find_map(path_in_diagnostic_line);
    }
    None
}

fn is_diagnostic_header(line: &str) -> bool {
    line.starts_with("error:") || line.starts_with("Error:") || line.starts_with("warning:")
}

/// The absolute path named in an `error:`, `warning:`, or `cause:` line of a structured
/// diagnostic: a quoted absolute path if present, else an unquoted absolute path running to `: `,
/// to a known trailing clause, or to the end of the line.
fn path_in_diagnostic_line(line: &str) -> Option<PathBuf> {
    if let Some(quoted) = quoted_absolute_path(line) {
        return Some(quoted);
    }
    let trimmed = line.trim_end();
    let trimmed = trimmed
        .strip_suffix(" in arc's data folder")
        .unwrap_or(trimmed);
    let trimmed = trimmed
        .strip_suffix(" cannot be read")
        .and_then(|head| head.rsplit_once(" (from ").map(|(before, _)| before))
        .unwrap_or(trimmed);
    let path = unquoted_absolute_path(trimmed)?;
    let path = path
        .split_once(": ")
        .map_or(path, |(before, _)| before)
        .trim_end();
    is_absolute(path).then(|| PathBuf::from(path))
}

fn quoted_absolute_path(text: &str) -> Option<PathBuf> {
    for quote in ['"', '\''] {
        let parts: Vec<&str> = text.split(quote).collect();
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
    None
}

fn unquoted_absolute_path(text: &str) -> Option<&str> {
    text.match_indices(['/', '~']).find_map(|(i, _)| {
        let starts_token = i == 0
            || text[..i].ends_with(' ')
            || (text[..i].ends_with(':') && !text[i..].starts_with("//"));
        if !starts_token {
            return None;
        }
        let path = text[i..].trim();
        is_absolute(path).then_some(path)
    })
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
    fn structured_diagnostic_cause_names_the_header_path() {
        let log = "\
database: /tmp/db/unreadable_step.duckdb
warning: could not read models/02_silver.sql: Permission denied (os error 13) — treating as opaque step
error: failed to read /Users/x/Application Support/Brightfield/models/02_silver.sql
  cause: Permission denied (os error 13)";
        assert_eq!(
            refusal_in_engine_text(log),
            Some(PathBuf::from(
                "/Users/x/Application Support/Brightfield/models/02_silver.sql"
            ))
        );
    }

    #[test]
    fn structured_diagnostic_chained_causes_and_variants_name_the_path() {
        let chained = "\
error: step 'load_a' failed
  cause: failed to read /Users/x/p/models/01_load.sql: could not open
  cause: Permission denied (os error 13)";
        assert_eq!(
            refusal_in_engine_text(chained),
            Some(PathBuf::from("/Users/x/p/models/01_load.sql"))
        );

        let db_write = "\
error: database: could not write /Users/x/My Data/p.duckdb in arc's data folder
  cause: Permission denied (os error 13)";
        assert_eq!(
            refusal_in_engine_text(db_write),
            Some(PathBuf::from("/Users/x/My Data/p.duckdb"))
        );

        let quoted = "\
error: declared output '/Users/x/My Data/out.parquet' cannot be recorded
  cause: Operation not permitted (os error 1)";
        assert_eq!(
            refusal_in_engine_text(quoted),
            Some(PathBuf::from("/Users/x/My Data/out.parquet"))
        );

        let history = "\
error: the measure history /Users/x/My Data/h.jsonl (from ARC_HISTORY) cannot be read
  cause: Permission denied (os error 13)";
        assert_eq!(
            refusal_in_engine_text(history),
            Some(PathBuf::from("/Users/x/My Data/h.jsonl"))
        );
    }

    #[test]
    fn structured_diagnostic_does_not_blame_unrelated_lines_or_urls() {
        assert_eq!(
            refusal_in_engine_text("database: /tmp/a.duckdb\n  cause: Permission denied"),
            None,
            "a non-diagnostic header is never blamed"
        );
        assert_eq!(
            refusal_in_engine_text(
                "error: failed to read /tmp/a.sql\n  cause: No such file\n\nhint: check\n      Permission denied"
            ),
            None,
            "a hint block after a blank line does not cross into an earlier error"
        );
        assert_eq!(
            refusal_in_engine_text(
                "error: registry: failed to fetch index from https://example.com/index.json\n  cause: Permission denied"
            ),
            None,
            "a URL is not mistaken for a filesystem path"
        );
        assert_eq!(
            refusal_in_engine_text(
                "error: failed to read models/01.sql\n  cause: Permission denied (os error 13)"
            ),
            None,
            "a relative path in an error header is not returned as an absolute path"
        );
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
        assert!(read.sentence().contains("shown without it"));
    }

    #[test]
    fn a_sentence_that_opens_with_the_system_uses_its_sentence_start_name() {
        assert_eq!(system_at_start(true), "macOS");
        assert_eq!(system_at_start(false), "Your system");
        assert_eq!(
            SYSTEM_AT_START,
            system_at_start(cfg!(target_os = "macos")),
            "this build uses its own platform's name"
        );
        for during in [
            RefusedDuring::ModelRead,
            RefusedDuring::SourceRead,
            RefusedDuring::Write,
            RefusedDuring::Run,
            RefusedDuring::Open,
        ] {
            let said = Refusal {
                path: PathBuf::from("/p/models/t.sql"),
                during,
            }
            .sentence();
            assert!(
                said.starts_with(&format!(
                    "{SYSTEM_AT_START} blocked access to /p/models/t.sql, so "
                )),
                "{during:?}: {said}"
            );
        }
    }

    #[test]
    fn refusal_copy_has_no_sandbox_or_refusal_jargon() {
        let folder = Path::new("/p/models");
        let mut said = vec![
            why_refused(folder),
            needs_access_remedy(folder),
            covered_folder_remedy(folder),
            full_edition_remedy(folder, true),
            full_edition_remedy(folder, false),
        ];
        for during in [
            RefusedDuring::ModelRead,
            RefusedDuring::SourceRead,
            RefusedDuring::Write,
            RefusedDuring::Run,
            RefusedDuring::Open,
            RefusedDuring::StepFile,
        ] {
            said.push(
                Refusal {
                    path: PathBuf::from("/p/models/t.sql"),
                    during,
                }
                .sentence(),
            );
        }
        for sentence in &said {
            let lower = sentence.to_lowercase();
            for jargon in ["grant", "refused", "bookmark", "sandbox"] {
                assert!(!lower.contains(jargon), "{jargon:?} in {sentence:?}");
            }
            assert!(
                !sentence.contains('\u{2014}') && !sentence.contains('\u{2013}'),
                "a dash in {sentence:?}"
            );
            assert!(
                sentence.starts_with(|c: char| c.is_uppercase()) || sentence.starts_with("macOS"),
                "sentence case: {sentence:?}"
            );
        }
    }

    #[test]
    fn a_covered_folder_is_told_to_check_permissions_not_to_allow_access() {
        let covered = covered_folder_remedy(Path::new("/p/models"));
        assert!(
            covered.contains("Check the file's permissions"),
            "{covered}"
        );
        assert!(!covered.contains("Allow access"), "{covered}");
        let needed = needs_access_remedy(Path::new("/p/models"));
        assert_eq!(needed, "Allow access to /p/models, then try again.");
    }

    #[test]
    fn the_full_edition_names_system_settings_only_on_a_mac() {
        let folder = Path::new("/p/models");
        assert!(full_edition_remedy(folder, true).contains("System Settings > Privacy & Security"));
        let elsewhere = full_edition_remedy(folder, false);
        assert!(!elsewhere.contains("System Settings"), "{elsewhere}");
        assert!(
            elsewhere.contains("Check the permissions on /p/models"),
            "{elsewhere}"
        );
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
