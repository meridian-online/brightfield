//! **Adding a saved chart to a dashboard.** A dashboard arranges saved charts
//! by name, one `chart: <name>` layout entry each ([`crate::dashboard_file`]),
//! so adding a chart is writing one such entry into the dashboard's file.
//!
//! The chart goes on a row of its own at the foot of the page. A dashboard
//! whose top level is a `vconcat:` list written one item to a line takes the
//! entry as that list's last item, and nothing else in its text moves. Any
//! other dashboard (a row of plots under `hconcat:`, a single plot, a flow
//! list) has its layout keys moved, as they were written, into the first item
//! of a new top-level `vconcat:`, and the chart is its second. Its `meta:`,
//! `data:`, `params:`, `config:` and `plotDefaults:` stay where they were, and
//! so does a comment at the left margin, unless the layout's lines go on after
//! it, when it moves with them. Either way the text written is read back
//! and compared with the dashboard it should be, and a text that does not
//! read so is refused rather than written.
//!
//! A chart's own `params:` join the dashboard's when it is drawn, and a name
//! the dashboard already holds is the dashboard's, so a chart that names a
//! dashboard's selection or control by the same name answers to it. Nothing
//! is written for that here.

use std::path::{Path, PathBuf};

use brightfield_model::panel_capture::{filename_slug, DASHBOARDS_DIR};
use brightfield_protocol::{ChartVersions, HistoryStore};
use serde_yaml::{Mapping, Value};

use crate::draft::DraftKind;

/// The top-level keys of a dashboard file that describe the file rather than
/// its layout, and stay where they are when the layout is wrapped.
const FILE_KEYS: [&str; 5] = ["meta", "data", "params", "config", "plotDefaults"];

/// The top-level key the chart's row is added under.
const ROWS_KEY: &str = "vconcat";

/// Whether the dashboard file named `name` is a table's own page: the file
/// Save writes for the table the Protocol opened as, under the table's name,
/// which a later Save of that table writes over. `tables` are the labels of the
/// Protocol's tabular nodes, compared as a dashboard's name is compared with
/// them ([`crate::chart_rename::checked_name`]).
#[must_use]
pub fn is_a_tables_own(name: &str, tables: &[&str]) -> bool {
    tables
        .iter()
        .any(|t| t.eq_ignore_ascii_case(name) || filename_slug(t).eq_ignore_ascii_case(name))
}

/// **The saved dashboards of the Protocol folder `dir` a chart can be added
/// to**: the name of each `dashboards/<name>.yaml`, sorted, leaving out a
/// table's own page ([`is_a_tables_own`]). `tables` are the labels of the
/// Protocol's tabular nodes.
#[must_use]
pub fn dashboards_in(dir: &Path, tables: &[&str]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir.join(DASHBOARDS_DIR)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "yaml"))
        .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .filter(|name| !is_a_tables_own(name, tables))
        .collect();
    names.sort();
    names
}

/// **`text`, a dashboard named `dashboard`, with the saved chart `chart` on a
/// row of its own at the foot of its page.** See the module docs for where the
/// entry is written.
///
/// # Errors
///
/// A sentence saying why: the text is not a YAML mapping, the dashboard
/// already arranges the chart, or the entry could not be written so that the
/// text reads back as the dashboard with the chart added.
pub fn with_chart(text: &str, dashboard: &str, chart: &str) -> Result<String, String> {
    let doc: Value = serde_yaml::from_str(text)
        .map_err(|e| format!("{dashboard} does not read as YAML: {e}"))?;
    let Some(root) = doc.as_mapping() else {
        return Err(format!(
            "{dashboard} is not a dashboard Brightfield can add to."
        ));
    };
    if crate::dashboard_file::chart_names(text)
        .iter()
        .any(|n| n == chart)
    {
        return Err(format!("{dashboard} already arranges {chart}."));
    }
    let name = quoted(chart);
    let entry = Value::Mapping(Mapping::from_iter([(
        Value::from("chart"),
        Value::from(chart),
    )]));
    let (written, expected) = match appended(text, &name) {
        Some(written) => {
            let mut expected = root.clone();
            if let Some(rows) = expected.get_mut(ROWS_KEY).and_then(Value::as_sequence_mut) {
                rows.push(entry);
            }
            (written, expected)
        }
        None => {
            let mut expected = Mapping::new();
            let mut layout = Mapping::new();
            for (key, value) in root {
                if key.as_str().is_some_and(|k| FILE_KEYS.contains(&k)) {
                    expected.insert(key.clone(), value.clone());
                } else {
                    layout.insert(key.clone(), value.clone());
                }
            }
            let mut rows = Vec::new();
            if !layout.is_empty() {
                rows.push(Value::Mapping(layout));
            }
            rows.push(entry);
            expected.insert(Value::from(ROWS_KEY), Value::Sequence(rows));
            (wrapped(text, &name), expected)
        }
    };
    match serde_yaml::from_str::<Value>(&written) {
        Ok(Value::Mapping(read)) if read == expected => Ok(written),
        _ => Err(format!(
            "{dashboard} is laid out in a way Brightfield cannot add a row to: add \
             `- chart: {chart}` to its layout by hand."
        )),
    }
}

