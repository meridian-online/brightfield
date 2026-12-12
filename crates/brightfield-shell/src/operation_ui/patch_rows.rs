//! `patch-rows` in the window: edit individual cells, set cells to null,
//! delete rows, or insert new rows directly in the grid, previewed live
//! through arc's `patch-rows` operation and saved as a typed Parquet patch
//! file (`patches/<patch_table>.parquet`) loaded by `read-file` and applied
//! by `patch-rows`.
//!
//! When the Protocol already holds another table, the form also offers a
//! *from table* mode that applies an existing table directly as `patch`
//! without writing a new patch file.

use std::collections::{BTreeMap, BTreeSet};

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use meridian_egui::{list_row, ListRow, RowHeight};

use super::form::{
    caption, choice_row, column_checklist, format_column_list, list_contains, note,
    parse_column_list, scroll_form, text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::data_grid::GridCursor;
use crate::one_step::ColumnFacts;
use crate::protocol::ui_font;

/// The action column name written into generated patch tables.
pub const ACTION_COLUMN: &str = "__arc_action";

/// Stable widget id for the Selected Cell value field in the Operation form.
#[must_use]
pub fn cell_value_id() -> egui::Id {
    egui::Id::new("patch-rows-cell-value")
}

/// Stable widget id for the inline cell editor drawn directly over a grid cell.
#[must_use]
pub fn inline_cell_id() -> egui::Id {
    egui::Id::new("patch-rows-inline-cell")
}

/// Stable widget id for an insert-row column input.
#[must_use]
pub fn insert_field_id(column: &str) -> egui::Id {
    egui::Id::new(("patch-rows-insert-col", column))
}

/// How the patch table is supplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchMode {
    /// Edit cells and rows in the grid; saved as a patch file under `patches/`.
    Grid,
    /// Apply an existing table in the Protocol as `patch`.
    ExistingTable,
}

impl PatchMode {
    const OPTIONS: [(&'static str, &'static str); 2] =
        [("grid", "edit grid"), ("table", "from table")];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::ExistingTable => "table",
        }
    }
}

/// Action encoded in `__arc_action` for one staged row edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowEditAction {
    /// Coalesce non-null edits onto matching base row.
    Update,
    /// Overwrite patched columns including explicit `NULL`s onto matching base row.
    Replace,
    /// Remove the matching base row.
    Delete,
    /// Append a new row via `UNION ALL BY NAME`.
    Insert,
}

impl RowEditAction {
    /// SQL string value stored in `__arc_action`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Replace => "replace",
            Self::Delete => "delete",
            Self::Insert => "insert",
        }
    }
}

/// One staged row-level edit in grid-editing mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEdit {
    /// Which patch action this row performs.
    pub action: RowEditAction,
    /// Stable monotonic identifier for [`RowEditAction::Insert`] rows (`0` for
    /// base-row edits), used to map drawn preview tail rows back to their exact
    /// staged insert even while a newer preview read is in flight.
    pub insert_id: u64,
    /// Original stored values of the base row captured when first touched
    /// (empty for [`RowEditAction::Insert`]). Used to derive key tuples and to
    /// preserve untouched columns on [`RowEditAction::Replace`] rows.
    pub base_row: BTreeMap<String, Option<String>>,
    /// Edited column values (`Some(val)` or `None` for explicit `NULL`), or
    /// the column values for an inserted row.
    pub changes: BTreeMap<String, Option<String>>,
}

/// The grid cell currently under the cursor, mirrored in the Operation form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedCell {
    /// Zero-based row index in the currently drawn table.
    pub row: u64,
    /// Zero-based column index.
    pub col: usize,
    /// Column name.
    pub column: String,
    /// Stored values of every column in this row.
    pub row_values: BTreeMap<String, Option<String>>,
    /// Text currently in the Selected Cell value editor.
    pub editor_text: String,
    /// Stored value when the editor was last synced, so a post-commit preview
    /// refresh updates `editor_text` without clobbering mid-edit typing.
    pub synced_value: Option<String>,
}

/// Inline cell editor opened directly over a double-clicked cell in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineCellEdit {
    /// Zero-based row index in the currently drawn table.
    pub row: u64,
    /// Zero-based column index.
    pub col: usize,
    /// Column name being edited.
    pub column: String,
    /// Stored values of every column in this row at the moment editing began.
    pub row_values: BTreeMap<String, Option<String>>,
    /// Stable `RowEdit::insert_id` if this cell belonged to a staged insert
    /// when editing began, or `None` for a base row. Captured at open time so a
    /// preview refresh that shifts row indices while the editor is open cannot
    /// redirect the commit onto a different row.
    pub target_insert_id: Option<u64>,
    /// Current text buffer.
    pub text: String,
    /// Request keyboard focus on the first frame this editor draws.
    pub needs_focus: bool,
}

/// Live editing state held on [`crate::app::Making`] while `patch-rows` is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchState {
    /// Grid editing vs existing table mode.
    pub mode: PatchMode,
    /// Step and table name for the `read-file` step that loads the patch file.
    pub patch_table: String,
    /// Protocol-relative path where Save writes the patch Parquet file.
    pub patch_rel_path: String,
    /// Key column(s) identifying rows.
    pub keys: Vec<String>,
    /// Staged row edits in order.
    pub edits: Vec<RowEdit>,
    /// Selected cell under the grid cursor.
    pub selected_cell: Option<SelectedCell>,
    /// Inline editor open directly over a grid cell, when any.
    pub inline_edit: Option<InlineCellEdit>,
    /// Draft values for a new row being inserted, when the insert subform is open.
    pub inserting: Option<BTreeMap<String, String>>,
    /// Other tables in the Protocol that can be used directly in `ExistingTable` mode.
    pub other_tables: Vec<(String, Option<Vec<String>>)>,
    /// Chosen existing patch table in `ExistingTable` mode.
    pub existing_table: Option<String>,
    /// Inline status or validation notice inside the form.
    pub notice: Option<String>,
    /// Set when the warm preview reports that the chosen key repeats in the
    /// base table, blocking base-row edits and Keep until a unique key is picked.
    pub key_uniqueness_error: Option<String>,
    /// Cached `(base_table, keys, verified_revision)` once the warm preview
    /// worker has confirmed the key set is unique over the full base table, so
    /// later edits under the same keys skip repeating the full-table guard.
    pub verified_unique_keys: Option<(String, Vec<String>, u64)>,
    /// True after a first Esc or Cancel press while staged Grid edits exist,
    /// so discarding unsaved edits takes an explicit second confirmation.
    pub confirm_discard: bool,
    /// DuckDB storage type per column captured from the base table's schema.
    pub column_types: BTreeMap<String, String>,
    /// `(total_rows, tail_insert_ids)` of the last answered `patch-rows`
    /// preview page drawn in the grid, mapping rows `total - k .. total` back
    /// to their exact staged `Insert` IDs even while a newer read is in flight.
    pub drawn_preview: Option<(u64, Vec<u64>)>,
    /// Next monotonic identifier assigned to a staged `Insert` row.
    next_insert_id: u64,
    /// Whether the Selected Cell editor held keyboard focus on the last drawn frame
    /// (preserved across egui's `begin_pass` focus surrender on `Escape`).
    pub cell_value_was_focused: bool,
    /// Whether the inline grid cell editor held keyboard focus on the last drawn frame.
    pub inline_was_focused: bool,
    /// Whether an insert-row field held keyboard focus on the last drawn frame.
    pub insert_was_focused: bool,
    /// Monotonically incremented whenever edits, keys, or mode change.
    pub revision: u64,
}

/// Choose a free patch step/table name (`<table>_patch`, `_2`, `_3`, …) that
/// does not collide with any existing step/table name in `taken` (case-insensitive).
#[must_use]
pub fn free_patch_table_name(table: &str, taken: &BTreeSet<String>) -> String {
    let base = format!("{}_patch", table.to_lowercase());
    let is_taken = |candidate: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(candidate));
    if !is_taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|candidate| !is_taken(candidate))
        .unwrap_or_else(|| format!("{base}_2"))
}

/// Whether `col` is non-null and unique across `sample_rows`.
fn unique_in_sample(col: &str, sample_rows: &[BTreeMap<String, Option<String>>]) -> bool {
    let mut seen = BTreeSet::new();
    for row in sample_rows {
        match row_get(row, col) {
            Some(val) if seen.insert(val) => {}
            _ => return false,
        }
    }
    true
}

/// Whether `col` is known from `facts` to be non-null and unique across the
/// full table, disqualified (has nulls or duplicate values), or unknown (e.g.
/// a non-null text column without an exact distinct count in `facts`).
enum FactUniqueness {
    VerifiedUnique,
    NotUnique,
    Unknown,
}

fn fact_uniqueness(col: &str, facts: &[ColumnFacts]) -> FactUniqueness {
    let Some(fact) = facts.iter().find(|f| f.column.eq_ignore_ascii_case(col)) else {
        return FactUniqueness::Unknown;
    };
    if fact.rows == 0 || fact.nulls > 0 {
        return FactUniqueness::NotUnique;
    }
    match &fact.moments {
        Some(m) if m.distinct == fact.rows => FactUniqueness::VerifiedUnique,
        Some(_) => FactUniqueness::NotUnique,
        None => FactUniqueness::Unknown,
    }
}

/// Propose the best default key column for `columns` without blocking the UI
/// thread:
/// 1. A column confirmed unique and non-null over the full table by `facts`
///    (preferring `id`/`*_id`)
/// 2. A column not disqualified by `facts` whose values in `sample_rows` are
///    non-null and unique (preferring `id`/`*_id`,
///    `propose_key_prefers_id_then_unique_non_null_column`)
/// 3. When `sample_rows` is empty, a column named `id`/`*_id` not disqualified
///    by `facts`
/// 4. Fallback: the cursor's column, or the first column of the table.
///
/// The warm preview worker independently verifies full-table uniqueness via
/// [`PatchState::base_key_uniqueness_sql`].
#[must_use]
pub fn propose_key_column(
    columns: &[String],
    cursor_column: Option<&str>,
    sample_rows: &[BTreeMap<String, Option<String>>],
    facts: &[ColumnFacts],
) -> Option<String> {
    if columns.is_empty() {
        return None;
    }
    let is_id_name = |c: &String| {
        let lower = c.to_ascii_lowercase();
        lower == "id" || lower.ends_with("_id")
    };
    let is_verified =
        |c: &String| matches!(fact_uniqueness(c, facts), FactUniqueness::VerifiedUnique);
    let is_disqualified =
        |c: &String| matches!(fact_uniqueness(c, facts), FactUniqueness::NotUnique);

    if let Some(id_col) = columns.iter().find(|c| is_id_name(c) && is_verified(c)) {
        return Some(id_col.clone());
    }
    if let Some(col) = columns.iter().find(|c| is_verified(c)) {
        return Some(col.clone());
    }
    if !sample_rows.is_empty() {
        if let Some(id_col) = columns
            .iter()
            .find(|c| is_id_name(c) && !is_disqualified(c) && unique_in_sample(c, sample_rows))
        {
            return Some(id_col.clone());
        }
        if let Some(col) = columns
            .iter()
            .find(|c| !is_disqualified(c) && unique_in_sample(c, sample_rows))
        {
            return Some(col.clone());
        }
    } else if let Some(id_col) = columns
        .iter()
        .find(|c| is_id_name(c) && !is_disqualified(c))
    {
        return Some(id_col.clone());
    }
    if let Some(cur) = cursor_column {
        if columns.iter().any(|c| c.eq_ignore_ascii_case(cur)) {
            return Some(cur.to_string());
        }
    }
    columns.first().cloned()
}

