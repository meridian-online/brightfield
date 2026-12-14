//! **Renaming a chart or a dashboard.** A saved chart is the file
//! `charts/<name>.yaml` and a saved dashboard `dashboards/<name>.yaml` in the
//! Protocol's folder, so a rename is the file's: [`rename_chart`] moves it to
//! the new name and, for a chart, rewrites each `chart: <name>` entry of the
//! dashboards that arrange it, so they go on reading it. A draft has no file
//! yet, and its rename is its name alone ([`checked_name`]).
//!
//! A name is refused, with a sentence, when nothing is left of it once it is
//! made a file name, when a file of its folder has it already, and, for a
//! dashboard, when it is a table's or view's name, ignoring case: that file
//! is read as the table's own saved dashboard, which a later Save of the table
//! would write over.

use std::path::{Path, PathBuf};

use brightfield_model::panel_capture::{filename_slug, DASHBOARDS_DIR};
use brightfield_protocol::HistoryStore;

use crate::draft::DraftKind;

/// **The name `to` is kept under**, as a file name, for a chart or dashboard
/// of `kind` now named `from` in the Protocol folder `dir`, whose tabular
/// nodes are labelled `tables`.
///
/// # Errors
///
/// A sentence saying why the name is refused: nothing is left of it as a file
/// name, a file of the kind's folder has it, or, for a dashboard, it is a
/// table's or view's name.
pub fn checked_name(
    dir: &Path,
    tables: &[&str],
    kind: DraftKind,
    from: &str,
    to: &str,
) -> Result<String, String> {
    let to = to.trim();
    if !to.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(format!(
            "{to:?} has no letter or digit to name a file with: choose another name."
        ));
    }
    let name = filename_slug(to);
    let folder = kind.folder();
    if name != from && taken(&dir.join(folder), from, &name) {
        return Err(format!(
            "{folder}/ already holds {name}.yaml: choose another name."
        ));
    }
    // A table's own dashboard is saved under its name made a file name, so
    // that is the name compared.
    if kind == DraftKind::Dashboard
        && tables
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&name) || filename_slug(t).eq_ignore_ascii_case(&name))
    {
        return Err(format!(
            "{name} is the name of a table, whose own dashboard it would be read as: choose \
             another name."
        ));
    }
    Ok(name)
}

/// What a rename did: the file the chart is kept in now, a sentence for
/// each dashboard that still names it by its old name, and why its version
/// history could not follow if moving the history failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    /// The chart's file under its new name.
    pub file: PathBuf,
    /// A sentence for each dashboard that could not be made to follow: one
    /// that could not be read or written, or that still names the old name
    /// in a form the rewrite does not reach.
    pub unfollowed: Vec<String>,
    /// Why the chart's version history could not be moved to the new path, if
    /// moving it failed. The chart itself is still renamed.
    pub history_warning: Option<String>,
}

/// Whether a file of `folder` other than `from`'s holds the name `name`. A
/// name that changes only the case of `from` is `from`'s own file to a file
/// system that folds case, as the Mac's does, so it is taken only when the
/// folder lists a file of exactly that name, as one that keeps case may.
fn taken(folder: &Path, from: &str, name: &str) -> bool {
    let file = format!("{name}.yaml");
    if !folder.join(&file).exists() {
        return false;
    }
    if !name.eq_ignore_ascii_case(from) {
        return true;
    }
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_str() == Some(file.as_str()))
}

/// **Rename the chart or dashboard `from`, of `kind`, in the Protocol folder
/// `dir` to `to`**, and answer what it did. `tables` are the labels of the
/// Protocol's tabular nodes.
///
/// The file is moved to the new name ([`checked_name`]), and its version
/// history (local snapshots in `history` when given, plus matching entries in
/// the Protocol's version log) moves to the new path; if moving the history
/// fails, the reason is returned in [`Renamed::history_warning`] and the chart
/// is still renamed. For a chart, each `chart: <from>` entry of the folder's
/// `dashboards/*.yaml` is rewritten to the new name, a line at a time, so the
/// rest of each dashboard's text is left as it was; a dashboard naming no such
/// chart is not written. Each dashboard is then read again, and one that still
/// names the old chart, or cannot be read or written, is named in
/// [`Renamed::unfollowed`], and the chart is still renamed
/// (`an_entry_with_a_comment_follows_and_a_flow_entry_is_named`).
///
/// # Errors
///
/// [`checked_name`]'s sentence, a file `from` names that is not there, and a
/// move that fails, each before the chart's file is moved.
pub fn rename_chart(
    dir: &Path,
    tables: &[&str],
    kind: DraftKind,
    from: &str,
    to: &str,
    history: Option<&HistoryStore>,
) -> Result<Renamed, String> {
    let name = checked_name(dir, tables, kind, from, to)?;
    let folder = dir.join(kind.folder());
    let old = folder.join(format!("{from}.yaml"));
    let new = folder.join(format!("{name}.yaml"));
    if !old.is_file() {
        return Err(format!("{} is not there to rename.", old.display()));
    }
    if name == from {
        return Ok(Renamed {
            file: new,
            unfollowed: Vec::new(),
            history_warning: None,
        });
    }
    std::fs::rename(&old, &new)
        .map_err(|e| format!("{} could not be renamed: {e}", old.display()))?;
    let history_warning = brightfield_protocol::move_file_versions(history, &old, &new)
        .err()
        .map(|e| e.to_string());
    let unfollowed = if kind == DraftKind::Chart {
        rewrite_dashboards(&dir.join(DASHBOARDS_DIR), from, &name)
    } else {
        Vec::new()
    };
    Ok(Renamed {
        file: new,
        unfollowed,
        history_warning,
    })
}