/// The chart's name as a YAML scalar on one line, quoted when it needs to be.
fn quoted(chart: &str) -> String {
    serde_yaml::to_string(&Value::from(chart))
        .map_or_else(|_| chart.to_string(), |s| s.trim_end().to_string())
}

/// The lines of `text`, each with its line ending.
fn lines_of(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// A line's indent, in spaces.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Whether a line holds nothing but whitespace.
fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// `line` with a line ending, so a line written after it starts on its own.
fn ended(line: &str) -> String {
    if line.ends_with('\n') {
        line.to_string()
    } else {
        format!("{line}\n")
    }
}

/// `text` with `- chart: <name>` added as the last item of its top-level
/// `vconcat:`, when that is a list written one item to a line; `None`
/// otherwise.
fn appended(text: &str, name: &str) -> Option<String> {
    let lines = lines_of(text);
    let key = lines.iter().position(|line| {
        let Some(rest) = line.strip_prefix("vconcat:") else {
            return false;
        };
        let rest = rest.trim();
        rest.is_empty() || rest.starts_with('#')
    })?;
    // The list's items are the lines after the key down to the next line
    // written at the left margin that is not an item of a list there.
    let mut item_indent = None;
    let mut last = key;
    for (at, line) in lines.iter().enumerate().skip(key + 1) {
        if blank(line) {
            continue;
        }
        let body = line.trim_start_matches(' ');
        let at_margin = indent(line) == 0;
        if body.starts_with('#') {
            if at_margin && !layout_goes_on(&lines[at + 1..]) {
                break;
            }
            continue;
        }
        if at_margin && !body.starts_with('-') {
            break;
        }
        if item_indent.is_none() {
            if !(body.starts_with("- ") || body.trim_end() == "-") {
                return None;
            }
            item_indent = Some(indent(line));
        }
        last = at;
    }
    let item_indent = item_indent?;
    let mut out = String::with_capacity(text.len() + name.len() + 16);
    for (at, line) in lines.iter().enumerate() {
        if at == last {
            out.push_str(&ended(line));
            out.push_str(&format!("{}- chart: {name}\n", " ".repeat(item_indent)));
        } else {
            out.push_str(line);
        }
    }
    Some(out)
}

/// Whether the first line of `rest` that is neither blank nor a comment is
/// indented or a list item at the margin: one that goes on with the key whose
/// lines a comment at the margin stands among.
fn layout_goes_on(rest: &[&str]) -> bool {
    rest.iter()
        .find(|line| !blank(line) && !line.trim_start().starts_with('#'))
        .is_some_and(|line| indent(line) > 0 || line.starts_with('-'))
}

/// `text` with its layout keys moved, as written, into the first item of a
/// new top-level `vconcat:` whose second item is `- chart: <name>`. A line at
/// the left margin that starts a key begins that key's lines, which run on
/// over blank and indented lines and list items written at the margin.
fn wrapped(text: &str, name: &str) -> String {
    let lines = lines_of(text);
    let mut kept = String::with_capacity(text.len());
    let mut moved: Vec<&str> = Vec::new();
    let mut moving = false;
    for (at, line) in lines.iter().copied().enumerate() {
        let body = line.trim_end_matches(['\n', '\r']);
        let starts_key = indent(line) == 0
            && !blank(line)
            && !body.starts_with(['#', '-', ' '])
            && !body.starts_with("...")
            && body.contains(':');
        if starts_key {
            let key = body.split(':').next().unwrap_or_default().trim();
            moving = !FILE_KEYS.contains(&key);
        } else if indent(line) == 0 && !blank(line) && !body.starts_with('-') {
            // A comment at the margin among a key's lines goes with them; one
            // after them, or a document marker, stays where it is.
            if !(body.starts_with('#') && layout_goes_on(&lines[at + 1..])) {
                moving = false;
            }
        }
        if moving {
            moved.push(line);
        } else {
            kept.push_str(line);
        }
    }
    while moved.last().is_some_and(|line| blank(line)) {
        moved.pop();
    }
    let mut out = kept;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("vconcat:\n");
    for (at, line) in moved.iter().enumerate() {
        let line = ended(line);
        if at == 0 {
            out.push_str("  - ");
            out.push_str(&line);
        } else if blank(&line) {
            out.push('\n');
        } else {
            out.push_str("    ");
            out.push_str(&line);
        }
    }
    out.push_str(&format!("  - chart: {name}\n"));
    out
}

/// What [`add_to_dashboard`] wrote, and whether its version history kept the
/// text it replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// The dashboard's file.
    pub file: PathBuf,
    /// Why the dashboard's versions could not be recorded, when they could
    /// not. The chart is still added.
    pub history_warning: Option<String>,
}

