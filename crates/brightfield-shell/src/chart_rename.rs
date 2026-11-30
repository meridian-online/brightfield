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
    if name != from && dir.join(folder).join(format!("{name}.yaml")).exists() {
        return Err(format!(
            "{folder}/ already holds {name}.yaml: choose another name."
        ));
    }
    if kind == DraftKind::Dashboard && tables.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        return Err(format!(
            "{name} is the name of a table, whose own dashboard it would be read as: choose \
             another name."
        ));
    }
    Ok(name)
}

/// **Rename the chart or dashboard `from`, of `kind`, in the Protocol folder
/// `dir` to `to`**, and answer the file it is kept in now. `tables` are the
/// labels of the Protocol's tabular nodes.
///
/// The file is moved to the new name ([`checked_name`]). For a chart, each
/// `chart: <from>` entry of the folder's `dashboards/*.yaml` is rewritten to
/// the new name, a line at a time, so the rest of each dashboard's text is
/// left as it was; a dashboard naming no such chart is not written.
///
/// # Errors
///
/// [`checked_name`]'s sentence, a file `from` names that is not there, and a
/// move or a write that fails. A dashboard that could not be rewritten is
/// named, with the chart already renamed.
pub fn rename_chart(
    dir: &Path,
    tables: &[&str],
    kind: DraftKind,
    from: &str,
    to: &str,
) -> Result<PathBuf, String> {
    let name = checked_name(dir, tables, kind, from, to)?;
    let folder = dir.join(kind.folder());
    let old = folder.join(format!("{from}.yaml"));
    let new = folder.join(format!("{name}.yaml"));
    if !old.is_file() {
        return Err(format!("{} is not there to rename.", old.display()));
    }
    if name == from {
        return Ok(new);
    }
    std::fs::rename(&old, &new)
        .map_err(|e| format!("{} could not be renamed: {e}", old.display()))?;
    if kind == DraftKind::Chart {
        rewrite_dashboards(&dir.join(DASHBOARDS_DIR), from, &name)?;
    }
    Ok(new)
}

/// Rewrite each `chart: <from>` entry of the dashboards in `dashboards` to
/// `chart: <to>`.
fn rewrite_dashboards(dashboards: &Path, from: &str, to: &str) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dashboards) else {
        return Ok(());
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    files.sort();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if let Some(renamed) = renamed_entries(&text, from, to) {
            std::fs::write(&file, renamed).map_err(|e| {
                format!(
                    "the chart was renamed, but {} could not be written: {e}",
                    file.display()
                )
            })?;
        }
    }
    Ok(())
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
            let value = value.trim();
            let named = [from.to_string(), format!("'{from}'"), format!("\"{from}\"")];
            if !named.iter().any(|n| n == value) {
                return line.to_string();
            }
            changed = true;
            let quoted = serde_yaml::to_string(&serde_yaml::Value::from(to))
                .map_or_else(|_| to.to_string(), |s| s.trim_end().to_string());
            format!("{}{item}chart: {quoted}{ending}", &body[..indent])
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
        let file = rename_chart(
            dir.path(),
            &["prices"],
            DraftKind::Chart,
            "a",
            "Price spread",
        )
        .expect("the rename");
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
        let refused =
            rename_chart(dir.path(), &[], DraftKind::Chart, "a", "b").expect_err("b is taken");
        assert!(refused.contains("already holds b.yaml"), "{refused}");
        assert!(dir.path().join("charts/a.yaml").is_file(), "a was moved");
        let refused =
            rename_chart(dir.path(), &[], DraftKind::Chart, "a", " ?! ").expect_err("nothing left");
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
        )
        .expect_err("a table's name");
        assert!(refused.contains("name of a table"), "{refused}");
        assert!(dir.path().join("dashboards/page.yaml").is_file());
        // A chart may share a table's name: it is not read as the table's page.
        assert!(checked_name(dir.path(), &["prices"], DraftKind::Chart, "a", "prices").is_ok());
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