/// Escape an identifier for DuckDB double-quoted SQL.
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Escape a SQL string literal.
fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Whether `ty` is a string storage type where an empty string `""` is a valid
/// distinct value rather than a blank/NULL non-text cell.
fn is_string_storage(ty: &str) -> bool {
    let upper = ty.trim().to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR"
    )
}

/// Whether `ty` is a concrete DuckDB type accepted as a `CAST(... AS <ty>)`
/// target. `GridColumn::storage` spells nested Arrow types as bare `"LIST"`,
/// `"STRUCT"`, `"MAP"`, `"UNION"`, or `"ARRAY"`, which DuckDB rejects in `CAST`.
#[must_use]
pub fn is_castable_duckdb_type(ty: &str) -> bool {
    let upper = ty.trim().to_ascii_uppercase();
    !upper.is_empty()
        && !matches!(
            upper.as_str(),
            "LIST" | "STRUCT" | "MAP" | "UNION" | "ARRAY"
        )
}

/// DuckDB storage type for `column` from `facts` or `column_types`, defaulting
/// to `Some("VARCHAR")` when no schema information exists, or `None` when the
/// reported type is an incomplete nested container name (`LIST`, `STRUCT`, `MAP`;
/// `setup_sql_avoids_invalid_cast_for_incomplete_nested_types`).
fn storage_for(
    column: &str,
    facts: &[ColumnFacts],
    column_types: &BTreeMap<String, String>,
) -> Option<String> {
    if let Some(storage) = facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .map(|f| f.storage.trim())
        .filter(|s| !s.is_empty())
    {
        return is_castable_duckdb_type(storage).then(|| storage.to_string());
    }
    if let Some(storage) = column_types
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(column))
        .map(|(_, v)| v.trim())
        .filter(|s| !s.is_empty())
    {
        return is_castable_duckdb_type(storage).then(|| storage.to_string());
    }
    Some("VARCHAR".to_string())
}

/// Whether a staged insert cell value matches a cell rendered back from DuckDB
/// (tolerating numeric formatting differences such as `"4"` vs `"4.0"`).
fn cell_values_match(staged: Option<&str>, rendered: Option<&str>) -> bool {
    match (staged, rendered) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            if a == b {
                return true;
            }
            if let (Ok(fa), Ok(fb)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                return fa.is_finite() && fb.is_finite() && fa == fb;
            }
            false
        }
        _ => false,
    }
}

/// SQL expression producing `value` cast to `storage`, or bare `NULL` / string
/// literal when `storage` is `None` (incomplete nested container type).
fn typed_expr(value: Option<&str>, storage: Option<&str>) -> String {
    match (value, storage) {
        (Some(text), Some(ty)) => format!("CAST({} AS {ty})", quote_literal(text)),
        (None, Some(ty)) => format!("CAST(NULL AS {ty})"),
        (Some(text), None) => quote_literal(text),
        (None, None) => "NULL".to_string(),
    }
}

/// Key tuple extracted from `base_row` for `keys`. Returns `None` if any key
/// value is missing or `NULL` (SQL `USING (key)` does not match `NULL`).
fn key_tuple(base_row: &BTreeMap<String, Option<String>>, keys: &[String]) -> Option<Vec<String>> {
    if keys.is_empty() {
        return None;
    }
    let mut tuple = Vec::with_capacity(keys.len());
    for key in keys {
        let val = base_row
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| v.as_ref())?;
        tuple.push(val.clone());
    }
    Some(tuple)
}

/// Look up `column` in `row` case-insensitively.
fn row_get<'a>(row: &'a BTreeMap<String, Option<String>>, column: &str) -> Option<&'a str> {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(column))
        .and_then(|(_, v)| v.as_deref())
}

/// Inputs needed to seed a fresh [`PatchState`] editing session.
pub struct PatchSeed<'a> {
    /// Name of the base table being patched.
    pub table: &'a str,
    /// Column names of the base table in display order.
    pub columns: &'a [String],
    /// Column under the grid cursor when `patch-rows` started, if any.
    pub cursor_column: Option<&'a str>,
    /// Sample rows from the visible grid for key-column heuristics.
    pub sample_rows: &'a [BTreeMap<String, Option<String>>],
    /// Profiled column facts when the base table is the loaded root table.
    pub facts: &'a [ColumnFacts],
    /// DuckDB storage types captured from the base table's schema.
    pub column_types: BTreeMap<String, String>,
    /// Table and step names already taken in the Protocol or `patches/`.
    pub taken_tables: &'a BTreeSet<String>,
    /// Other tables in the Protocol selectable in `ExistingTable` mode.
    pub other_tables: Vec<(String, Option<Vec<String>>)>,
}

impl PatchState {
    /// Initialise a fresh patch editing session from `seed`.
    #[must_use]
    pub fn new(seed: PatchSeed<'_>) -> Self {
        let patch_table = free_patch_table_name(seed.table, seed.taken_tables);
        let patch_rel_path = format!("patches/{patch_table}.parquet");
        let keys = propose_key_column(
            seed.columns,
            seed.cursor_column,
            seed.sample_rows,
            seed.facts,
        )
        .into_iter()
        .collect();
        let existing_table = seed.other_tables.first().map(|(name, _)| name.clone());
        Self {
            mode: PatchMode::Grid,
            patch_table,
            patch_rel_path,
            keys,
            edits: Vec::new(),
            selected_cell: None,
            inline_edit: None,
            inserting: None,
            other_tables: seed.other_tables,
            existing_table,
            notice: None,
            key_uniqueness_error: None,
            verified_unique_keys: None,
            confirm_discard: false,
            column_types: seed.column_types,
            drawn_preview: None,
            next_insert_id: 1,
            cell_value_was_focused: false,
            inline_was_focused: false,
            insert_was_focused: false,
            revision: 0,
        }
    }

    /// Restore a grid-editing session from a kept, unsaved [`crate::typed_sql::PatchStep`]
    /// so correcting the step preserves staged edits, keys, and patch table name.
    #[must_use]
    pub fn from_kept(
        kept: &crate::typed_sql::PatchStep,
        fallback_types: BTreeMap<String, String>,
        other_tables: Vec<(String, Option<Vec<String>>)>,
    ) -> Self {
        let mut column_types = kept.column_types.clone();
        for (col, ty) in fallback_types {
            if !ty.trim().is_empty() {
                column_types.insert(col, ty);
            }
        }
        let mut edits = kept.edits.clone();
        let mut next_insert_id = 1u64;
        for edit in &mut edits {
            if edit.action == RowEditAction::Insert {
                if edit.insert_id == 0 {
                    edit.insert_id = next_insert_id;
                    next_insert_id += 1;
                } else {
                    next_insert_id = next_insert_id.max(edit.insert_id + 1);
                }
            }
        }
        let existing_table = other_tables.first().map(|(name, _)| name.clone());
        Self {
            mode: PatchMode::Grid,
            patch_table: kept.patch_table.clone(),
            patch_rel_path: kept.patch_rel_path.clone(),
            keys: kept.keys.clone(),
            edits,
            selected_cell: None,
            inline_edit: None,
            inserting: None,
            other_tables,
            existing_table,
            notice: None,
            key_uniqueness_error: None,
            verified_unique_keys: None,
            confirm_discard: false,
            column_types,
            drawn_preview: None,
            next_insert_id,
            cell_value_was_focused: false,
            inline_was_focused: false,
            insert_was_focused: false,
            revision: 0,
        }
    }

    /// Restore an `ExistingTable` patch session when correcting a kept
    /// `patch-rows` step that reads another table in the Protocol. Seeds `keys`
    /// from `draft_keys` (or a proposed column from `seed`) so switching to
    /// Grid mode starts with a usable key.
    #[must_use]
    pub fn from_existing_table(
        seed: PatchSeed<'_>,
        existing_table: Option<String>,
        draft_keys: &str,
    ) -> Self {
        let patch_table = free_patch_table_name(seed.table, seed.taken_tables);
        let patch_rel_path = format!("patches/{patch_table}.parquet");
        let chosen =
            existing_table.or_else(|| seed.other_tables.first().map(|(name, _)| name.clone()));
        let valid_keys: Vec<String> = parse_column_list(draft_keys)
            .into_iter()
            .filter(|k| list_contains(seed.columns, k))
            .collect();
        let keys = if valid_keys.is_empty() {
            propose_key_column(
                seed.columns,
                seed.cursor_column,
                seed.sample_rows,
                seed.facts,
            )
            .into_iter()
            .collect()
        } else {
            valid_keys
        };
        Self {
            mode: PatchMode::ExistingTable,
            patch_table,
            patch_rel_path,
            keys,
            edits: Vec::new(),
            selected_cell: None,
            inline_edit: None,
            inserting: None,
            other_tables: seed.other_tables,
            existing_table: chosen,
            notice: None,
            key_uniqueness_error: None,
            verified_unique_keys: None,
            confirm_discard: false,
            column_types: seed.column_types,
            drawn_preview: None,
            next_insert_id: 1,
            cell_value_was_focused: false,
            inline_was_focused: false,
            insert_was_focused: false,
            revision: 0,
        }
    }