/// Rewrite each `chart: <from>` entry of the dashboards in `dashboards` to
/// `chart: <to>`, and answer a sentence for each dashboard that does not
/// follow.
fn rewrite_dashboards(dashboards: &Path, from: &str, to: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dashboards) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    files.sort();
    let mut unfollowed = Vec::new();
    for file in files {
        let shown = file.file_name().map_or_else(
            || file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) => {
                unfollowed.push(format!(
                    "{shown} could not be read, so it may still name {from}: {e}"
                ));
                continue;
            }
        };
        let text = match renamed_entries(&text, from, to) {
            Some(renamed) => match std::fs::write(&file, &renamed) {
                Ok(()) => renamed,
                Err(e) => {
                    unfollowed.push(format!(
                        "{shown} could not be written, so it still names {from}: {e}"
                    ));
                    continue;
                }
            },
            None => text,
        };
        if serde_yaml::from_str::<serde_yaml::Value>(&text).is_err() {
            unfollowed.push(format!(
                "{shown} does not read as YAML, so it may still name {from}."
            ));
        } else if crate::dashboard_file::chart_names(&text)
            .iter()
            .any(|n| n == from)
        {
            unfollowed.push(format!(
                "{shown} still names {from}: change it to {to} by hand."
            ));
        }
    }
    unfollowed
}

