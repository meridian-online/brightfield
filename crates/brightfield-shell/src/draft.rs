//! **A draft chart**: the chart a new chart opens as, before any file holds it.
//!
//! A draft starts empty, as [`EMPTY_DRAFT`]: one plot of one `dot` mark
//! reading the node's table, with no column on any channel, so the shelf over
//! it reads *add a column* three times and the chart pane draws the suggestion
//! four-square in place of a picture. Picking a cell, or putting a column on
//! the shelf, edits it, and an edited draft is unsaved until it is written.
//!
//! A draft reads its node's table by name, as a saved chart does.
//! [`with_node_rows`] gives the spec a `data:` entry for that name, pointing at
//! the file the window holds the node's rows in, so the draft's own session
//! loads the rows under that name.

use std::path::Path;

use brightfield_model::panel_capture::{filename_slug, CHARTS_DIR, DASHBOARDS_DIR};
use brightfield_protocol::graph::AssetId;
use serde_yaml::{Mapping, Value};

/// Whether a draft is a chart or a dashboard: which folder it is kept in, and
/// whether a table's name is in the way of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftKind {
    /// One plot, kept in `charts/`.
    Chart,
    /// A page of plots, kept in `dashboards/`.
    Dashboard,
}

impl DraftKind {
    /// The folder of the Protocol a draft of this kind is kept in.
    #[must_use]
    pub const fn folder(self) -> &'static str {
        match self {
            Self::Chart => CHARTS_DIR,
            Self::Dashboard => DASHBOARDS_DIR,
        }
    }
}

/// A chart or dashboard no file holds yet, over one node's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartDraft {
    /// A chart or a dashboard.
    pub kind: DraftKind,
    /// The name it would be saved under, unique in its folder.
    pub name: String,
    /// The node whose table it reads.
    pub table: AssetId,
    /// Whether a cell was picked or a column put on it: an edited draft, which
    /// is unsaved until it is written.
    pub picked: bool,
    /// Whether the draft started as a chart with a change made to it at once: a
    /// step it needed, or another mark. The two are one move, which one Step
    /// back takes back.
    pub started_changed: bool,
    /// What picking the choropleth wrote into the Protocol in the folder
    /// beside it: the countries and the join the map reads. A Save keeps it
    /// with the chart; a draft left unsaved takes it back, newest first.
    pub wrote: Option<(std::path::PathBuf, Vec<crate::boundaries::Written>)>,
}

/// The suffix a draft is named with before anything is picked on it.
pub const UNPICKED_SUFFIX: &str = "chart";

/// The suffix a dashboard draft is named with.
pub const DASHBOARD_SUFFIX: &str = "dashboard";

/// **The empty draft**: a crossfilter selection, one plot and one `dot` mark
/// reading `{table}` through the selection, with no channel bound. `{table}`
/// is the node's table name, written in by [`empty_draft`].
pub const EMPTY_DRAFT: &str = "\
params:
  sel: { select: crossfilter }
plot:
  - mark: dot
    data: { from: {table}, filterBy: $sel }
";

/// [`EMPTY_DRAFT`] over `table`, the name quoted as YAML needs it.
#[must_use]
pub fn empty_draft(table: &str) -> String {
    let quoted = serde_yaml::to_string(&Value::from(table))
        .map_or_else(|_| table.to_string(), |s| s.trim_end().to_string());
    EMPTY_DRAFT.replace("{table}", &quoted)
}

/// **The name a draft is kept under**: `<label>_<suffix>`, slugged as a file
/// name is, with `_2`, `_3` and so on added until no file of that name is in
/// the kind's folder under `dir`. A dashboard's name must also match none of
/// `tables`, the labels of the Protocol's tabular nodes, ignoring case, so a
/// dashboard never takes a table's name.
#[must_use]
pub fn draft_name(
    dir: &Path,
    tables: &[&str],
    label: &str,
    suffix: &str,
    kind: DraftKind,
) -> String {
    let base = filename_slug(&format!("{label}_{suffix}"));
    let folder = dir.join(kind.folder());
    let taken = |name: &str| {
        folder.join(format!("{name}.yaml")).exists()
            || (kind == DraftKind::Dashboard && tables.iter().any(|t| t.eq_ignore_ascii_case(name)))
    };
    if !taken(&base) {
        return base;
    }
    (2_u32..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| !taken(name))
        .expect("some number is free")
}

/// `spec` with a top-level `data:` entry naming `table` and reading `file`,
/// so the spec's reads of the table by name load the rows the window holds.
/// The entry goes first, before any query of the spec's that reads the table
/// (`a_timestamp_nodes_dashboard_loads_over_its_rows`). An entry the spec
/// defines for the name itself is left as it is.
///
/// # Errors
///
/// The spec is not a YAML mapping.
pub fn with_node_rows(spec: &str, table: &str, file: &Path) -> Result<String, String> {
    let mut doc: Value =
        serde_yaml::from_str(spec).map_err(|e| format!("the spec is not valid YAML: {e}"))?;
    let top = doc
        .as_mapping_mut()
        .ok_or_else(|| "the spec is not a YAML mapping".to_string())?;
    let data = top
        .entry(Value::from("data"))
        .or_insert_with(|| Value::Mapping(Mapping::new()));
    if !data.is_mapping() {
        *data = Value::Mapping(Mapping::new());
    }
    let data = data.as_mapping_mut().expect("made a mapping above");
    if !data.contains_key(table) {
        let mut source = Mapping::new();
        source.insert(
            Value::from("file"),
            Value::from(file.to_string_lossy().into_owned()),
        );
        // First, since the entries are made in order and a query among them
        // may read the table by name.
        let mut first = Mapping::new();
        first.insert(Value::from(table), Value::Mapping(source));
        first.extend(std::mem::take(data));
        *data = first;
    }
    serde_yaml::to_string(&doc).map_err(|e| format!("the spec could not be written back: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_draft_reads_the_table_with_no_channel() {
        let text = empty_draft("price bands");
        let parsed = brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
            .expect("the empty draft parses");
        let spec = parsed.spec;
        assert!(spec.params.contains_key("sel"), "{text}");
        assert!(text.contains("from: price bands"), "{text}");
    }

    #[test]
    fn node_rows_are_added_once_and_a_spec_of_its_own_is_kept() {
        let text = with_node_rows(&empty_draft("prices"), "prices", Path::new("/x/p.csv"))
            .expect("the entry is added");
        assert!(text.contains("file: /x/p.csv"), "{text}");
        let again = with_node_rows(&text, "prices", Path::new("/y/q.csv")).expect("kept");
        assert!(!again.contains("/y/q.csv"), "{again}");
    }
}