    /// Record a non-discard notice and disarm any pending discard confirmation.
    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.notice = Some(msg.into());
        self.confirm_discard = false;
    }

    /// Clear the current notice and disarm any pending discard confirmation.
    pub fn clear_notice(&mut self) {
        self.notice = None;
        self.confirm_discard = false;
    }

    /// Arm the discard confirmation prompt.
    pub fn arm_discard_confirm(&mut self, msg: String) {
        self.notice = Some(msg);
        self.confirm_discard = true;
    }

    /// Whether the discard confirmation prompt itself is currently active and
    /// visible (not cleared or replaced via `set_notice`/`clear_notice`).
    #[must_use]
    pub const fn discard_prompt_active(&self) -> bool {
        self.confirm_discard && self.notice.is_some()
    }

    /// Ordered `insert_id` values of staged `Insert` rows in `self.edits`.
    #[must_use]
    pub fn insert_ids(&self) -> Vec<u64> {
        self.edits
            .iter()
            .filter_map(|edit| (edit.action == RowEditAction::Insert).then_some(edit.insert_id))
            .collect()
    }

    /// Stable `insert_id` occupying drawn grid row `row` in `self.drawn_preview`.
    #[must_use]
    fn drawn_insert_id_at_row(&self, row: u64) -> Option<u64> {
        let (total, insert_ids) = self.drawn_preview.as_ref()?;
        let count = insert_ids.len() as u64;
        if count == 0 || *total < count {
            return None;
        }
        let first_insert_row = *total - count;
        if row < first_insert_row || row >= *total {
            return None;
        }
        insert_ids.get((row - first_insert_row) as usize).copied()
    }

    /// Whether drawn row `row` belongs to a staged `Insert` that has already
    /// been deleted while its preview refresh is still in flight.
    #[must_use]
    fn is_deleted_insert_row(&self, row: Option<u64>) -> bool {
        let Some(target_id) = row.and_then(|r| self.drawn_insert_id_at_row(r)) else {
            return false;
        };
        !self
            .edits
            .iter()
            .any(|edit| edit.action == RowEditAction::Insert && edit.insert_id == target_id)
    }

    /// Index in `self.edits` of the staged `Insert` rendered at grid row `row`.
    /// `patch-rows` appends staged inserts after surviving base rows via
    /// `UNION ALL BY NAME` in `self.edits` order, so `drawn_preview` maps rows
    /// `total - k .. total` back to their staged `Insert` IDs even while a
    /// newer edit's preview read is still in flight.
    #[must_use]
    pub fn insert_index_at_row(&self, row: u64) -> Option<usize> {
        let target_id = self.drawn_insert_id_at_row(row)?;
        self.edits
            .iter()
            .position(|edit| edit.action == RowEditAction::Insert && edit.insert_id == target_id)
    }

    /// Resolve whether the grid row `(row, row_values)` is a staged `Insert`:
    /// uses exact drawn-page position identity from `drawn_preview` when a
    /// preview page has answered, and falls back to value matching when no
    /// preview page has answered yet.
    #[must_use]
    pub fn resolve_insert_index(
        &self,
        row: Option<u64>,
        row_values: &BTreeMap<String, Option<String>>,
    ) -> Option<usize> {
        if let (Some(r), Some(_)) = (row, &self.drawn_preview) {
            return self.insert_index_at_row(r);
        }
        self.find_matching_insert(row_values)
    }

    /// Index in `self.edits` of a staged `Insert` whose values match
    /// `row_values`, when the grid cursor is on a newly inserted row.
    #[must_use]
    pub fn find_matching_insert(
        &self,
        row_values: &BTreeMap<String, Option<String>>,
    ) -> Option<usize> {
        if row_values.is_empty() {
            return None;
        }
        self.edits.iter().enumerate().rev().find_map(|(idx, edit)| {
            if edit.action != RowEditAction::Insert {
                return None;
            }
            let row_matches = row_values.iter().all(|(col, rendered)| {
                cell_values_match(row_get(&edit.changes, col), rendered.as_deref())
            });
            let staged_matches = edit.changes.iter().all(|(col, staged)| {
                cell_values_match(staged.as_deref(), row_get(row_values, col))
            });
            (row_matches && staged_matches).then_some(idx)
        })
    }

    /// Whether `column` is currently one of the key columns.
    #[must_use]
    pub fn is_key(&self, column: &str) -> bool {
        list_contains(&self.keys, column)
    }

    /// Distinct non-key columns touched by any `Update` or `Replace` edit, in
    /// `table_columns` order.
    #[must_use]
    pub fn patched_columns(&self, table_columns: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for col in table_columns {
            if self.is_key(col) {
                continue;
            }
            let touched = self.edits.iter().any(|edit| {
                matches!(edit.action, RowEditAction::Update | RowEditAction::Replace)
                    && edit
                        .changes
                        .keys()
                        .any(|changed| changed.eq_ignore_ascii_case(col))
            });
            if touched {
                out.push(col.clone());
            }
        }
        out
    }

    /// Whether any staged edit inserts a new row.
    #[must_use]
    pub fn has_inserts(&self) -> bool {
        self.edits
            .iter()
            .any(|edit| edit.action == RowEditAction::Insert)
    }

    /// Keep `selected_cell` aligned with `cursor` and the current row values
    /// without overwriting text the analyst is actively typing.
    pub fn sync_selected_cell(
        &mut self,
        cursor: Option<GridCursor>,
        columns: &[String],
        row_values: Option<BTreeMap<String, Option<String>>>,
    ) {
        let (Some(at), Some(values)) = (cursor, row_values) else {
            self.selected_cell = None;
            return;
        };
        let Some(column) = columns.get(at.col).cloned() else {
            self.selected_cell = None;
            return;
        };
        let current_val = row_get(&values, &column).map(str::to_string);
        match &mut self.selected_cell {
            Some(sel) if sel.row == at.row && sel.col == at.col && sel.column == column => {
                sel.row_values = values;
                if sel.synced_value != current_val {
                    sel.editor_text = current_val.clone().unwrap_or_default();
                    sel.synced_value = current_val;
                }
            }
            _ => {
                self.selected_cell = Some(SelectedCell {
                    row: at.row,
                    col: at.col,
                    column,
                    row_values: values,
                    editor_text: current_val.clone().unwrap_or_default(),
                    synced_value: current_val,
                });
            }
        }
    }

    /// Begin editing `cell` directly in place on the grid. Key columns cannot
    /// be edited in place and record a calm notice instead.
    pub fn begin_inline_edit(
        &mut self,
        cell: GridCursor,
        columns: &[String],
        row_values: BTreeMap<String, Option<String>>,
    ) {
        if self.mode != PatchMode::Grid {
            return;
        }
        let Some(column) = columns.get(cell.col).cloned() else {
            return;
        };
        if self.is_deleted_insert_row(Some(cell.row)) {
            return;
        }
        let target_insert_id = self
            .resolve_insert_index(Some(cell.row), &row_values)
            .map(|idx| self.edits[idx].insert_id);
        if self.is_key(&column) && target_insert_id.is_none() {
            self.set_notice(format!(
                "{column} is a key column: uncheck it under Key columns to edit it."
            ));
            return;
        }
        let text = row_get(&row_values, &column)
            .unwrap_or_default()
            .to_string();
        self.clear_notice();
        self.inline_edit = Some(InlineCellEdit {
            row: cell.row,
            col: cell.col,
            column,
            row_values,
            target_insert_id,
            text,
            needs_focus: true,
        });
    }

    /// Whether `drawn_row` at the open inline editor's grid row still carries
    /// the same row identity (same staged `Insert` ID or same base-row key
    /// tuple) as when editing began. When the identity still matches, refreshes
    /// `inline.row_values` so a post-commit preview update on another column of
    /// the same row leaves the inline editor open without committing half-typed
    /// text.
    pub fn sync_inline_row_identity(
        &mut self,
        drawn_row: &BTreeMap<String, Option<String>>,
    ) -> bool {
        let Some(inline) = self.inline_edit.as_ref() else {
            return true;
        };
        let row = inline.row;
        let target_insert_id = inline.target_insert_id;
        let drawn_insert_id = self
            .resolve_insert_index(Some(row), drawn_row)
            .map(|idx| self.edits[idx].insert_id);
        let same_row = match target_insert_id {
            Some(id) => drawn_insert_id == Some(id),
            None => {
                drawn_insert_id.is_none()
                    && !self.is_deleted_insert_row(Some(row))
                    && if self.keys.is_empty() {
                        drawn_row == &inline.row_values
                    } else {
                        key_tuple(drawn_row, &self.keys)
                            == key_tuple(&inline.row_values, &self.keys)
                    }
            }
        };
        if same_row {
            if let Some(inline) = self.inline_edit.as_mut() {
                inline.row_values.clone_from(drawn_row);
            }
        }
        same_row
    }

    /// Commit the open inline cell edit into `self.edits` using the row
    /// identity captured when the editor opened. Returns `true` if an inline
    /// edit was open (and handled).
    pub fn commit_inline_edit(&mut self) -> bool {
        self.inline_was_focused = false;
        let Some(inline) = self.inline_edit.take() else {
            return false;
        };
        self.confirm_discard = false;
        let res = match inline.target_insert_id {
            Some(insert_id) => {
                if let Some(insert_idx) = self
                    .edits
                    .iter()
                    .position(|e| e.action == RowEditAction::Insert && e.insert_id == insert_id)
                {
                    self.commit_cell_edit_resolved(
                        Some(insert_idx),
                        &inline.row_values,
                        &inline.column,
                        Some(inline.text),
                    )
                } else {
                    Ok(())
                }
            }
            None => self.commit_cell_edit_resolved(
                None,
                &inline.row_values,
                &inline.column,
                Some(inline.text),
            ),
        };
        if let Err(why) = res {
            self.set_notice(why);
        }
        true
    }

    /// Cancel the open inline cell edit without recording a change.
    pub fn cancel_inline_edit(&mut self) -> bool {
        self.inline_was_focused = false;
        self.confirm_discard = false;
        self.inline_edit.take().is_some()
    }

    /// Stage a cell update (`Some(value)`) or explicit null (`None`) on the
    /// row described by `row_values` (without a known grid row index).
    pub fn commit_cell_edit(
        &mut self,
        row_values: &BTreeMap<String, Option<String>>,
        column: &str,
        new_value: Option<String>,
    ) -> Result<(), String> {
        self.commit_cell_edit_at(None, row_values, column, new_value)
    }

    /// Stage a cell update (`Some(value)`) or explicit null (`None`) on the
    /// row at `row` described by `row_values`. Editing a cell on a staged
    /// inserted row updates that `Insert` directly instead of creating a
    /// base-row patch. Clearing a non-text column (`""`) normalises to `None`
    /// (`NULL`) so inline clearing does not emit `CAST('' AS BIGINT)`
    /// (`clearing_non_text_cell_stages_replace_null_while_varchar_keeps_empty_string`).
    /// Committing an unchanged value (including empty text on a `NULL` cell) is
    /// a no-op and stages no edit
    /// (`committing_unchanged_or_empty_null_cell_stages_no_edit`).
    pub fn commit_cell_edit_at(
        &mut self,
        row: Option<u64>,
        row_values: &BTreeMap<String, Option<String>>,
        column: &str,
        new_value: Option<String>,
    ) -> Result<(), String> {
        if self.is_deleted_insert_row(row) {
            return Ok(());
        }
        let target_insert = self.resolve_insert_index(row, row_values);
        self.commit_cell_edit_resolved(target_insert, row_values, column, new_value)
    }

    fn commit_cell_edit_resolved(
        &mut self,
        target_insert: Option<usize>,
        row_values: &BTreeMap<String, Option<String>>,
        column: &str,
        new_value: Option<String>,
    ) -> Result<(), String> {
        let new_value = if new_value.as_deref() == Some("") {
            let col_ty = storage_for(column, &[], &self.column_types);
            if col_ty.as_deref().is_some_and(|ty| !is_string_storage(ty)) {
                None
            } else {
                new_value
            }
        } else {
            new_value
        };
        let is_noop = |orig: Option<&str>, next: Option<&str>| match (orig, next) {
            (None, None | Some("")) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        if let Some(insert_idx) = target_insert {
            let rendered_orig = row_get(row_values, column);
            let staged_orig = row_get(&self.edits[insert_idx].changes, column);
            if is_noop(staged_orig, new_value.as_deref())
                || (cell_values_match(staged_orig, rendered_orig)
                    && is_noop(rendered_orig, new_value.as_deref()))
            {
                self.clear_notice();
                return Ok(());
            }
            let mut next_changes = self.edits[insert_idx].changes.clone();
            let existing_key = next_changes
                .keys()
                .find(|k| k.eq_ignore_ascii_case(column))
                .cloned()
                .unwrap_or_else(|| column.to_string());
            next_changes.insert(existing_key, new_value);
            if next_changes.values().all(Option::is_none) {
                return Err(
                    "An inserted row needs at least one non-null value; delete the row instead."
                        .to_string(),
                );
            }
            self.edits[insert_idx].changes = next_changes;
            self.clear_notice();
            self.revision += 1;
            return Ok(());
        }
        let staged_base_orig: Option<Option<&str>> = if self.keys.is_empty() {
            None
        } else {
            key_tuple(row_values, &self.keys).and_then(|target_key| {
                self.edits.iter().find_map(|edit| {
                    if !matches!(edit.action, RowEditAction::Update | RowEditAction::Replace)
                        || key_tuple(&edit.base_row, &self.keys).as_ref() != Some(&target_key)
                    {
                        return None;
                    }
                    edit.changes
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(column))
                        .map(|(_, v)| v.as_deref())
                })
            })
        };
        let effective_orig = staged_base_orig.unwrap_or_else(|| row_get(row_values, column));
        if is_noop(effective_orig, new_value.as_deref()) {
            self.clear_notice();
            return Ok(());
        }
        if let Some(err) = &self.key_uniqueness_error {
            return Err(err.clone());
        }
        if self.keys.is_empty() {
            return Err("Choose at least one key column before editing cells.".to_string());
        }
        if self.is_key(column) {
            return Err(format!(
                "{column} is a key column and cannot be patched in place."
            ));
        }
        let Some(target_key) = key_tuple(row_values, &self.keys) else {
            return Err(format!(
                "Cannot edit a row with a NULL key ({}).",
                self.keys.join(", ")
            ));
        };
        self.notice = None;
        self.confirm_discard = false;
        if let Some(existing) = self.edits.iter_mut().find(|edit| {
            edit.action != RowEditAction::Insert
                && key_tuple(&edit.base_row, &self.keys).as_ref() == Some(&target_key)
        }) {
            if existing.action == RowEditAction::Delete {
                existing.changes.clear();
            }
            existing.changes.insert(column.to_string(), new_value);
            existing.action = if existing.changes.values().any(Option::is_none) {
                RowEditAction::Replace
            } else {
                RowEditAction::Update
            };
        } else {
            let mut changes = BTreeMap::new();
            let action = if new_value.is_none() {
                RowEditAction::Replace
            } else {
                RowEditAction::Update
            };
            changes.insert(column.to_string(), new_value);
            self.edits.push(RowEdit {
                action,
                insert_id: 0,
                base_row: row_values.clone(),
                changes,
            });
        }
        self.revision += 1;
        Ok(())
    }

    /// Stage deletion of the row described by `row_values` (without a known
    /// grid row index).
    pub fn delete_row(
        &mut self,
        row_values: &BTreeMap<String, Option<String>>,
    ) -> Result<(), String> {
        self.delete_row_at(None, row_values)
    }

    /// Stage deletion of the row at `row` described by `row_values`. Deleting a
    /// staged inserted row removes that `Insert` directly instead of staging a
    /// base-row `Delete`.
    pub fn delete_row_at(
        &mut self,
        row: Option<u64>,
        row_values: &BTreeMap<String, Option<String>>,
    ) -> Result<(), String> {
        if self.is_deleted_insert_row(row) {
            return Ok(());
        }
        if let Some(insert_idx) = self.resolve_insert_index(row, row_values) {
            self.edits.remove(insert_idx);
            self.inline_edit = None;
            self.notice = None;
            self.confirm_discard = false;
            self.revision += 1;
            return Ok(());
        }
        if let Some(err) = &self.key_uniqueness_error {
            return Err(err.clone());
        }
        if self.keys.is_empty() {
            return Err("Choose at least one key column before deleting rows.".to_string());
        }
        let Some(target_key) = key_tuple(row_values, &self.keys) else {
            return Err(format!(
                "Cannot delete a row with a NULL key ({}).",
                self.keys.join(", ")
            ));
        };
        self.notice = None;
        self.confirm_discard = false;
        if let Some(existing) = self.edits.iter_mut().find(|edit| {
            edit.action != RowEditAction::Insert
                && key_tuple(&edit.base_row, &self.keys).as_ref() == Some(&target_key)
        }) {
            existing.action = RowEditAction::Delete;
            existing.changes.clear();
        } else {
            self.edits.push(RowEdit {
                action: RowEditAction::Delete,
                insert_id: 0,
                base_row: row_values.clone(),
                changes: BTreeMap::new(),
            });
        }
        self.revision += 1;
        Ok(())
    }

    /// Stage insertion of a new row with the provided column values.
    pub fn insert_row(&mut self, values: BTreeMap<String, Option<String>>) -> Result<(), String> {
        if values.values().all(Option::is_none) {
            return Err("Enter at least one value for the inserted row.".to_string());
        }
        self.clear_notice();
        let insert_id = self.next_insert_id;
        self.next_insert_id += 1;
        self.edits.push(RowEdit {
            action: RowEditAction::Insert,
            insert_id,
            base_row: BTreeMap::new(),
            changes: values,
        });
        self.revision += 1;
        Ok(())
    }

    /// Remove the staged edit at `index`.
    pub fn remove_edit(&mut self, index: usize) {
        if index < self.edits.len() {
            self.edits.remove(index);
            self.inline_edit = None;
            self.notice = None;
            self.confirm_discard = false;
            self.revision += 1;
        }
    }

    /// Clear all staged edits.
    pub fn clear_edits(&mut self) {
        if !self.edits.is_empty() {
            self.edits.clear();
            self.inline_edit = None;
            self.notice = None;
            self.confirm_discard = false;
            self.revision += 1;
        }
    }

    /// Toggle `column` in `self.keys`, keeping `keys` in `table_columns` order.
    /// Adding a column is refused with a notice when a staged base-row edit has
    /// `NULL` in that column
    /// (`toggle_key_refuses_adding_column_that_is_null_on_staged_edit`) or
    /// stages a change to that column
    /// (`toggle_key_refuses_adding_column_with_staged_edits`).
    pub fn toggle_key(&mut self, column: &str, table_columns: &[String]) {
        let formatted = format_column_list(&self.keys);
        let toggled = toggle_in_table_order(&formatted, column, table_columns);
        let next_keys = parse_column_list(&toggled);
        let adding = !self.is_key(column) && list_contains(&next_keys, column);
        if adding {
            let null_affected = self
                .edits
                .iter()
                .filter(|edit| {
                    edit.action != RowEditAction::Insert
                        && key_tuple(&edit.base_row, &next_keys).is_none()
                })
                .count();
            if null_affected > 0 {
                self.set_notice(format!(
                    "Cannot add {column} as a key column: {null_affected} staged edit(s) have NULL in {column}. Undo those edits first."
                ));
                return;
            }
            let changed_affected = self
                .edits
                .iter()
                .filter(|edit| {
                    matches!(edit.action, RowEditAction::Update | RowEditAction::Replace)
                        && edit
                            .changes
                            .keys()
                            .any(|col| col.eq_ignore_ascii_case(column))
                })
                .count();
            if changed_affected > 0 {
                self.set_notice(format!(
                    "Cannot add {column} as a key column: {changed_affected} staged edit(s) change {column}. Undo those edits first."
                ));
                return;
            }
        }
        self.keys = next_keys;
        if self.is_key(column)
            && self
                .inline_edit
                .as_ref()
                .is_some_and(|inline| inline.column.eq_ignore_ascii_case(column))
        {
            self.inline_edit = None;
        }
        self.notice = None;
        self.key_uniqueness_error = None;
        self.verified_unique_keys = None;
        self.confirm_discard = false;
        self.revision += 1;
    }

    /// Update key-uniqueness and row-position state from a `Grid`-mode preview
    /// answer. An unread answer (table over preview limit or `TookTooLong`,
    /// where the prelude did not run) leaves `verified_unique_keys` unset and
    /// sets `key_uniqueness_error` so Keep stays blocked
    /// (`unread_preview_does_not_verify_keys_and_sets_error`).
    pub fn apply_preview_answer(
        &mut self,
        base_table: Option<&str>,
        rows: u64,
        sent_insert_ids: &[u64],
        unread: Option<&str>,
        guard_sent: bool,
    ) {
        if self.mode != PatchMode::Grid {
            return;
        }
        if let Some(reason) = unread {
            self.drawn_preview = None;
            self.verified_unique_keys = None;
            let keys = self.keys.join(", ");
            self.key_uniqueness_error = Some(format!(
                "patch-rows: could not verify key ({keys}) uniqueness because preview was unread ({reason}); narrow the table first or apply an existing patch table."
            ));
            return;
        }
        self.drawn_preview = Some((rows, sent_insert_ids.to_vec()));
        if guard_sent {
            self.key_uniqueness_error = None;
            if let Some(base_table) = base_table {
                if !self.keys.is_empty()
                    && self
                        .verified_unique_keys
                        .as_ref()
                        .is_none_or(|(tbl, keys, _)| {
                            !tbl.eq_ignore_ascii_case(base_table) || *keys != self.keys
                        })
                {
                    self.verified_unique_keys =
                        Some((base_table.to_string(), self.keys.clone(), self.revision));
                }
            }
        }
    }

    /// Whether `self.keys` has been verified unique on `base_table` (either by
    /// an earlier answered guarded preview or by the current answered read).
    #[must_use]
    pub fn keys_verified_for(&self, base_table: Option<&str>, current_guarded_read: bool) -> bool {
        if current_guarded_read {
            return true;
        }
        let Some(base_table) = base_table else {
            return false;
        };
        self.verified_unique_keys
            .as_ref()
            .is_some_and(|(tbl, keys, _)| {
                tbl.eq_ignore_ascii_case(base_table) && *keys == self.keys
            })
    }

    /// Whether `send_draft` should append [`Self::base_key_uniqueness_sql`] to
    /// the warm preview prelude: skipped once `(base_table, self.keys)` has
    /// already been verified at an earlier revision, while preserving identical
    /// prelude text on the verification revision itself so `DraftReads` does
    /// not re-trigger an identical read.
    #[must_use]
    pub fn needs_key_uniqueness_guard(&self, base_table: &str) -> bool {
        match &self.verified_unique_keys {
            Some((tbl, keys, verified_rev))
                if tbl.eq_ignore_ascii_case(base_table) && *keys == self.keys =>
            {
                self.revision == *verified_rev
            }
            _ => true,
        }
    }

    /// Preview-time DuckDB guard checking that `self.keys` are unique across
    /// the full `base_table` so an edit or delete matches one row
    /// (`patch_rows_verifies_full_table_key_uniqueness_past_64_rows` in
    /// `tests/operation_patch_rows.rs`).
    #[must_use]
    pub fn base_key_uniqueness_sql(&self, base_table: &str) -> Option<String> {
        if self.keys.is_empty() || base_table.trim().is_empty() {
            return None;
        }
        let quoted_table = quote_ident(base_table);
        let quoted_keys: Vec<String> = self.keys.iter().map(|k| quote_ident(k)).collect();
        let key_list = quoted_keys.join(", ");
        let not_null = quoted_keys
            .iter()
            .map(|k| format!("{k} IS NOT NULL"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let display_keys = self.keys.join(", ");
        let msg = quote_literal(&format!(
            "patch-rows: key ({display_keys}) is not unique in {base_table}; add another key column so edits match one row"
        ));
        Some(format!(
            "SELECT CASE WHEN EXISTS (SELECT 1 FROM {quoted_table} WHERE {not_null} GROUP BY {key_list} HAVING count(*) > 1) THEN error({msg}) END;\n"
        ))
    }

    /// Synchronise `draft` (`reads` and `values`) from `self`.
    pub fn sync_draft(&self, draft: &mut Draft, table_columns: &[String]) {
        match self.mode {
            PatchMode::Grid => {
                draft.reads = vec![("patch".to_string(), self.patch_table.clone())];
                draft.set("keys", format_column_list(&self.keys));
                let patched = self.patched_columns(table_columns);
                draft.set("columns", format_column_list(&patched));
                draft.set("action_column", ACTION_COLUMN.to_string());
            }
            PatchMode::ExistingTable => {
                draft.reads = self
                    .existing_table
                    .as_ref()
                    .map(|t| vec![("patch".to_string(), t.clone())])
                    .unwrap_or_default();
            }
        }
    }

    /// Populate sensible `ExistingTable` draft defaults when switching from
    /// Grid mode or choosing a different patch table: clears `action_column`
    /// unless the chosen patch table actually carries `__arc_action`, and
    /// proposes shared `keys` and `columns` when the patch table's schema is
    /// known.
    pub fn apply_existing_table_defaults(&self, draft: &mut Draft, base_columns: &[String]) {
        let patch_cols = self
            .existing_table
            .as_deref()
            .and_then(|chosen| {
                self.other_tables
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(chosen))
            })
            .and_then(|(_, cols)| cols.as_deref());

        let has_action = patch_cols
            .is_some_and(|cols| cols.iter().any(|c| c.eq_ignore_ascii_case(ACTION_COLUMN)));
        draft.set(
            "action_column",
            if has_action {
                ACTION_COLUMN.to_string()
            } else {
                String::new()
            },
        );

        if let Some(patch_cols) = patch_cols {
            let shared: Vec<String> = base_columns
                .iter()
                .filter(|col| {
                    !col.eq_ignore_ascii_case(ACTION_COLUMN)
                        && patch_cols.iter().any(|p| p.eq_ignore_ascii_case(col))
                })
                .cloned()
                .collect();
            if !shared.is_empty() {
                let current_keys = parse_column_list(draft.value("keys").unwrap_or_default());
                let kept_keys: Vec<String> = current_keys
                    .into_iter()
                    .filter(|k| list_contains(&shared, k))
                    .collect();
                let keys = if kept_keys.is_empty() {
                    propose_key_column(&shared, None, &[], &[])
                        .into_iter()
                        .collect()
                } else {
                    kept_keys
                };
                let update_cols: Vec<String> = shared
                    .into_iter()
                    .filter(|col| !list_contains(&keys, col))
                    .collect();
                draft.set("keys", format_column_list(&keys));
                draft.set("columns", format_column_list(&update_cols));
            }
        }
    }

    /// DuckDB SQL statement creating `self.patch_table` in memory with the
    /// exact schema and typed values of all staged edits.
    #[must_use]
    pub fn setup_sql(&self, table_columns: &[String], facts: &[ColumnFacts]) -> String {
        let patch_ident = quote_ident(&self.patch_table);
        let patched = self.patched_columns(table_columns);
        let schema_cols: Vec<String> = if self.has_inserts() {
            table_columns
                .iter()
                .filter(|col| {
                    if self.is_key(col)
                        || list_contains(&patched, col)
                        || storage_for(col, facts, &self.column_types).is_some()
                    {
                        return true;
                    }
                    // Omit uncastable nested columns (`LIST`/`STRUCT`/`MAP`)
                    // when no staged insert carries a value for them; arc's
                    // `UNION ALL BY NAME` fills omitted columns with a properly
                    // typed NULL instead of DuckDB typing bare NULL as INTEGER
                    // (`setup_sql_avoids_invalid_cast_for_incomplete_nested_types`).
                    self.edits.iter().any(|edit| {
                        edit.action == RowEditAction::Insert
                            && row_get(&edit.changes, col).is_some()
                    })
                })
                .cloned()
                .collect()
        } else {
            let mut cols = self.keys.clone();
            for col in &patched {
                if !list_contains(&cols, col) {
                    cols.push(col.clone());
                }
            }
            if cols.is_empty() {
                if let Some(first) = table_columns.first() {
                    cols.push(first.clone());
                }
            }
            cols
        };

        if self.edits.is_empty() {
            let mut select_items: Vec<String> = schema_cols
                .iter()
                .map(|col| {
                    let ty = storage_for(col, facts, &self.column_types);
                    format!(
                        "{} AS {}",
                        typed_expr(None, ty.as_deref()),
                        quote_ident(col)
                    )
                })
                .collect();
            select_items.push(format!(
                "CAST(NULL AS VARCHAR) AS {}",
                quote_ident(ACTION_COLUMN)
            ));
            return format!(
                "CREATE OR REPLACE TABLE {patch_ident} AS\nSELECT {}\nWHERE false;\n",
                select_items.join(", ")
            );
        }

        let mut rows_sql = Vec::with_capacity(self.edits.len());
        for edit in &self.edits {
            let mut items = Vec::with_capacity(schema_cols.len() + 1);
            for col in &schema_cols {
                let ty = storage_for(col, facts, &self.column_types);
                let val: Option<&str> = match edit.action {
                    RowEditAction::Insert => row_get(&edit.changes, col),
                    RowEditAction::Delete => {
                        if self.is_key(col) {
                            row_get(&edit.base_row, col)
                        } else {
                            None
                        }
                    }
                    RowEditAction::Update => {
                        if self.is_key(col) {
                            row_get(&edit.base_row, col)
                        } else {
                            row_get(&edit.changes, col)
                        }
                    }
                    RowEditAction::Replace => {
                        if self.is_key(col) {
                            row_get(&edit.base_row, col)
                        } else if let Some((_, changed)) = edit
                            .changes
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(col))
                        {
                            changed.as_deref()
                        } else {
                            // Preserve untouched base values on `replace` rows so
                            // `CASE WHEN action = 'replace' THEN patch.col` does
                            // not overwrite untouched columns with NULL.
                            row_get(&edit.base_row, col)
                        }
                    }
                };
                items.push(format!(
                    "{} AS {}",
                    typed_expr(val, ty.as_deref()),
                    quote_ident(col)
                ));
            }
            items.push(format!(
                "CAST({} AS VARCHAR) AS {}",
                quote_literal(edit.action.as_str()),
                quote_ident(ACTION_COLUMN)
            ));
            rows_sql.push(format!("SELECT {}", items.join(", ")));
        }
        format!(
            "CREATE OR REPLACE TABLE {patch_ident} AS\n{};\n",
            rows_sql.join("\nUNION ALL\n")
        )
    }

    /// Summary counts `(updates_or_replaces, deletes, inserts)`.
    #[must_use]
    pub fn edit_counts(&self) -> (usize, usize, usize) {
        let mut updates = 0;
        let mut deletes = 0;
        let mut inserts = 0;
        for edit in &self.edits {
            match edit.action {
                RowEditAction::Update | RowEditAction::Replace => updates += 1,
                RowEditAction::Delete => deletes += 1,
                RowEditAction::Insert => inserts += 1,
            }
        }
        (updates, deletes, inserts)
    }
}