/// **Add the saved chart `chart` to the dashboard `dashboard` of the Protocol
/// folder `dir`**, whose tabular nodes are labelled `tables`: its file `dashboards/<dashboard>.yaml` is written with the
/// chart's entry ([`with_chart`]). The text it held is kept as a version of
/// the file in `history` first, when given, as a Save keeps it, so the add can
/// be stepped back from the dashboard's Versions.
///
/// # Errors
///
/// A sentence saying why: the dashboard is a table's own page
/// ([`is_a_tables_own`]), the file cannot be read, [`with_chart`] refuses it,
/// or the file cannot be written.
pub fn add_to_dashboard(
    dir: &Path,
    tables: &[&str],
    dashboard: &str,
    chart: &str,
    history: Option<&HistoryStore>,
) -> Result<Added, String> {
    if is_a_tables_own(dashboard, tables) {
        return Err(format!(
            "{dashboard} is a table's own dashboard, which a Save of the table writes over: \
             choose another dashboard."
        ));
    }
    let file = dir.join(DASHBOARDS_DIR).join(format!("{dashboard}.yaml"));
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{dashboard} could not be read: {e}"))?;
    let written = with_chart(&text, dashboard, chart)?;
    let versions = history.map(|store| ChartVersions::begin(store, &file, Some(&text)));
    brightfield_model::spec_save::save_spec_atomic(&written, &file)
        .map_err(|e| format!("{dashboard} could not be written: {e}"))?;
    let history_warning = versions
        .and_then(|versions| versions.finish(&written).err())
        .map(|e| e.to_string());
    Ok(Added {
        file,
        history_warning,
    })
}

