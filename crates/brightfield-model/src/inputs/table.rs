//! Framework-free model for `input: table` widgets on the page.
//!
//! Supports Mosaic's `table` options (`from`, `as`, `filterBy`, `columns`,
//! `width`, `maxWidth`, `height`, `align`, `header`, `rowBatch`). Reads rows
//! from DuckDB in batches on scroll (`table_loads_rows_in_batches_and_sorts_on_header_click`),
//! sorts on header click with Cmd/Ctrl-click reset, refreshes when `filterBy`
//! changes (`table_refreshes_when_filter_by_changes`), and emits a `PointSet`
//! clause for the row under a resting pointer (`table_hover_publishes_point_set_and_clears_on_leave`).

use std::collections::BTreeMap;

use brightfield_engine::{Session, TableInputQuery, TableInputRow, TableSource};
use brightfield_spec::analysis::ComponentPath;
use brightfield_spec::ast::{Input, Spec, SpecValue, ValueOrParamRef};
use brightfield_spec::vocab::InputKind;
use brightfield_sql::ir::Predicate;

use super::{
    number_option, quote_ident, resolve_from_source, resolve_target, InputAction, InputTarget,
};

/// Default batch size for incremental table loading, matching Mosaic's default.
pub const DEFAULT_ROW_BATCH: usize = 100;
/// Default column width in pixels when `width:` specifies none for a column.
pub const DEFAULT_COLUMN_WIDTH: f32 = 100.0;

/// Horizontal cell alignment for one table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Right,
    Center,
    Justify,
}

/// Active sort state of a page table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSort {
    /// Column name being sorted.
    pub column: String,
    /// `false` for ascending, `true` for descending.
    pub descending: bool,
}

/// Resolved display specification for one column in a page table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableColumnSpec {
    /// Source column name in DuckDB.
    pub name: String,
    /// Header label text (from `header:` override or `name`).
    pub header: String,
    /// Column width in pixels.
    pub width: f32,
    /// Cell alignment (from `align:` override, else right for numbers, left otherwise).
    pub align: TableAlign,
    /// Whether the DuckDB column has a numeric Arrow type.
    pub is_numeric: bool,
}

/// Framework-free state and query model for one `input: table` widget.
#[derive(Debug, Clone, PartialEq)]
pub struct PageTableModel {
    /// Layout component path (e.g. `root/hconcat[0]/vconcat[0]/vconcat[4]`).
    pub path: String,
    /// Unique contributor path (`{path}/input[table]`).
    pub contributor: ComponentPath,
    /// Source table reference (`from:`).
    pub from: TableSource,
    /// Optional target selection (`as:`).
    pub target: Option<InputTarget>,
    /// Optional `filterBy:` selection name.
    pub filter_by: Option<String>,
    /// Explicit column projection declared in `columns:`, if any.
    pub declared_columns: Option<Vec<String>>,
    /// Per-column width overrides from `width: { col: px }`.
    pub column_widths: BTreeMap<String, f32>,
    /// Per-column alignment overrides from `align: { col: ... }`.
    pub column_aligns: BTreeMap<String, TableAlign>,
    /// Per-column header overrides from `header: { col: label }`.
    pub column_headers: BTreeMap<String, String>,
    /// Number of rows loaded per scroll batch (`rowBatch:`).
    pub row_batch: usize,
    /// Resolved columns in display order.
    pub columns: Vec<TableColumnSpec>,
    /// Total filtered row count in DuckDB.
    pub total_rows: usize,
    /// Loaded rows (`0..rows.len()`).
    pub rows: Vec<TableInputRow>,
    /// Active sort order, if any.
    pub sort: Option<TableSort>,
    /// Row index whose `PointSet` clause is currently published (if any).
    pub published_row: Option<usize>,
    /// Last compiled `filterBy` SQL observed, to detect when a reload is needed.
    last_filter_sql: Option<String>,
    /// Last resolved SQL `FROM` target observed, to detect `from: $param` switches.
    last_source_sql: Option<String>,
    /// Last DuckDB refresh/sort error, if any.
    pub last_error: Option<String>,
    /// Whether the initial batch has been fetched.
    loaded: bool,
}