/// Format a human-readable summary of one staged [`RowEdit`].
fn edit_summary(edit: &RowEdit, keys: &[String]) -> String {
    match edit.action {
        RowEditAction::Insert => {
            let preview = edit
                .changes
                .iter()
                .filter_map(|(k, v)| v.as_ref().map(|val| format!("{k}={val}")))
                .take(3)
                .collect::<Vec<_>>()
                .join(", ");
            format!("insert · {preview}")
        }
        RowEditAction::Delete => {
            let key_str = keys
                .iter()
                .map(|k| format!("{k}={}", row_get(&edit.base_row, k).unwrap_or("NULL")))
                .collect::<Vec<_>>()
                .join(", ");
            format!("delete · {key_str}")
        }
        RowEditAction::Update | RowEditAction::Replace => {
            let key_str = keys
                .iter()
                .map(|k| format!("{k}={}", row_get(&edit.base_row, k).unwrap_or("NULL")))
                .collect::<Vec<_>>()
                .join(", ");
            let changes = edit
                .changes
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_deref().unwrap_or("NULL")))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} · {key_str} → {changes}", edit.action.as_str())
        }
    }
}

/// Draw the full interactive `patch-rows` form in the inspector's Operation
/// section.
pub fn draw_form(
    draft: &mut Draft,
    patch: &mut PatchState,
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
) -> FormEvent {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let warn = chrome::colour(sem.role(meridian_design::Role::Warning).foreground.base);
    let font = ui_font();
    let mut changed = false;
    let mut event = FormEvent::None;
    patch.cell_value_was_focused = false;
    patch.insert_was_focused = false;

    if !patch.discard_prompt_active() {
        patch.confirm_discard = false;
    }
    let keep_label = match patch.mode {
        PatchMode::Grid => "Keep edits",
        PatchMode::ExistingTable => "Keep patch",
    };
    let needs_discard_confirm = patch.mode == PatchMode::Grid && !patch.edits.is_empty();
    let cancel_label = if needs_discard_confirm && patch.discard_prompt_active() {
        "Discard edits"
    } else {
        "Cancel"
    };
    ui.add_space(spacing::SPACE_1);
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new(keep_label).font(font.clone()))
            .clicked()
        {
            event = FormEvent::Keep;
        }
        if ui
            .button(egui::RichText::new(cancel_label).font(font.clone()))
            .clicked()
        {
            if needs_discard_confirm && !patch.discard_prompt_active() {
                patch.arm_discard_confirm(format!(
                    "Click Discard edits (or press Esc again) to discard {} staged edit(s).",
                    patch.edits.len()
                ));
            } else {
                event = FormEvent::Cancel;
            }
        }
    });
    if let Some(why) = &patch.key_uniqueness_error {
        ui.add_space(spacing::SPACE_1);
        ui.label(egui::RichText::new(why).font(font.clone()).color(warn));
    }
    if patch.mode == PatchMode::Grid {
        ui.add_space(spacing::SPACE_1);
    }

    scroll_form(ui, "patch-rows-form", |ui| {
        if !patch.other_tables.is_empty() {
            caption(ui, cx, "SOURCE");
            if let Some(chosen) = choice_row(ui, &PatchMode::OPTIONS, patch.mode.as_str()) {
                patch.mode = match chosen {
                    "table" => PatchMode::ExistingTable,
                    _ => PatchMode::Grid,
                };
                patch.inline_edit = None;
                patch.inserting = None;
                patch.notice = None;
                patch.key_uniqueness_error = None;
                patch.verified_unique_keys = None;
                patch.confirm_discard = false;
                patch.revision += 1;
                patch.sync_draft(draft, cx.begin.columns);
                if patch.mode == PatchMode::ExistingTable {
                    patch.apply_existing_table_defaults(draft, cx.begin.columns);
                }
                changed = true;
            }
        }

        match patch.mode {
            PatchMode::Grid => {
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "SELECTED CELL");
                if let Some(sel) = patch.selected_cell.clone() {
                    let row_num = sel.row + 1;
                    ui.label(
                        egui::RichText::new(format!("Row {row_num} \u{b7} {}", sel.column))
                            .font(font.clone())
                            .color(primary),
                    );
                    let is_inserted = patch
                        .resolve_insert_index(Some(sel.row), &sel.row_values)
                        .is_some();
                    if patch.is_key(&sel.column) && !is_inserted {
                        note(
                            ui,
                            cx,
                            &format!(
                                "{} is a key column (uncheck it below to edit it).",
                                sel.column
                            ),
                        );
                    } else {
                        let mut text = sel.editor_text.clone();
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut text)
                                .id(cell_value_id())
                                .font(font.clone())
                                .hint_text("value (or Set null)")
                                .desired_width(f32::INFINITY),
                        );
                        if resp.has_focus() {
                            patch.cell_value_was_focused = true;
                            patch.confirm_discard = false;
                        }
                        if resp.changed() {
                            if let Some(s) = patch.selected_cell.as_mut() {
                                s.editor_text.clone_from(&text);
                            }
                        }
                        ui.add_space(spacing::SPACE_1);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button(egui::RichText::new("Apply").font(font.clone()))
                                .clicked()
                            {
                                match patch.commit_cell_edit_at(
                                    Some(sel.row),
                                    &sel.row_values,
                                    &sel.column,
                                    Some(text.clone()),
                                ) {
                                    Ok(()) => {
                                        if let Some(s) = patch.selected_cell.as_mut() {
                                            s.synced_value = Some(text.clone());
                                        }
                                        patch.sync_draft(draft, cx.begin.columns);
                                        changed = true;
                                    }
                                    Err(why) => patch.set_notice(why),
                                }
                            }
                            if ui
                                .button(egui::RichText::new("Set null").font(font.clone()))
                                .clicked()
                            {
                                match patch.commit_cell_edit_at(
                                    Some(sel.row),
                                    &sel.row_values,
                                    &sel.column,
                                    None,
                                ) {
                                    Ok(()) => {
                                        if let Some(s) = patch.selected_cell.as_mut() {
                                            s.editor_text.clear();
                                            s.synced_value = None;
                                        }
                                        patch.sync_draft(draft, cx.begin.columns);
                                        changed = true;
                                    }
                                    Err(why) => patch.set_notice(why),
                                }
                            }
                        });
                    }
                    ui.add_space(spacing::SPACE_2);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(egui::RichText::new("Delete row").font(font.clone()))
                            .clicked()
                        {
                            match patch.delete_row_at(Some(sel.row), &sel.row_values) {
                                Ok(()) => {
                                    patch.sync_draft(draft, cx.begin.columns);
                                    changed = true;
                                }
                                Err(why) => patch.set_notice(why),
                            }
                        }
                        if ui
                            .button(egui::RichText::new("+ Insert row").font(font.clone()))
                            .clicked()
                        {
                            let mut fields = BTreeMap::new();
                            for col in cx.begin.columns {
                                fields.insert(col.clone(), String::new());
                            }
                            patch.inserting = Some(fields);
                            patch.clear_notice();
                        }
                    });
                } else {
                    note(
                        ui,
                        cx,
                        "Click a cell in the grid (or double-click to edit in place).",
                    );
                    ui.add_space(spacing::SPACE_1);
                    if ui
                        .button(egui::RichText::new("+ Insert row").font(font.clone()))
                        .clicked()
                    {
                        let mut fields = BTreeMap::new();
                        for col in cx.begin.columns {
                            fields.insert(col.clone(), String::new());
                        }
                        patch.inserting = Some(fields);
                        patch.clear_notice();
                    }
                }

                if let Some(mut fields) = patch.inserting.clone() {
                    ui.add_space(spacing::SPACE_3);
                    caption(ui, cx, "NEW ROW");
                    egui::ScrollArea::vertical()
                        .id_salt("patch-rows-insert-fields")
                        .max_height(140.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for col in cx.begin.columns {
                                let val = fields.entry(col.clone()).or_default();
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(col)
                                            .font(font.clone())
                                            .color(secondary),
                                    );
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(val)
                                            .id(insert_field_id(col))
                                            .font(font.clone())
                                            .hint_text("NULL")
                                            .desired_width(f32::INFINITY),
                                    );
                                    if resp.has_focus() {
                                        patch.insert_was_focused = true;
                                        patch.confirm_discard = false;
                                    }
                                });
                            }
                        });
                    let mut close_insert = false;
                    ui.add_space(spacing::SPACE_1);
                    ui.horizontal(|ui| {
                        if ui
                            .button(egui::RichText::new("Add row").font(font.clone()))
                            .clicked()
                        {
                            let row_map: BTreeMap<String, Option<String>> = cx
                                .begin
                                .columns
                                .iter()
                                .map(|col| {
                                    let raw = fields.get(col).cloned().unwrap_or_default();
                                    let val = (!raw.is_empty()).then_some(raw);
                                    (col.clone(), val)
                                })
                                .collect();
                            match patch.insert_row(row_map) {
                                Ok(()) => {
                                    patch.sync_draft(draft, cx.begin.columns);
                                    changed = true;
                                    close_insert = true;
                                }
                                Err(why) => patch.set_notice(why),
                            }
                        }
                        if ui
                            .button(egui::RichText::new("Cancel").font(font.clone()))
                            .clicked()
                        {
                            close_insert = true;
                        }
                    });
                    if close_insert {
                        patch.inserting = None;
                        patch.confirm_discard = false;
                    } else {
                        patch.inserting = Some(fields);
                    }
                }

                if let Some(why) = &patch.notice {
                    ui.add_space(spacing::SPACE_2);
                    ui.label(egui::RichText::new(why).font(font.clone()).color(warn));
                }

                ui.add_space(spacing::SPACE_3);
                let (updates, deletes, inserts) = patch.edit_counts();
                ui.horizontal(|ui| {
                    caption(ui, cx, &format!("STAGED EDITS ({})", patch.edits.len()));
                    if !patch.edits.is_empty()
                        && ui
                            .button(egui::RichText::new("Clear all").font(font.clone()))
                            .clicked()
                    {
                        patch.clear_edits();
                        patch.sync_draft(draft, cx.begin.columns);
                        changed = true;
                    }
                });
                if patch.edits.is_empty() {
                    note(ui, cx, "Double-click any non-key cell or edit above.");
                } else {
                    note(
                        ui,
                        cx,
                        &format!("{updates} cell edits \u{b7} {deletes} deletes \u{b7} {inserts} inserts"),
                    );
                    if inserts > 0
                        && patch
                            .drawn_preview
                            .as_ref()
                            .is_some_and(|(total, _)| *total > crate::data_grid::PREVIEW_ROWS)
                    {
                        note(
                            ui,
                            cx,
                            "Inserted rows sit at the end of the table, past the first-page preview; undo them below.",
                        );
                    }
                    let mut remove_idx = None;
                    egui::ScrollArea::vertical()
                        .id_salt("patch-rows-staged-list")
                        .max_height(132.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (idx, edit) in patch.edits.iter().enumerate() {
                                let label = edit_summary(edit, &patch.keys);
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button("\u{d7}")
                                        .on_hover_text("Undo this edit")
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                    ui.label(
                                        egui::RichText::new(label)
                                            .font(font.clone())
                                            .color(primary),
                                    );
                                });
                            }
                        });
                    if let Some(idx) = remove_idx {
                        patch.remove_edit(idx);
                        patch.sync_draft(draft, cx.begin.columns);
                        changed = true;
                    }
                }

                ui.add_space(spacing::SPACE_3);
                caption(ui, cx, "KEY COLUMNS (MATCH ROWS BY)");
                if let Some(clicked) =
                    column_checklist(ui, cx, "patch-rows-keys", cx.begin.columns, &patch.keys)
                {
                    patch.toggle_key(&clicked, cx.begin.columns);
                    patch.sync_draft(draft, cx.begin.columns);
                    changed = true;
                }
                if patch.keys.is_empty() {
                    ui.add_space(spacing::SPACE_1);
                    note(ui, cx, "Select at least one key column.");
                }
                ui.add_space(spacing::SPACE_2);
                note(ui, cx, &format!("Saves as {}", patch.patch_rel_path));
            }
            PatchMode::ExistingTable => {
                ui.add_space(spacing::SPACE_3);
                caption(ui, cx, "PATCH TABLE");
                egui::ScrollArea::vertical()
                    .id_salt("patch-rows-existing-tables")
                    .max_height(110.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (name, _) in &patch.other_tables {
                            let selected = patch
                                .existing_table
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(name));
                            let row = list_row(
                                ui,
                                ListRow::new(RowHeight::Dense).selected(selected),
                                |ui, _| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(name)
                                                .font(font.clone())
                                                .color(primary),
                                        )
                                        .selectable(false),
                                    );
                                },
                            );
                            if row.clicked() && !selected {
                                patch.existing_table = Some(name.clone());
                                patch.revision += 1;
                                patch.sync_draft(draft, cx.begin.columns);
                                patch.apply_existing_table_defaults(draft, cx.begin.columns);
                                changed = true;
                            }
                        }
                    });

                ui.add_space(spacing::SPACE_3);
                caption(ui, cx, "KEY COLUMNS");
                let keys = parse_column_list(draft.value("keys").unwrap_or_default());
                if let Some(clicked) =
                    column_checklist(ui, cx, "patch-rows-existing-keys", cx.begin.columns, &keys)
                {
                    let next = toggle_in_table_order(
                        draft.value("keys").unwrap_or_default(),
                        &clicked,
                        cx.begin.columns,
                    );
                    draft.set("keys", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_3);
                caption(ui, cx, "COLUMNS TO UPDATE");
                let cols = parse_column_list(draft.value("columns").unwrap_or_default());
                if let Some(clicked) =
                    column_checklist(ui, cx, "patch-rows-existing-cols", cx.begin.columns, &cols)
                {
                    let next = toggle_in_table_order(
                        draft.value("columns").unwrap_or_default(),
                        &clicked,
                        cx.begin.columns,
                    );
                    draft.set("columns", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_3);
                caption(ui, cx, "ACTION COLUMN (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "action_column",
                    "patch-rows-action-col",
                    "__arc_action",
                ) {
                    draft.set("action_column", text);
                    changed = true;
                }
            }
        }
    });

    if event != FormEvent::None {
        event
    } else if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("patch-rows")))?;
    let key = propose_key_column(b.columns, b.column, &[], b.facts)
        .ok_or_else(|| format!("{} needs a column.", super::title("patch-rows")))?;
    let mut draft = Draft::empty("patch-rows");
    draft.on = Some(table.to_string());
    draft.reads = vec![(
        "patch".to_string(),
        format!("{}_patch", table.to_lowercase()),
    )];
    draft.set("keys", format_column_list(&[key]));
    draft.set("action_column", ACTION_COLUMN.to_string());
    Ok(draft)
}