/// **Start a new dashboard arranging the saved chart `chart`** in the Protocol
/// folder `dir`, whose tabular nodes are labelled `tables`, and answer its
/// name. It is named `<chart>_dashboard`, with `_2`, `_3` and so on added
/// until no dashboard file and no table or view has the name, as a draft
/// dashboard's name is chosen.
///
/// # Errors
///
/// A sentence saying why the file could not be written.
pub fn new_dashboard(
    dir: &Path,
    tables: &[&str],
    chart: &str,
    history: Option<&HistoryStore>,
) -> Result<Added, String> {
    let base = filename_slug(&format!("{chart}_dashboard"));
    let name = (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}_{n}")
            }
        })
        .find(|name| {
            crate::chart_rename::checked_name(dir, tables, DraftKind::Dashboard, "", name)
                .is_ok_and(|checked| checked == *name)
        })
        .unwrap_or(base);
    let folder = dir.join(DASHBOARDS_DIR);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("{} could not be made: {e}", folder.display()))?;
    let file = folder.join(format!("{name}.yaml"));
    let text = format!("vconcat:\n  - chart: {}\n", quoted(chart));
    let versions = history.map(|store| ChartVersions::begin(store, &file, None));
    // A file that appeared since the name was chosen is not written over.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .map_err(|e| format!("{name} could not be written: {e}"))?;
    let history_warning = versions
        .and_then(|versions| versions.finish(&text).err())
        .map(|e| e.to_string());
    Ok(Added {
        file,
        history_warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Value {
        serde_yaml::from_str(text).expect("reads")
    }

    #[test]
    fn a_rows_dashboard_takes_the_chart_as_its_last_row_and_keeps_its_text() {
        let text = "# two charts\nvconcat:\n  - chart: a   # first\n  - chart: b\n\n# the end\n";
        let written = with_chart(text, "d", "c").expect("adds");
        assert_eq!(
            written,
            "# two charts\nvconcat:\n  - chart: a   # first\n  - chart: b\n  - chart: c\n\n# the end\n"
        );
    }

    #[test]
    fn a_rows_list_at_the_margin_keeps_its_indent() {
        let text = "data:\n  t: { file: t.csv }\nvconcat:\n- chart: a\n- plot: [{mark: dot, data: {from: t}, x: x, y: y}]\n  width: 100\nwidth: 400\n";
        let written = with_chart(text, "d", "c").expect("adds");
        assert!(
            written.contains("  width: 100\n- chart: c\nwidth: 400\n"),
            "{written}"
        );
    }

    #[test]
    fn a_file_with_no_final_line_ending_takes_the_row_on_its_own_line() {
        let written = with_chart("vconcat:\n  - chart: a", "d", "b").expect("adds");
        assert_eq!(written, "vconcat:\n  - chart: a\n  - chart: b\n");
    }

    #[test]
    fn a_row_of_plots_is_wrapped_into_the_first_row_and_its_data_stays() {
        let text = "# kept\ndata:\n  t: { file: t.csv }\nparams:\n  brush: { select: crossfilter }\nhconcat:\n  - chart: a\n  - plot:\n      - mark: dot\n        data: { from: t }\n        x: x\n        y: y\n    width: 300   # wide\n";
        let written = with_chart(text, "d", "c").expect("adds");
        assert_eq!(
            written,
            "# kept\ndata:\n  t: { file: t.csv }\nparams:\n  brush: { select: crossfilter }\nvconcat:\n  - hconcat:\n      - chart: a\n      - plot:\n          - mark: dot\n            data: { from: t }\n            x: x\n            y: y\n        width: 300   # wide\n  - chart: c\n"
        );
    }

    #[test]
    fn a_single_plot_becomes_the_first_row() {
        let text = "plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\nwidth: 300\nheight: 200\n";
        let written = with_chart(text, "d", "c").expect("adds");
        let doc = read(&written);
        let rows = doc["vconcat"].as_sequence().expect("rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["width"], Value::from(300));
        assert_eq!(rows[0]["plot"][0]["mark"], Value::from("dot"));
        assert_eq!(rows[1]["chart"], Value::from("c"));
    }

    #[test]
    fn a_flow_rows_list_is_wrapped() {
        let text = "vconcat: [ {chart: a} ]\n";
        let written = with_chart(text, "d", "b").expect("adds");
        assert_eq!(
            read(&written),
            read("vconcat:\n  - vconcat: [ {chart: a} ]\n  - chart: b\n")
        );
    }

    #[test]
    fn a_layout_with_a_block_scalar_keeps_it() {
        let text = "vconcat:\n  - chart: a\nmeta:\n  description: |\n    two lines\n    of text\n";
        let written = with_chart(text, "d", "b").expect("adds");
        assert_eq!(
            read(&written)["meta"]["description"],
            Value::from("two lines\nof text\n")
        );
        assert_eq!(read(&written)["vconcat"][1]["chart"], Value::from("b"));
    }

    #[test]
    fn a_comment_at_the_margin_among_the_rows_stays_among_them() {
        let text = "vconcat:\n  - chart: a\n# the second row\n  - chart: b\n# after\nwidth: 400\n";
        let written = with_chart(text, "d", "c").expect("adds");
        assert_eq!(
            written,
            "vconcat:\n  - chart: a\n# the second row\n  - chart: b\n  - chart: c\n# after\nwidth: 400\n"
        );
    }

    #[test]
    fn a_comment_at_the_margin_among_a_layouts_lines_is_wrapped_with_them() {
        let text = "hconcat:\n# left column\n- chart: a\n# right column\n- chart: b\n# after\ndata:\n  t: { file: t.csv }\n";
        let written = with_chart(text, "d", "c").expect("adds");
        assert_eq!(
            read(&written),
            read("data:\n  t: { file: t.csv }\nvconcat:\n  - hconcat:\n      - chart: a\n      - chart: b\n  - chart: c\n")
        );
        assert!(
            written.contains("    # left column\n    - chart: a\n"),
            "{written}"
        );
        assert!(written.starts_with("# after\ndata:"), "{written}");
    }

    #[test]
    fn a_chart_already_arranged_is_refused() {
        let refused = with_chart("hconcat:\n  - vconcat:\n      - chart: a\n", "d", "a")
            .expect_err("refused");
        assert_eq!(refused, "d already arranges a.");
    }

    #[test]
    fn a_name_that_needs_quotes_is_quoted() {
        let written = with_chart("vconcat:\n  - chart: a\n", "d", "yes").expect("adds");
        assert_eq!(read(&written)["vconcat"][1]["chart"], Value::from("yes"));
    }

    #[test]
    fn a_text_that_is_not_a_mapping_is_refused() {
        assert!(with_chart("- a\n- b\n", "d", "c").is_err());
        assert!(with_chart(": : :\n  - [", "d", "c").is_err());
    }

    #[test]
    fn adding_writes_the_file_and_keeps_its_old_text_as_a_version() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let folder = dir.path().join(DASHBOARDS_DIR);
        std::fs::create_dir_all(&folder).expect("dashboards/");
        let file = folder.join("d.yaml");
        std::fs::write(&file, "vconcat:\n  - chart: a\n").expect("the dashboard");
        let store_dir = tempfile::tempdir().expect("a store dir");
        let store = HistoryStore::At(store_dir.path().join("history"));
        let added = add_to_dashboard(dir.path(), &[], "d", "b", Some(&store)).expect("adds");
        assert_eq!(added.file, file);
        assert_eq!(added.history_warning, None);
        assert_eq!(
            std::fs::read_to_string(&file).expect("reads"),
            "vconcat:\n  - chart: a\n  - chart: b\n"
        );
        let versions = store.versions(&file).expect("lists");
        assert!(
            versions
                .versions
                .iter()
                .any(|v| store.read_version(&file, &v.id).ok().as_deref()
                    == Some("vconcat:\n  - chart: a\n")),
            "the replaced text is a version: {versions:?}"
        );
    }

    #[test]
    fn a_refused_add_writes_nothing() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let folder = dir.path().join(DASHBOARDS_DIR);
        std::fs::create_dir_all(&folder).expect("dashboards/");
        std::fs::write(folder.join("d.yaml"), "vconcat:\n  - chart: a\n").expect("the dashboard");
        assert!(add_to_dashboard(dir.path(), &[], "d", "a", None).is_err());
        assert!(add_to_dashboard(dir.path(), &[], "gone", "a", None).is_err());
        assert!(add_to_dashboard(dir.path(), &["D"], "d", "b", None).is_err());
        assert_eq!(
            std::fs::read_to_string(folder.join("d.yaml")).expect("reads"),
            "vconcat:\n  - chart: a\n"
        );
    }

    #[test]
    fn a_new_dashboard_is_named_for_the_chart_and_steps_past_taken_names() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let first = new_dashboard(dir.path(), &[], "a", None).expect("writes");
        assert_eq!(
            first.file,
            dir.path().join(DASHBOARDS_DIR).join("a_dashboard.yaml")
        );
        assert_eq!(
            std::fs::read_to_string(&first.file).expect("reads"),
            "vconcat:\n  - chart: a\n"
        );
        let second = new_dashboard(dir.path(), &[], "a", None).expect("writes");
        assert_eq!(
            second.file,
            dir.path().join(DASHBOARDS_DIR).join("a_dashboard_2.yaml")
        );
        let third = new_dashboard(dir.path(), &["a_dashboard_3"], "a", None).expect("writes");
        assert_eq!(
            third.file,
            dir.path().join(DASHBOARDS_DIR).join("a_dashboard_4.yaml")
        );
        assert_eq!(
            dashboards_in(dir.path(), &[]),
            ["a_dashboard", "a_dashboard_2", "a_dashboard_4"]
        );
        assert_eq!(
            dashboards_in(dir.path(), &["A Dashboard 2"]),
            ["a_dashboard", "a_dashboard_4"]
        );
    }
}