impl PageTableModel {
    /// Build a [`PageTableModel`] from an [`Input`] AST node at `path`.
    #[must_use]
    pub fn from_input(spec: &Spec, path: &str, input: &Input) -> Option<Self> {
        if input.kind != InputKind::Table {
            return None;
        }
        let from = resolve_from_source(input)?;
        let contributor_str = format!("{path}/input[table]");
        let target = resolve_target(spec, input.as_param.as_ref(), contributor_str.clone());
        let filter_by = input.filter_by.as_ref().map(|p| p.0.clone());

        let declared_columns = match input.options.get("columns") {
            Some(ValueOrParamRef::Value(SpecValue::Array(items))) if !items.is_empty() => {
                let cols: Vec<String> = items
                    .iter()
                    .filter_map(|v| match v {
                        SpecValue::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                if cols.is_empty() {
                    None
                } else {
                    Some(cols)
                }
            }
            _ => None,
        };

        let mut column_widths = BTreeMap::new();
        if let Some(ValueOrParamRef::Value(SpecValue::Object(map))) = input.options.get("width") {
            for (k, v) in map {
                let px = match v {
                    SpecValue::Integer(n) if *n > 0 => Some(*n as f32),
                    SpecValue::Float(f) if f.is_finite() && *f > 0.0 => Some(*f as f32),
                    _ => None,
                };
                if let Some(px) = px {
                    column_widths.insert(k.clone(), px);
                }
            }
        }

        let mut column_aligns = BTreeMap::new();
        if let Some(ValueOrParamRef::Value(SpecValue::Object(map))) = input.options.get("align") {
            for (k, v) in map {
                if let SpecValue::String(s) = v {
                    let align = match s.as_str() {
                        "left" => Some(TableAlign::Left),
                        "right" => Some(TableAlign::Right),
                        "center" => Some(TableAlign::Center),
                        "justify" => Some(TableAlign::Justify),
                        _ => None,
                    };
                    if let Some(align) = align {
                        column_aligns.insert(k.clone(), align);
                    }
                }
            }
        }

        let mut column_headers = BTreeMap::new();
        if let Some(ValueOrParamRef::Value(SpecValue::Object(map))) = input.options.get("header") {
            for (k, v) in map {
                if let SpecValue::String(s) = v {
                    column_headers.insert(k.clone(), s.clone());
                }
            }
        }

        let row_batch = number_option(input, "rowBatch")
            .filter(|n| *n >= 1.0)
            .map_or(DEFAULT_ROW_BATCH, |n| n as usize);

        Some(Self {
            path: path.to_string(),
            contributor: ComponentPath(contributor_str),
            from,
            target,
            filter_by,
            declared_columns,
            column_widths,
            column_aligns,
            column_headers,
            row_batch,
            columns: Vec::new(),
            total_rows: 0,
            rows: Vec::new(),
            sort: None,
            published_row: None,
            last_filter_sql: None,
            last_source_sql: None,
            last_error: None,
            loaded: false,
        })
    }

    /// Load the initial batch, or reload from offset 0 when `filterBy` or a
    /// `from: $param` source table changed. Returns `Ok(Some(ClearSelect))`
    /// when a reload invalidated a previously published hover row.
    ///
    /// Cache keys (`last_filter_sql`, `last_source_sql`) are committed after a
    /// successful reload (`table_source_switch_resets_incompatible_sort_and_does_not_cache_errors`);
    /// switching to a new source whose schema lacks the prior sort column
    /// resets the sort and retries once.
    pub fn refresh(&mut self, session: &Session) -> Result<Option<InputAction>, String> {
        let current_filter = session
            .compiled_filter_sql_excluding_self(self.filter_by.as_deref(), &self.contributor.0);
        let current_source = session.format_table_source(&self.from).0;
        let source_changed = self.last_source_sql.as_deref() != Some(current_source.as_str());
        if self.loaded && !source_changed && current_filter == self.last_filter_sql {
            return Ok(None);
        }
        // Reset an existing sort if switching to a new table source and the
        // first attempt fails (e.g. sort column absent in the new source).
        let res = match self.reload(session) {
            Ok(clear) => Ok(clear),
            Err(_) if source_changed && self.sort.is_some() => {
                self.sort = None;
                self.reload(session)
            }
            Err(e) => Err(e),
        };
        match res {
            Ok(clear) => {
                self.last_filter_sql = current_filter;
                self.last_source_sql = Some(current_source);
                self.last_error = None;
                Ok(clear)
            }
            Err(e) => {
                self.rows.clear();
                self.total_rows = 0;
                self.published_row = None;
                self.last_error = Some(e.clone());
                Err(e)
            }
        }
    }

    /// Force a reload from offset 0 under the current sort and `filterBy`.
    /// Invalidates `published_row` and returns `Ok(Some(ClearSelect))` when a
    /// previously hovered row clause must be retracted.
    pub fn reload(&mut self, session: &Session) -> Result<Option<InputAction>, String> {
        let page = session
            .table_input_page(&TableInputQuery {
                source: &self.from,
                columns: self.declared_columns.as_deref(),
                filter_by: self.filter_by.as_deref(),
                self_source: &self.contributor.0,
                sort: self
                    .sort
                    .as_ref()
                    .map(|s| (s.column.as_str(), s.descending)),
                offset: 0,
                limit: self.row_batch,
            })
            .map_err(|e| {
                let msg = e.to_string();
                self.last_error = Some(msg.clone());
                msg
            })?;

        self.columns = page
            .columns
            .into_iter()
            .map(|c| {
                let header = self
                    .column_headers
                    .get(&c.name)
                    .cloned()
                    .unwrap_or_else(|| c.name.clone());
                let width = self
                    .column_widths
                    .get(&c.name)
                    .copied()
                    .unwrap_or(DEFAULT_COLUMN_WIDTH);
                let align = self
                    .column_aligns
                    .get(&c.name)
                    .copied()
                    .unwrap_or(if c.is_numeric {
                        TableAlign::Right
                    } else {
                        TableAlign::Left
                    });
                TableColumnSpec {
                    name: c.name,
                    header,
                    width,
                    align,
                    is_numeric: c.is_numeric,
                }
            })
            .collect();
        self.total_rows = page.total_rows;
        self.rows = page.rows;
        self.loaded = true;
        self.last_error = None;
        let clear = if self.published_row.take().is_some() {
            match &self.target {
                Some(InputTarget::Selection { name, contributor }) => {
                    Some(InputAction::ClearSelect {
                        name: name.clone(),
                        contributor: contributor.clone(),
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        Ok(clear)
    }

    /// Whether more rows remain in DuckDB beyond `self.rows.len()`.
    #[must_use]
    pub fn has_more(&self) -> bool {
        self.rows.len() < self.total_rows
    }

    /// Fetch the next `row_batch` rows and append them to `self.rows`. Returns
    /// `Ok(true)` if new rows were loaded.
    pub fn load_more(&mut self, session: &Session) -> Result<bool, String> {
        if !self.has_more() {
            return Ok(false);
        }
        let page = session
            .table_input_page(&TableInputQuery {
                source: &self.from,
                columns: self.declared_columns.as_deref(),
                filter_by: self.filter_by.as_deref(),
                self_source: &self.contributor.0,
                sort: self
                    .sort
                    .as_ref()
                    .map(|s| (s.column.as_str(), s.descending)),
                offset: self.rows.len(),
                limit: self.row_batch,
            })
            .map_err(|e| e.to_string())?;
        self.total_rows = page.total_rows;
        let added = !page.rows.is_empty();
        self.rows.extend(page.rows);
        Ok(added)
    }

    /// Click a column header: plain click sorts ascending then toggles
    /// descending; `reset` (Cmd/Ctrl-click) clears the sort order. Reloads
    /// batch 0 from DuckDB and returns `Ok(Some(ClearSelect))` when a hovered
    /// row clause was invalidated.
    pub fn toggle_sort(
        &mut self,
        column: &str,
        reset: bool,
        session: &Session,
    ) -> Result<Option<InputAction>, String> {
        let prev_sort = self.sort.clone();
        if reset {
            self.sort = None;
        } else if let Some(ref mut cur) = self.sort {
            if cur.column == column {
                cur.descending = !cur.descending;
            } else {
                *cur = TableSort {
                    column: column.to_string(),
                    descending: false,
                };
            }
        } else {
            self.sort = Some(TableSort {
                column: column.to_string(),
                descending: false,
            });
        }
        match self.reload(session) {
            Ok(clear) => Ok(clear),
            Err(e) => {
                self.sort = prev_sort;
                Err(e)
            }
        }
    }

    /// Compute the [`InputAction`] for a resting pointer on `settled_row` (or
    /// `None` when the pointer left the table body). Returns `None` when the
    /// hovered row has not changed since the last publish.
    pub fn hover_action(&mut self, settled_row: Option<usize>) -> Option<InputAction> {
        if settled_row == self.published_row {
            return None;
        }
        self.published_row = settled_row;
        let Some(InputTarget::Selection { name, contributor }) = &self.target else {
            return None;
        };
        match settled_row {
            None => Some(InputAction::ClearSelect {
                name: name.clone(),
                contributor: contributor.clone(),
            }),
            Some(idx) => {
                let row = self.rows.get(idx)?;
                let fields: Vec<String> =
                    self.columns.iter().map(|c| quote_ident(&c.name)).collect();
                if fields.is_empty() || row.values.len() != fields.len() {
                    return None;
                }
                Some(InputAction::Select {
                    name: name.clone(),
                    contributor: contributor.clone(),
                    predicate: Predicate::PointSet {
                        fields,
                        tuples: vec![row.values.clone()],
                    },
                })
            }
        }
    }

    /// Build a `PointSet` action directly for row `idx` (used by tests and
    /// side-by-side verification).
    #[must_use]
    pub fn action_for_row(&self, idx: usize) -> Option<InputAction> {
        let Some(InputTarget::Selection { name, contributor }) = &self.target else {
            return None;
        };
        let row = self.rows.get(idx)?;
        let fields: Vec<String> = self.columns.iter().map(|c| quote_ident(&c.name)).collect();
        if fields.is_empty() || row.values.len() != fields.len() {
            return None;
        }
        Some(InputAction::Select {
            name: name.clone(),
            contributor: contributor.clone(),
            predicate: Predicate::PointSet {
                fields,
                tuples: vec![row.values.clone()],
            },
        })
    }

    /// Re-sync hover state when a selection was cleared externally.
    pub fn sync_from_session(&mut self, session: &Session) {
        if let Some(InputTarget::Selection { name, contributor }) = &self.target {
            let has_clause = session
                .current_selections()
                .get(name)
                .is_some_and(|entries| entries.iter().any(|(c, _)| c == contributor));
            if !has_clause {
                self.published_row = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brightfield_engine::Engine;
    use brightfield_spec::analysis::analyse_spec;
    use brightfield_spec::layout::collect_input_nodes;
    use brightfield_spec::{parse_spec, Format};
    use brightfield_sql::ir::ScalarValue;

    fn load(yaml: &str) -> (Spec, Session) {
        let parsed = parse_spec(yaml, Format::Yaml).expect("parse");
        let analysis = analyse_spec(&parsed.spec).expect("analyse");
        let session = Engine::new()
            .load_spec(parsed.spec.clone(), analysis, None)
            .expect("load")
            .session;
        (parsed.spec, session)
    }

    fn first_table(spec: &Spec) -> PageTableModel {
        let (path, input) = collect_input_nodes(spec)
            .into_iter()
            .find(|(_, inp)| inp.kind == InputKind::Table)
            .expect("table node");
        PageTableModel::from_input(spec, &path, input).expect("table model")
    }

    #[test]
    fn table_loads_rows_in_batches_and_sorts_on_header_click() {
        let yaml = r#"
data:
  items:
    - { name: Charlie, score: 30 }
    - { name: Alice, score: 10 }
    - { name: Eve, score: 50 }
    - { name: Bob, score: 20 }
    - { name: Dave, score: 40 }
input: table
from: items
rowBatch: 2
columns: [name, score]
header: { score: Points }
align: { score: center }
width: { name: 140, score: 80 }
"#;
        let (spec, session) = load(yaml);
        let mut table = first_table(&spec);
        table.refresh(&session).expect("batch 0");
        assert_eq!(table.total_rows, 5);
        assert_eq!(table.rows.len(), 2);
        assert!(table.has_more());
        assert_eq!(table.columns[0].header, "name");
        assert_eq!(table.columns[0].width, 140.0);
        assert_eq!(table.columns[0].align, TableAlign::Left);
        assert_eq!(table.columns[1].header, "Points");
        assert_eq!(table.columns[1].width, 80.0);
        assert_eq!(table.columns[1].align, TableAlign::Center);

        // Load second and third batches.
        assert!(table.load_more(&session).expect("batch 1"));
        assert_eq!(table.rows.len(), 4);
        assert!(table.load_more(&session).expect("batch 2"));
        assert_eq!(table.rows.len(), 5);
        assert!(!table.has_more());

        // Sort ascending on score -> Alice (10), Bob (20).
        table.toggle_sort("score", false, &session).expect("asc");
        assert_eq!(table.rows.len(), 2, "sort resets to batch 0");
        assert_eq!(table.rows[0].cells[0], "Alice");
        assert_eq!(table.rows[1].cells[0], "Bob");

        // Click again -> descending: Eve (50), Dave (40).
        table.toggle_sort("score", false, &session).expect("desc");
        assert_eq!(table.rows[0].cells[0], "Eve");
        assert_eq!(table.rows[1].cells[0], "Dave");

        // Cmd/Ctrl-click resets sort -> natural order (Charlie, Alice).
        table.toggle_sort("score", true, &session).expect("reset");
        assert_eq!(table.sort, None);
        assert_eq!(table.rows[0].cells[0], "Charlie");
    }

    #[test]
    fn table_refreshes_when_filter_by_changes() {
        let yaml = r#"
params:
  q: { select: intersect }
data:
  t:
    - { sport: aquatics, name: Phelps }
    - { sport: archery, name: Ki }
input: table
from: t
filterBy: $q
"#;
        let (spec, mut session) = load(yaml);
        let mut table = first_table(&spec);
        table.refresh(&session).expect("unfiltered");
        assert_eq!(table.total_rows, 2);

        session.set_selection_state(
            "q",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"sport\"".to_string(),
                values: vec![ScalarValue::Text("aquatics".to_string())],
                meta: None,
            },
        );
        table.refresh(&session).expect("filtered");
        assert_eq!(table.total_rows, 1);
        assert_eq!(table.rows[0].cells[1], "Phelps");
    }

    #[test]
    fn table_hover_publishes_point_set_and_clears_on_leave() {
        let yaml = r#"
params:
  hover: { select: intersect }
data:
  t:
    - { name: Alice, score: 10 }
    - { name: Bob, score: 20 }
input: table
from: t
as: $hover
columns: [name, score]
"#;
        let (spec, session) = load(yaml);
        let mut table = first_table(&spec);
        table.refresh(&session).expect("load");

        // Hover row 0 -> PointSet over both displayed columns.
        let act = table.hover_action(Some(0)).expect("publish row 0");
        assert_eq!(
            act,
            InputAction::Select {
                name: "hover".to_string(),
                contributor: table.contributor.clone(),
                predicate: Predicate::PointSet {
                    fields: vec!["\"name\"".to_string(), "\"score\"".to_string()],
                    tuples: vec![vec![
                        Some(ScalarValue::Text("Alice".to_string())),
                        Some(ScalarValue::Int(10)),
                    ]],
                },
            }
        );

        // Staying on row 0 publishes nothing again.
        assert_eq!(table.hover_action(Some(0)), None);

        // Leaving clears.
        assert_eq!(
            table.hover_action(None),
            Some(InputAction::ClearSelect {
                name: "hover".to_string(),
                contributor: table.contributor.clone(),
            })
        );
    }

    #[test]
    fn table_reload_and_sort_retract_stale_hover_clause() {
        let yaml = r#"
params:
  q: { select: intersect }
  hover: { select: intersect }
data:
  t:
    - { name: Alice, score: 10 }
    - { name: Bob, score: 20 }
input: table
from: t
filterBy: $q
as: $hover
columns: [name, score]
"#;
        let (spec, mut session) = load(yaml);
        let mut table = first_table(&spec);
        assert_eq!(table.refresh(&session).expect("load"), None);
        assert!(table.hover_action(Some(0)).is_some());
        assert_eq!(table.published_row, Some(0));

        // Filtering via $q replaces row 0 (Alice -> Bob); refresh must
        // invalidate published_row and emit ClearSelect so a pointer still
        // resting on row 0 publishes Bob next frame.
        session.set_selection_state(
            "q",
            ComponentPath("other".to_string()),
            Predicate::Point {
                column: "\"name\"".to_string(),
                values: vec![ScalarValue::Text("Bob".to_string())],
                meta: None,
            },
        );
        let clear = table.refresh(&session).expect("filtered refresh");
        assert_eq!(table.published_row, None);
        assert_eq!(
            clear,
            Some(InputAction::ClearSelect {
                name: "hover".to_string(),
                contributor: table.contributor.clone(),
            })
        );
        // Hovering row 0 now publishes Bob instead of being suppressed.
        let next = table.hover_action(Some(0)).expect("publish new row 0");
        assert_eq!(
            next,
            InputAction::Select {
                name: "hover".to_string(),
                contributor: table.contributor.clone(),
                predicate: Predicate::PointSet {
                    fields: vec!["\"name\"".to_string(), "\"score\"".to_string()],
                    tuples: vec![vec![
                        Some(ScalarValue::Text("Bob".to_string())),
                        Some(ScalarValue::Int(20)),
                    ]],
                },
            }
        );
    }

    #[test]
    fn table_param_source_reloads_when_table_param_changes() {
        let yaml = r#"
params:
  tbl: a
data:
  a:
    - { name: FromA }
  b:
    - { name: FromB }
input: table
from: $tbl
"#;
        let (spec, mut session) = load(yaml);
        let mut table = first_table(&spec);
        table.refresh(&session).expect("load a");
        assert_eq!(table.rows[0].cells, vec!["FromA"]);

        session.propagate_param("tbl", SpecValue::String("b".to_string()));
        table.refresh(&session).expect("load b");
        assert_eq!(table.rows[0].cells, vec!["FromB"]);
    }

    #[test]
    fn table_sharing_intersect_selection_for_as_and_filter_by_sustains_hover() {
        let yaml = r#"
params:
  s: { select: intersect }
data:
  t:
    - { name: Alice, score: 10 }
    - { name: Bob, score: 20 }
input: table
from: t
as: $s
filterBy: $s
columns: [name, score]
"#;
        let (spec, mut session) = load(yaml);
        let mut table = first_table(&spec);
        assert_eq!(table.refresh(&session).expect("initial"), None);
        assert_eq!(table.total_rows, 2);

        let Some(InputAction::Select {
            name,
            contributor,
            predicate,
        }) = table.hover_action(Some(0))
        else {
            panic!("expected hover Select");
        };
        session.propagate_selection(&name, contributor, predicate);

        // Refreshing after publishing our own hover must keep all 2 rows and
        // MUST NOT emit ClearSelect.
        assert_eq!(table.refresh(&session).expect("after hover"), None);
        assert_eq!(table.total_rows, 2);
        assert_eq!(table.published_row, Some(0));
    }

    #[test]
    fn table_source_switch_resets_incompatible_sort_and_does_not_cache_errors() {
        let yaml = r#"
params:
  tbl: a
data:
  a:
    - { only_a: 2 }
    - { only_a: 1 }
  b:
    - { only_b: 9 }
input: table
from: $tbl
"#;
        let (spec, mut session) = load(yaml);
        let mut table = first_table(&spec);
        table.refresh(&session).expect("load a");
        table
            .toggle_sort("only_a", false, &session)
            .expect("sort by only_a");
        assert_eq!(table.rows[0].cells, vec!["1"]);

        // Switching to source B (lacking `only_a`) resets the incompatible sort
        // and loads source B cleanly.
        session.propagate_param("tbl", SpecValue::String("b".to_string()));
        table.refresh(&session).expect("load b after sort reset");
        assert_eq!(table.sort, None);
        assert_eq!(table.rows[0].cells, vec!["9"]);

        // Switching to a missing source returns Err, clears stale rows, and
        // does not poison the cache key so retrying still reports Err.
        session.propagate_param("tbl", SpecValue::String("missing".to_string()));
        assert!(table.refresh(&session).is_err());
        assert!(table.rows.is_empty());
        assert!(table.last_error.is_some());
        assert!(table.refresh(&session).is_err());
    }
}