/// Fallback `OperationUi::form` hook; `OperationPane` routes live `patch-rows`
/// sessions through [`draw_form`] with [`PatchState`].
fn form_fallback(_draft: &mut Draft, _ui: &mut egui::Ui, _cx: &FormCx<'_>) -> FormEvent {
    FormEvent::None
}

static UI: OperationUi = OperationUi {
    long_name: "patch-rows",
    verb: "patch-rows",
    stage: Stage::Shape,
    icon: "cursor-text",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form_fallback),
    name: NameRule {
        word: "patched",
        from: By::Nothing,
        with_by: false,
    },
};

/// `patch-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::test_fact;

    fn row(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.map(str::to_string)))
            .collect()
    }

    #[test]
    fn propose_key_prefers_id_then_unique_non_null_column() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let rows = vec![
            row(&[("city", Some("Alameda")), ("house_age", Some("28"))]),
            row(&[("city", Some("Marin")), ("house_age", None)]),
        ];
        assert_eq!(
            propose_key_column(&cols, Some("house_age"), &rows, &[]).as_deref(),
            Some("city")
        );

        let cols_with_id = vec!["name".to_string(), "row_id".to_string()];
        assert_eq!(
            propose_key_column(&cols_with_id, Some("name"), &[], &[]).as_deref(),
            Some("row_id")
        );

        // A non-unique `id` column (moments.distinct < rows) is skipped in favour
        // of a verified unique column without any UI-thread query.
        let cols_dup_id = vec!["id".to_string(), "seq".to_string()];
        let moments_with = |distinct: u64| brightfield_engine::ColumnMoments {
            mean: 35.0,
            median: 35.0,
            upper_quartile: None,
            p5: None,
            lower_quartile: None,
            p95: None,
            skew: None,
            sd: Some(20.0),
            distinct,
            min: 1.0,
            max: 70.0,
            distribution: brightfield_engine::Distribution::Bins(Vec::new()),
        };
        let mut id_fact = test_fact("id", "BIGINT");
        id_fact.rows = 70;
        id_fact.nulls = 0;
        id_fact.moments = Some(moments_with(69));
        let mut seq_fact = test_fact("seq", "BIGINT");
        seq_fact.rows = 70;
        seq_fact.nulls = 0;
        seq_fact.moments = Some(moments_with(70));
        assert_eq!(
            propose_key_column(&cols_dup_id, Some("id"), &[], &[id_fact, seq_fact]).as_deref(),
            Some("seq")
        );

        let dup_rows = vec![
            row(&[("id", Some("1")), ("seq", Some("1"))]),
            row(&[("id", Some("1")), ("seq", Some("2"))]),
        ];
        assert_eq!(
            propose_key_column(&cols_dup_id, Some("id"), &dup_rows, &[]).as_deref(),
            Some("seq")
        );
    }

    #[test]
    fn patch_state_builds_typed_sql_for_update_replace_delete_and_insert() {
        let cols = vec![
            "city".to_string(),
            "house_age".to_string(),
            "rooms".to_string(),
        ];
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
            test_fact("rooms", "BIGINT"),
        ];
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("city"),
            sample_rows: &[row(&[
                ("city", Some("Alameda")),
                ("house_age", Some("28")),
                ("rooms", Some("5")),
            ])],
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        assert_eq!(state.patch_table, "with_nulls_patch");
        assert_eq!(state.patch_rel_path, "patches/with_nulls_patch.parquet");
        assert_eq!(state.keys, vec!["city"]);

        // Empty setup SQL creates a typed empty patch table.
        let empty_sql = state.setup_sql(&cols, &facts);
        assert!(empty_sql.contains("WHERE false;"), "{empty_sql}");

        // Update cell on Alameda, set null (replace) on Marin, delete Sonoma, insert Napa.
        let r1 = row(&[
            ("city", Some("Alameda")),
            ("house_age", Some("28")),
            ("rooms", Some("5")),
        ]);
        let r2 = row(&[
            ("city", Some("Marin")),
            ("house_age", Some("35")),
            ("rooms", Some("7")),
        ]);
        let r3 = row(&[
            ("city", Some("Sonoma")),
            ("house_age", Some("12")),
            ("rooms", Some("4")),
        ]);
        state
            .commit_cell_edit(&r1, "house_age", Some("30".to_string()))
            .expect("update");
        state
            .commit_cell_edit(&r2, "rooms", None)
            .expect("replace null");
        state.delete_row(&r3).expect("delete");
        state
            .insert_row(row(&[
                ("city", Some("Napa")),
                ("house_age", Some("15")),
                ("rooms", Some("6")),
            ]))
            .expect("insert");

        assert_eq!(state.edit_counts(), (2, 1, 1));
        assert_eq!(state.patched_columns(&cols), vec!["house_age", "rooms"]);

        let sql = state.setup_sql(&cols, &facts);
        assert!(
            sql.contains("CAST('Alameda' AS VARCHAR) AS \"city\""),
            "{sql}"
        );
        assert!(
            sql.contains("CAST('30' AS BIGINT) AS \"house_age\""),
            "{sql}"
        );
        // Replace row on Marin preserves untouched base `house_age = 35` while setting `rooms = NULL`.
        assert!(
            sql.contains("CAST('Marin' AS VARCHAR) AS \"city\", CAST('35' AS BIGINT) AS \"house_age\", CAST(NULL AS BIGINT) AS \"rooms\", CAST('replace' AS VARCHAR)"),
            "{sql}"
        );
        assert!(sql.contains("CAST('delete' AS VARCHAR)"), "{sql}");
        assert!(sql.contains("CAST('insert' AS VARCHAR)"), "{sql}");

        // Refuses editing a key column.
        assert!(state
            .commit_cell_edit(&r1, "city", Some("Oakland".to_string()))
            .is_err());
    }

    #[test]
    fn free_patch_table_name_avoids_case_insensitive_clashes() {
        let taken: BTreeSet<String> = ["with_nulls_patch", "WITH_NULLS_PATCH_2"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert_eq!(
            free_patch_table_name("with_nulls", &taken),
            "with_nulls_patch_3"
        );
    }

    #[test]
    fn editing_and_deleting_an_inserted_row_modifies_or_removes_the_insert() {
        let cols = vec![
            "city".to_string(),
            "house_age".to_string(),
            "income".to_string(),
        ];
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("city"),
            sample_rows: &[row(&[
                ("city", Some("Alameda")),
                ("house_age", Some("28")),
                ("income", Some("4.5")),
            ])],
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state
            .insert_row(row(&[
                ("city", Some("Napa")),
                ("house_age", Some("15")),
                ("income", Some("4")),
            ]))
            .expect("insert");

        // Preview grid may format DOUBLE `4` as `4.0`.
        let rendered_insert = row(&[
            ("city", Some("Napa")),
            ("house_age", Some("15")),
            ("income", Some("4.0")),
        ]);
        assert_eq!(state.find_matching_insert(&rendered_insert), Some(0));

        // Editing a cell (even the key column) on an inserted row mutates the Insert.
        state
            .commit_cell_edit(&rendered_insert, "city", Some("Napa Valley".to_string()))
            .expect("edit inserted key");
        assert_eq!(state.edits.len(), 1);
        assert_eq!(state.edits[0].action, RowEditAction::Insert);
        assert_eq!(
            row_get(&state.edits[0].changes, "city"),
            Some("Napa Valley")
        );

        let updated_rendered = row(&[
            ("city", Some("Napa Valley")),
            ("house_age", Some("15")),
            ("income", Some("4.0")),
        ]);
        state
            .delete_row(&updated_rendered)
            .expect("delete inserted row");
        assert!(state.edits.is_empty(), "deleting an insert removes it");
    }

    #[test]
    fn switching_to_existing_table_clears_action_column_and_proposes_shared_columns() {
        let base_cols = vec![
            "city".to_string(),
            "house_age".to_string(),
            "rooms".to_string(),
        ];
        let other = vec![
            (
                "plain_corrections".to_string(),
                Some(vec!["city".to_string(), "house_age".to_string()]),
            ),
            (
                "full_patch".to_string(),
                Some(vec![
                    "city".to_string(),
                    "rooms".to_string(),
                    ACTION_COLUMN.to_string(),
                ]),
            ),
        ];
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &base_cols,
            cursor_column: Some("city"),
            sample_rows: &[],
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: other,
        });
        let mut draft = Draft::empty("patch-rows");
        draft.on = Some("with_nulls".to_string());
        state.sync_draft(&mut draft, &base_cols);
        assert_eq!(draft.value("action_column"), Some(ACTION_COLUMN));

        // Switching to a plain patch table without `__arc_action` clears action_column
        // and proposes shared keys + update columns.
        state.mode = PatchMode::ExistingTable;
        state.sync_draft(&mut draft, &base_cols);
        state.apply_existing_table_defaults(&mut draft, &base_cols);
        assert_eq!(
            draft.reads,
            vec![("patch".to_string(), "plain_corrections".to_string())]
        );
        assert_eq!(draft.value("action_column"), Some(""));
        assert_eq!(draft.value("keys"), Some("city"));
        assert_eq!(draft.value("columns"), Some("house_age"));

        // Selecting a table that carries `__arc_action` restores action_column and
        // proposes its shared columns.
        state.existing_table = Some("full_patch".to_string());
        state.sync_draft(&mut draft, &base_cols);
        state.apply_existing_table_defaults(&mut draft, &base_cols);
        assert_eq!(draft.value("action_column"), Some(ACTION_COLUMN));
        assert_eq!(draft.value("keys"), Some("city"));
        assert_eq!(draft.value("columns"), Some("rooms"));
    }

    #[test]
    fn setup_sql_uses_column_types_when_facts_are_empty() {
        let cols = vec!["order".to_string(), "house_age".to_string()];
        let mut col_types = BTreeMap::new();
        col_types.insert("order".to_string(), "BIGINT".to_string());
        col_types.insert("house_age".to_string(), "BIGINT".to_string());

        let mut state = PatchState::new(PatchSeed {
            table: "hidden_city",
            columns: &cols,
            cursor_column: Some("order"),
            sample_rows: &[row(&[("order", Some("1")), ("house_age", Some("28"))])],
            facts: &[],
            column_types: col_types,
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state
            .commit_cell_edit(
                &row(&[("order", Some("1")), ("house_age", Some("28"))]),
                "house_age",
                Some("31".to_string()),
            )
            .expect("edit");

        let sql = state.setup_sql(&cols, &[]);
        assert!(
            sql.contains("CAST('1' AS BIGINT) AS \"order\""),
            "numeric key must stay BIGINT without ColumnFacts: {sql}"
        );
        assert!(
            sql.contains("CAST('31' AS BIGINT) AS \"house_age\""),
            "numeric column must stay BIGINT without ColumnFacts: {sql}"
        );
    }

    #[test]
    fn committing_unchanged_or_empty_null_cell_stages_no_edit() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let row_with_null = row(&[("city", Some("Berkeley")), ("house_age", None)]);
        let row_with_val = row(&[("city", Some("Alameda")), ("house_age", Some("28"))]);
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("city"),
            sample_rows: &[row_with_val.clone(), row_with_null.clone()],
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        // Empty text committed on a NULL cell (e.g. double-click + Enter) stages nothing.
        state
            .commit_cell_edit(&row_with_null, "house_age", Some(String::new()))
            .expect("noop empty on null");
        // Set null on an already-NULL cell stages nothing.
        state
            .commit_cell_edit(&row_with_null, "house_age", None)
            .expect("noop null on null");
        // Unchanged text on a non-NULL cell stages nothing.
        state
            .commit_cell_edit(&row_with_val, "house_age", Some("28".to_string()))
            .expect("noop unchanged");
        assert!(
            state.edits.is_empty(),
            "expected no edits: {:?}",
            state.edits
        );
        assert_eq!(state.revision, 0);

        // Changing a non-NULL value to empty string or NULL still stages an edit.
        state
            .commit_cell_edit(&row_with_val, "house_age", None)
            .expect("explicit null on non-null");
        assert_eq!(state.edits.len(), 1);
        assert_eq!(state.edits[0].action, RowEditAction::Replace);

        // Base-row edits and deletes are refused while key uniqueness error is active.
        state.key_uniqueness_error = Some("patch-rows: key (city) is not unique".to_string());
        assert!(state
            .commit_cell_edit(&row_with_val, "house_age", Some("40".to_string()))
            .is_err());
        assert!(state.delete_row(&row_with_val).is_err());
        let guard = state
            .base_key_uniqueness_sql("with_nulls")
            .expect("uniqueness guard SQL");
        assert!(
            guard.contains("GROUP BY \"city\" HAVING count(*) > 1"),
            "{guard}"
        );

        // Key-uniqueness guard caching skips repeated scans on later edits under
        // the same keys, and re-arms whenever keys change.
        state.key_uniqueness_error = None;
        assert!(state.needs_key_uniqueness_guard("with_nulls"));
        state.verified_unique_keys =
            Some(("with_nulls".to_string(), state.keys.clone(), state.revision));
        assert!(
            state.needs_key_uniqueness_guard("with_nulls"),
            "same revision keeps identical prelude for DraftReads deduplication"
        );
        state.revision += 1;
        assert!(
            !state.needs_key_uniqueness_guard("with_nulls"),
            "subsequent edits under verified keys skip the full-table guard"
        );
        state.clear_edits();
        state.toggle_key("house_age", &cols);
        assert!(
            state.needs_key_uniqueness_guard("with_nulls"),
            "toggling keys re-arms the full-table guard"
        );
    }

    #[test]
    fn unread_preview_does_not_verify_keys_and_sets_error() {
        let cols = vec!["id".to_string(), "val".to_string()];
        let mut state = PatchState::new(PatchSeed {
            table: "big_table",
            columns: &cols,
            cursor_column: Some("id"),
            sample_rows: &[],
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state.apply_preview_answer(
            Some("big_table"),
            0,
            &[],
            Some("preview took too long"),
            true,
        );
        assert!(state.verified_unique_keys.is_none());
        assert!(state.key_uniqueness_error.is_some());
        assert!(state.needs_key_uniqueness_guard("big_table"));
        assert!(!state.keys_verified_for(Some("big_table"), false));

        // Once a normal read answers cleanly, keys are verified and error clears.
        state.apply_preview_answer(Some("big_table"), 100, &[], None, true);
        assert!(state.verified_unique_keys.is_some());
        assert!(state.key_uniqueness_error.is_none());
        assert!(state.keys_verified_for(Some("big_table"), false));
    }

    #[test]
    fn setup_sql_avoids_invalid_cast_for_incomplete_nested_types() {
        let cols = vec!["id".to_string(), "tags".to_string(), "meta".to_string()];
        let mut col_types = BTreeMap::new();
        col_types.insert("id".to_string(), "BIGINT".to_string());
        col_types.insert("tags".to_string(), "LIST".to_string());
        col_types.insert("meta".to_string(), "STRUCT".to_string());
        let mut state = PatchState::new(PatchSeed {
            table: "nested_step",
            columns: &cols,
            cursor_column: Some("id"),
            sample_rows: &[],
            facts: &[],
            column_types: col_types,
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state
            .insert_row(row(&[("id", Some("1")), ("tags", None), ("meta", None)]))
            .expect("insert");
        let sql = state.setup_sql(&cols, &[]);
        assert!(sql.contains("CAST('1' AS BIGINT) AS \"id\""), "{sql}");
        assert!(
            !sql.contains("\"tags\""),
            "uncastable NULL nested column must be omitted for UNION ALL BY NAME: {sql}"
        );
        assert!(
            !sql.contains("\"meta\""),
            "uncastable NULL nested column must be omitted for UNION ALL BY NAME: {sql}"
        );
        assert!(
            !sql.contains("AS LIST"),
            "must not emit CAST(... AS LIST): {sql}"
        );
        assert!(
            !sql.contains("AS STRUCT"),
            "must not emit CAST(... AS STRUCT): {sql}"
        );
    }

    #[test]
    fn clearing_non_text_cell_stages_replace_null_while_varchar_keeps_empty_string() {
        let cols = vec![
            "id".to_string(),
            "house_age".to_string(),
            "city".to_string(),
        ];
        let mut col_types = BTreeMap::new();
        col_types.insert("id".to_string(), "BIGINT".to_string());
        col_types.insert("house_age".to_string(), "BIGINT".to_string());
        col_types.insert("city".to_string(), "VARCHAR".to_string());
        let r = row(&[
            ("id", Some("1")),
            ("house_age", Some("28")),
            ("city", Some("Alameda")),
        ]);
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("id"),
            sample_rows: std::slice::from_ref(&r),
            facts: &[],
            column_types: col_types,
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });

        // Clearing a BIGINT cell stages a Replace with NULL (not CAST('' AS BIGINT)).
        state
            .commit_cell_edit(&r, "house_age", Some(String::new()))
            .expect("clear numeric cell");
        assert_eq!(state.edits.len(), 1);
        assert_eq!(state.edits[0].action, RowEditAction::Replace);
        assert_eq!(state.edits[0].changes.get("house_age"), Some(&None));
        let sql = state.setup_sql(&cols, &[]);
        assert!(
            sql.contains("CAST(NULL AS BIGINT) AS \"house_age\""),
            "{sql}"
        );
        assert!(!sql.contains("CAST('' AS BIGINT)"), "{sql}");

        // Clearing a VARCHAR cell keeps an empty string `Some("")`.
        state
            .commit_cell_edit(&r, "city", Some(String::new()))
            .expect("clear varchar cell");
        assert_eq!(
            state.edits[0].changes.get("city"),
            Some(&Some(String::new()))
        );
    }

    #[test]
    fn toggle_key_refuses_adding_column_that_is_null_on_staged_edit() {
        let cols = vec![
            "city".to_string(),
            "house_age".to_string(),
            "rooms".to_string(),
        ];
        let r = row(&[
            ("city", Some("Berkeley")),
            ("house_age", None),
            ("rooms", Some("5")),
        ]);
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("city"),
            sample_rows: std::slice::from_ref(&r),
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state
            .commit_cell_edit(&r, "rooms", Some("7".to_string()))
            .expect("stage edit");
        assert_eq!(state.keys, vec!["city"]);

        // Trying to add `house_age` (NULL on the staged edit's row) is refused.
        state.toggle_key("house_age", &cols);
        assert_eq!(state.keys, vec!["city"], "key set must stay unchanged");
        assert!(
            state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("NULL in house_age")),
            "expected NULL key notice: {:?}",
            state.notice
        );

        // Once the edit is removed, `house_age` can be toggled as a key.
        state.clear_edits();
        state.toggle_key("house_age", &cols);
        assert_eq!(state.keys, vec!["city", "house_age"]);
    }

    #[test]
    fn toggle_key_refuses_adding_column_with_staged_edits() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let r = row(&[("city", Some("Berkeley")), ("house_age", Some("30"))]);
        let mut state = PatchState::new(PatchSeed {
            table: "with_nulls",
            columns: &cols,
            cursor_column: Some("city"),
            sample_rows: std::slice::from_ref(&r),
            facts: &[],
            column_types: BTreeMap::new(),
            taken_tables: &BTreeSet::new(),
            other_tables: Vec::new(),
        });
        state
            .commit_cell_edit(&r, "house_age", Some("99".to_string()))
            .expect("stage edit");
        assert_eq!(state.keys, vec!["city"]);
        assert_eq!(state.edits.len(), 1);

        // Adding `house_age` as a key while a staged edit changes it is refused
        // with a notice rather than silently dropping the edit.
        state.toggle_key("house_age", &cols);
        assert_eq!(state.keys, vec!["city"]);
        assert_eq!(state.edits.len(), 1);
        assert!(
            state
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("change house_age")),
            "expected staged-edit key notice: {:?}",
            state.notice
        );

        // After clearing the edit, `house_age` can be added as a key.
        state.clear_edits();
        state.toggle_key("house_age", &cols);
        assert_eq!(state.keys, vec!["city", "house_age"]);
    }
}