/// `text` with each line whose entry is `chart: <from>`, the name bare or
/// quoted and the entry perhaps a list item, naming `to` instead; `None` when
/// no line does.
fn renamed_entries(text: &str, from: &str, to: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches(['\n', '\r']);
            let ending = &line[body.len()..];
            let indent = body.len() - body.trim_start().len();
            let rest = &body[indent..];
            let (item, entry) = match rest.strip_prefix("- ") {
                Some(entry) => ("- ", entry.trim_start()),
                None => ("", rest),
            };
            let Some(value) = entry.strip_prefix("chart:") else {
                return line.to_string();
            };
            // A comment after the name stays where it was.
            let (value, comment) = match value.find(" #") {
                Some(at) => {
                    let name = value[..at].trim_end();
                    (name, &value[name.len()..])
                }
                None => (value, ""),
            };
            let value = value.trim();
            let named = [from.to_string(), format!("'{from}'"), format!("\"{from}\"")];
            if !named.iter().any(|n| n == value) {
                return line.to_string();
            }
            changed = true;
            let quoted = serde_yaml::to_string(&serde_yaml::Value::from(to))
                .map_or_else(|_| to.to_string(), |s| s.trim_end().to_string());
            format!("{}{item}chart: {quoted}{comment}{ending}", &body[..indent])
        })
        .collect();
    changed.then(|| lines.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DASHBOARD: &str = "# a page of two charts\nvconcat:\n  - chart: a\n  - chart: b\n";

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a folder");
        for sub in ["charts", "dashboards"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("a folder");
        }
        std::fs::write(dir.path().join("charts/a.yaml"), "plot: []\n").expect("a");
        std::fs::write(dir.path().join("charts/b.yaml"), "plot: []\n").expect("b");
        std::fs::write(dir.path().join("dashboards/page.yaml"), DASHBOARD).expect("page");
        std::fs::write(
            dir.path().join("dashboards/other.yaml"),
            "hconcat:\n  - chart: b\n",
        )
        .expect("other");
        dir
    }

    #[test]
    fn renaming_a_chart_rewrites_the_dashboards_naming_it_and_nothing_else() {
        let dir = folder();
        let other = std::fs::metadata(dir.path().join("dashboards/other.yaml"))
            .and_then(|m| m.modified())
            .expect("a time");
        let renamed = rename_chart(
            dir.path(),
            &["prices"],
            DraftKind::Chart,
            "a",
            "Price spread",
            None,
        )
        .expect("the rename");
        assert!(renamed.unfollowed.is_empty(), "{:?}", renamed.unfollowed);
        let file = renamed.file;
        assert_eq!(file, dir.path().join("charts/Price_spread.yaml"));
        assert!(file.is_file());
        assert!(!dir.path().join("charts/a.yaml").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dashboards/page.yaml")).expect("page"),
            "# a page of two charts\nvconcat:\n  - chart: Price_spread\n  - chart: b\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dashboards/other.yaml")).expect("other"),
            "hconcat:\n  - chart: b\n"
        );
        let after = std::fs::metadata(dir.path().join("dashboards/other.yaml"))
            .and_then(|m| m.modified())
            .expect("a time");
        assert_eq!(other, after, "a dashboard naming no such chart was written");
    }

    #[test]
    fn a_name_taken_in_the_folder_is_refused_with_a_sentence() {
        let dir = folder();
        let refused = rename_chart(dir.path(), &[], DraftKind::Chart, "a", "b", None)
            .expect_err("b is taken");
        assert!(refused.contains("already holds b.yaml"), "{refused}");
        assert!(dir.path().join("charts/a.yaml").is_file(), "a was moved");
        let refused = rename_chart(dir.path(), &[], DraftKind::Chart, "a", " ?! ", None)
            .expect_err("nothing left");
        assert!(refused.contains("no letter or digit"), "{refused}");
    }

    #[test]
    fn a_dashboard_renamed_to_its_tables_name_is_refused_before_that_table_is_saved() {
        let dir = folder();
        assert!(
            !dir.path().join("dashboards/prices.yaml").exists(),
            "the table's own dashboard is not saved yet"
        );
        let refused = rename_chart(
            dir.path(),
            &["Prices"],
            DraftKind::Dashboard,
            "page",
            "prices",
            None,
        )
        .expect_err("a table's name");
        assert!(refused.contains("name of a table"), "{refused}");
        assert!(dir.path().join("dashboards/page.yaml").is_file());
        // A chart may share a table's name: it is not read as the table's page.
        assert!(checked_name(dir.path(), &["prices"], DraftKind::Chart, "a", "prices").is_ok());
    }

    #[test]
    fn a_name_changed_only_in_case_is_no_clash() {
        let dir = folder();
        assert_eq!(
            checked_name(dir.path(), &[], DraftKind::Chart, "a", "A"),
            Ok("A".to_string())
        );
    }

    #[test]
    fn a_case_only_rename_never_writes_over_another_file() {
        let dir = folder();
        std::fs::write(dir.path().join("charts/A.yaml"), "plot: [other]\n").expect("A");
        let listed = std::fs::read_dir(dir.path().join("charts"))
            .expect("the folder")
            .count();
        let renamed = rename_chart(dir.path(), &[], DraftKind::Chart, "a", "A", None);
        if listed == 3 {
            // a.yaml, A.yaml and b.yaml are three files: A is taken.
            let refused = renamed.expect_err("A.yaml is another chart");
            assert!(refused.contains("already holds A.yaml"), "{refused}");
            assert_eq!(
                std::fs::read_to_string(dir.path().join("charts/A.yaml")).expect("A"),
                "plot: [other]\n"
            );
            assert!(dir.path().join("charts/a.yaml").is_file());
        } else {
            // The file system folds case: A.yaml was a.yaml all along.
            let renamed = renamed.expect("a case-only rename");
            assert_eq!(renamed.file, dir.path().join("charts/A.yaml"));
        }
    }

    #[test]
    fn a_dashboard_named_as_a_tables_file_name_is_refused() {
        let dir = folder();
        let refused = checked_name(
            dir.path(),
            &["price bands"],
            DraftKind::Dashboard,
            "page",
            "price_bands",
        )
        .expect_err("the table's own dashboard is saved as price_bands");
        assert!(refused.contains("name of a table"), "{refused}");
    }

    #[test]
    fn an_entry_with_a_comment_follows_and_a_flow_entry_is_named() {
        let dir = folder();
        std::fs::write(
            dir.path().join("dashboards/page.yaml"),
            "vconcat:\n  - chart: a  # the spread\n",
        )
        .expect("page");
        std::fs::write(
            dir.path().join("dashboards/flow.yaml"),
            "vconcat: [{chart: a}]\n",
        )
        .expect("flow");
        let renamed =
            rename_chart(dir.path(), &[], DraftKind::Chart, "a", "c", None).expect("the rename");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dashboards/page.yaml")).expect("page"),
            "vconcat:\n  - chart: c  # the spread\n"
        );
        assert_eq!(renamed.unfollowed.len(), 1, "{:?}", renamed.unfollowed);
        assert!(
            renamed.unfollowed[0].starts_with("flow.yaml still names a"),
            "{:?}",
            renamed.unfollowed
        );
        assert!(
            dir.path().join("charts/c.yaml").is_file(),
            "the chart was not renamed"
        );
    }

    #[test]
    fn a_quoted_entry_is_renamed_and_keeps_its_place() {
        let text = "vconcat:\n  - chart: 'a'\n  - hconcat:\n      - chart: \"a\"\n";
        assert_eq!(
            renamed_entries(text, "a", "c").as_deref(),
            Some("vconcat:\n  - chart: c\n  - hconcat:\n      - chart: c\n")
        );
        assert_eq!(renamed_entries(text, "z", "c"), None);
    }
}
