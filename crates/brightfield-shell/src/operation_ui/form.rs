//! Shared helpers for operation forms in the inspector's Operation section:
//! column-list parsing and formatting (matching `arc`'s command-line list
//! encoding), bounded column pickers, choice rows, text fields, and stepped
//! whole-number fields.

use brightfield_workbench::chrome;
use egui::{Key, Modifiers};
use meridian_design::{semantic, spacing};
use meridian_egui::{list_row, ListRow, RowHeight};

use super::{Begin, Draft, FormCx};
use crate::protocol::ui_font;

/// Maximum height of a scrollable column picker inside an operation form, so a
/// wide table keeps the fields below it in reach at narrow viewports.
pub(super) const COLUMN_LIST_MAX_HEIGHT: f32 = 132.0;

/// The 37 Snowball stemmer names arc accepts for `tokenise-text` and
/// `search-text` (`TEXT_STEMMERS` in arc).
pub(super) const SNOWBALL_STEMMERS: [&str; 37] = [
    "none",
    "arabic",
    "armenian",
    "basque",
    "catalan",
    "czech",
    "danish",
    "dutch",
    "dutch_porter",
    "english",
    "esperanto",
    "estonian",
    "finnish",
    "french",
    "german",
    "greek",
    "hindi",
    "hungarian",
    "indonesian",
    "irish",
    "italian",
    "lithuanian",
    "nepali",
    "norwegian",
    "persian",
    "polish",
    "porter",
    "portuguese",
    "romanian",
    "russian",
    "serbian",
    "sesotho",
    "spanish",
    "swedish",
    "tamil",
    "turkish",
    "yiddish",
];

/// Parse a `ValueShape::Columns` draft value as `arc`'s command line reads it:
/// a JSON list of strings when it opens with `[` after leading whitespace, and
/// otherwise comma-separated trimmed items with empties dropped.
#[must_use]
pub(super) fn parse_column_list(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[') {
        if let Ok(items) = serde_json::from_str::<Vec<String>>(trimmed) {
            return items
                .into_iter()
                .filter(|item| !item.trim().is_empty())
                .collect();
        }
    }
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// Format column names for a `ValueShape::Columns` draft value so `arc` reads
/// the exact names back: a JSON list when any name holds a comma, starts with
/// `[`, or has leading/trailing whitespace, and comma-separated otherwise.
#[must_use]
pub(super) fn format_column_list(columns: &[String]) -> String {
    if columns.is_empty() {
        return String::new();
    }
    let needs_json = columns.iter().any(|name| {
        name.contains(',') || name.trim_start().starts_with('[') || name.trim() != name.as_str()
    });
    if needs_json {
        serde_json::to_string(columns).unwrap_or_else(|_| columns.join(", "))
    } else {
        columns.join(", ")
    }
}

/// Whether `list` holds `column`, compared without ASCII case as DuckDB folds
/// identifiers.
#[must_use]
pub(super) fn list_contains(list: &[String], column: &str) -> bool {
    list.iter().any(|item| item.eq_ignore_ascii_case(column))
}

/// Toggle `column` in a comma/JSON column list, preserving the order in which
/// columns were picked (appending on add, removing on drop).
#[must_use]
pub(super) fn toggle_in_pick_order(list: &str, column: &str) -> String {
    let mut items = parse_column_list(list);
    if let Some(pos) = items.iter().position(|c| c.eq_ignore_ascii_case(column)) {
        items.remove(pos);
    } else {
        items.push(column.to_string());
    }
    format_column_list(&items)
}

/// Toggle `column` in a comma/JSON column list, keeping table columns in
/// `table_columns` order (and any non-table entry ahead of them).
#[must_use]
pub(super) fn toggle_in_table_order(list: &str, column: &str, table_columns: &[String]) -> String {
    let items = parse_column_list(list);
    let mut out: Vec<String> = items
        .iter()
        .filter(|item| !table_columns.iter().any(|c| c.eq_ignore_ascii_case(item)))
        .cloned()
        .collect();
    for name in table_columns {
        let held = list_contains(&items, name);
        if held != name.eq_ignore_ascii_case(column) {
            out.push(name.clone());
        }
    }
    format_column_list(&out)
}

/// Remove `column` (case-insensitively) from a comma/JSON column list,
/// preserving order.
#[must_use]
pub(super) fn remove_from_list(list: &str, column: &str) -> String {
    let items: Vec<String> = parse_column_list(list)
        .into_iter()
        .filter(|item| !item.eq_ignore_ascii_case(column))
        .collect();
    format_column_list(&items)
}

/// Whether a DuckDB storage type string represents a numeric type that accepts
/// arithmetic aggregates (`sum`, `avg`, `corr`, `covar_*`).
#[must_use]
pub(crate) fn is_numeric_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or_default().trim();
    matches!(
        base,
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "INT"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
            | "FLOAT"
            | "REAL"
            | "DOUBLE"
            | "DECIMAL"
            | "NUMERIC"
    )
}

/// Whether `column` is known from `b.facts` to be stored as a number.
#[must_use]
pub(super) fn is_numeric_column(b: &Begin<'_>, column: &str) -> bool {
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .is_some_and(|f| is_numeric_storage(&f.storage))
}

/// Whether a DuckDB storage type string represents a date or timestamp type
/// accepted by `time_bucket` and `generate_series`.
#[must_use]
pub(super) fn is_temporal_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or_default().trim();
    matches!(
        base,
        "DATE"
            | "TIMESTAMP"
            | "TIMESTAMPTZ"
            | "TIMESTAMP WITH TIME ZONE"
            | "TIMESTAMP_S"
            | "TIMESTAMP_MS"
            | "TIMESTAMP_NS"
            | "DATETIME"
    )
}

/// Whether `column` is known from `b.facts` to be stored as a DuckDB date or
/// timestamp (`DATE`, `TIMESTAMP*`) that `time_bucket` and `generate_series`
/// accept.
#[must_use]
pub(super) fn is_temporal_column(b: &Begin<'_>, column: &str) -> bool {
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .is_some_and(|f| is_temporal_storage(&f.storage))
}

/// A labelled boolean toggle inside an operation form. Returns `Some(new_val)`
/// when clicked.
pub(super) fn bool_toggle(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    label: &str,
    current: bool,
) -> Option<bool> {
    let sem = semantic(cx.mode.is_dark());
    let mut on = current;
    let text = egui::RichText::new(label)
        .font(ui_font())
        .color(chrome::colour(sem.text.primary));
    if ui.checkbox(&mut on, text).changed() {
        Some(on)
    } else {
        None
    }
}

/// Return `base`, or `<base>_2`, `<base>_3`, … when `existing` already holds
/// that name (compared without ASCII case).
#[must_use]
pub(super) fn free_column_name(base: &str, existing: &[String]) -> String {
    if !list_contains(existing, base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|candidate| !list_contains(existing, candidate))
        .unwrap_or_else(|| format!("{base}_2"))
}

/// Wrap an operation form body in a vertical scroll area that shrinks to its
/// content height and scrolls when the viewport is narrower than the form.
pub(super) fn scroll_form<R>(
    ui: &mut egui::Ui,
    id_salt: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, true])
        .show(ui, add_contents)
        .inner
}

/// A muted section caption inside an operation form.
pub(super) fn caption(ui: &mut egui::Ui, cx: &FormCx<'_>, text: &str) {
    let sem = semantic(cx.mode.is_dark());
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .color(chrome::colour(sem.text.muted)),
    );
}

/// A muted helper note inside an operation form.
pub(super) fn note(ui: &mut egui::Ui, cx: &FormCx<'_>, text: &str) {
    let sem = semantic(cx.mode.is_dark());
    ui.label(
        egui::RichText::new(text)
            .font(ui_font())
            .color(chrome::colour(sem.text.secondary)),
    );
}

/// A full-width single-line text field bound to `draft.value(key)`, returning
/// `Some(new_text)` when edited.
pub(super) fn text_field(
    ui: &mut egui::Ui,
    draft: &Draft,
    key: &str,
    id: &str,
    hint: &str,
) -> Option<String> {
    let mut text = draft.value(key).unwrap_or_default().to_string();
    ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(egui::Id::new(id))
            .font(ui_font())
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    )
    .changed()
    .then_some(text)
}

/// A wrapped row of selectable choices `(value, label)`. Returns the clicked
/// value when it differs from `current`.
pub(super) fn choice_row(
    ui: &mut egui::Ui,
    options: &[(&'static str, &str)],
    current: &str,
) -> Option<&'static str> {
    let font = ui_font();
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for &(value, label) in options {
            let words = egui::RichText::new(label).font(font.clone());
            if chrome::selectable_row(ui, current == value, words).clicked() && current != value {
                chosen = Some(value);
            }
        }
    });
    chosen
}

/// A bounded scrollable multi-select list of columns. Returns the column name
/// clicked this frame, if any.
pub(super) fn column_checklist(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    id_salt: &str,
    columns: &[String],
    selected: &[String],
) -> Option<String> {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(COLUMN_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for column in columns {
                let on = list_contains(selected, column);
                let row = list_row(ui, ListRow::new(RowHeight::Dense).selected(on), |ui, _| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(column).font(ui_font()).color(primary),
                        )
                        .selectable(false),
                    );
                });
                if row.clicked() {
                    clicked = Some(column.clone());
                }
            }
        });
    clicked
}

fn is_fixed_width_preview(answer: &super::reads::DraftAnswer) -> bool {
    answer.request.long_name == "write-delimited"
        && answer
            .request
            .args
            .iter()
            .any(|(key, value)| key == "mode" && value.trim() == "fixed_width")
}

/// Resolve selectable table columns for a form field: prefer `cx.begin.columns`,
/// falling back to the preview page's columns from `cx.answer` when `begin` had
/// no schema, except for `write-delimited` `fixed_width` previews whose single
/// synthetic `line` column is not an upstream table column
/// (`available_columns_falls_back_to_preview_except_fixed_width_line`).
#[must_use]
pub(super) fn available_columns(cx: &FormCx<'_>) -> Vec<String> {
    if !cx.begin.columns.is_empty() {
        return cx.begin.columns.to_vec();
    }
    cx.answer
        .filter(|answer| !is_fixed_width_preview(answer))
        .map(|answer| {
            answer
                .page
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Draw the `PARTITION BY (OPTIONAL)` picker for file-publishing sink forms:
/// renders [`column_checklist`] when table columns are known from `begin` or
/// the live preview (`editing_partitioned_sink_on_derived_table_exposes_partition_by`),
/// appending any already-selected column names absent from the checklist, and
/// renders a comma-separated [`text_field`] when no table columns are known.
pub(super) fn partition_by_picker(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    cx: &FormCx<'_>,
    id_prefix: &str,
    helper_note: Option<&str>,
) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "PARTITION BY (OPTIONAL)");
    let columns = available_columns(cx);
    let selected = parse_column_list(draft.value("partition_by").unwrap_or_default());
    if !columns.is_empty() {
        let mut checklist_columns = columns;
        for col in &selected {
            if !list_contains(&checklist_columns, col) {
                checklist_columns.push(col.clone());
            }
        }
        if let Some(clicked) = column_checklist(ui, cx, id_prefix, &checklist_columns, &selected) {
            let next =
                toggle_in_pick_order(draft.value("partition_by").unwrap_or_default(), &clicked);
            draft.set("partition_by", next);
            changed = true;
        }
    } else if let Some(next) = text_field(
        ui,
        draft,
        "partition_by",
        id_prefix,
        "comma-separated columns (e.g. region, year)",
    ) {
        draft.set("partition_by", next);
        changed = true;
    }
    if let Some(text) = helper_note {
        note(ui, cx, text);
    }
    changed
}

/// A bounded scrollable single-select list of columns, with an optional
/// leading "none" choice. Returns `Some(picked)` when a different choice is
/// clicked this frame.
pub(super) fn column_single_select(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    id_salt: &str,
    columns: &[String],
    current: Option<&str>,
    none_label: Option<&str>,
) -> Option<Option<String>> {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .max_height(COLUMN_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(none_text) = none_label {
                let is_none = current.is_none_or(|c| c.trim().is_empty());
                let row = list_row(
                    ui,
                    ListRow::new(RowHeight::Dense).selected(is_none),
                    |ui, _| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(none_text)
                                    .font(ui_font())
                                    .color(secondary),
                            )
                            .selectable(false),
                        );
                    },
                );
                if row.clicked() && !is_none {
                    picked = Some(None);
                }
            }
            for column in columns {
                let on = current.is_some_and(|c| c.eq_ignore_ascii_case(column));
                let row = list_row(ui, ListRow::new(RowHeight::Dense).selected(on), |ui, _| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(column).font(ui_font()).color(primary),
                        )
                        .selectable(false),
                    );
                });
                if row.clicked() && !on {
                    picked = Some(Some(column.clone()));
                }
            }
        });
    picked
}

/// Read Up/Down (step 1) and Shift+Up/Down (step 10) for a focused whole-number
/// field. Shift is checked first so egui's unshifted match does not eat it.
pub(super) fn int_step_input(ui: &egui::Ui) -> i64 {
    ui.input_mut(|i| {
        [
            (Modifiers::SHIFT, Key::ArrowUp, 10),
            (Modifiers::SHIFT, Key::ArrowDown, -10),
            (Modifiers::NONE, Key::ArrowUp, 1),
            (Modifiers::NONE, Key::ArrowDown, -1),
        ]
        .into_iter()
        .filter(|(modifiers, key, _)| i.consume_key(*modifiers, *key))
        .map(|(.., by)| by)
        .sum()
    })
}

/// Step a whole-number text value by `by`, clamped to `min..=max`. Returns
/// `None` when `text` is not a valid integer, leaving invalid text as typed.
#[must_use]
pub(super) fn step_int(text: &str, by: i64, min: i64, max: i64) -> Option<String> {
    let now: i64 = text.trim().parse().ok()?;
    Some(now.saturating_add(by).clamp(min, max).to_string())
}

/// Specification of a narrow stepped whole-number field drawn by
/// [`stepped_int_field`].
pub(super) struct SteppedIntField<'a> {
    pub(super) key: &'a str,
    pub(super) id: &'a str,
    pub(super) prefix: &'a str,
    pub(super) suffix: &'a str,
    pub(super) hint: &'a str,
    pub(super) bounds: (i64, i64),
}

/// Draw a narrow whole-number field with `prefix` and `suffix` labels,
/// supporting Up/Down (±1) and Shift+Up/Down (±10) clamped to `bounds`.
/// Returns `Some(new_text)` when the value changed.
pub(super) fn stepped_int_field(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    draft: &Draft,
    spec: &SteppedIntField<'_>,
) -> Option<String> {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let primary = chrome::colour(sem.text.primary);
    let secondary = chrome::colour(sem.text.secondary);
    let field_id = egui::Id::new(spec.id);
    let mut text = draft.value(spec.key).unwrap_or_default().to_string();
    if ui.memory(|m| m.has_focus(field_id)) {
        let by = int_step_input(ui);
        if by != 0 {
            if let Some(next) = step_int(&text, by, spec.bounds.0, spec.bounds.1) {
                text = next;
            }
        }
    }
    ui.horizontal(|ui| {
        if !spec.prefix.is_empty() {
            ui.label(
                egui::RichText::new(spec.prefix)
                    .font(font.clone())
                    .color(secondary),
            );
        }
        egui::TextEdit::singleline(&mut text)
            .id(field_id)
            .font(font.clone())
            .text_color(primary)
            .hint_text(spec.hint)
            .desired_width(spacing::SPACE_4 * 4.5)
            .show(ui);
        if !spec.suffix.is_empty() {
            ui.label(egui::RichText::new(spec.suffix).font(font).color(secondary));
        }
    });
    (draft.value(spec.key).unwrap_or_default() != text.as_str()).then_some(text)
}

/// Maximum height of a typed-columns row list, so the controls below it stay
/// in reach at narrow viewports.
const TYPED_COLUMNS_MAX_HEIGHT: f32 = 180.0;

/// One entry of a reader's `columns` JSON array: a column's name and the
/// DuckDB type it is read as.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct TypedColumn {
    pub(super) name: String,
    #[serde(rename = "type")]
    pub(super) ty: String,
}

/// Read a `columns` draft value as its entries; text that is no such JSON
/// array reads as no entries.
#[must_use]
pub(super) fn parse_typed_columns(text: &str) -> Vec<TypedColumn> {
    serde_json::from_str::<Vec<TypedColumn>>(text).unwrap_or_default()
}

/// Spell `entries` as a `columns` draft value: a JSON array, or the empty
/// text for no entries, which leaves the value out of what arc is asked.
#[must_use]
pub(super) fn format_typed_columns(entries: &[TypedColumn]) -> String {
    if entries.is_empty() {
        String::new()
    } else {
        serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
    }
}

/// A bounded row list editing the typed columns `draft` holds under `key`:
/// a name and a DuckDB type on each row, a button that takes the row off, and
/// "+ Add column" under the list. `id_prefix` keeps each field's id the
/// form's own. Returns the new value when a row was edited, added or removed.
pub(super) fn typed_columns(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    draft: &Draft,
    key: &str,
    id_prefix: &str,
) -> Option<String> {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();
    let mut columns = parse_typed_columns(draft.value(key).unwrap_or_default());
    let mut changed = false;
    let mut remove_at = None;
    if !columns.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt(format!("{id_prefix}-columns"))
            .max_height(TYPED_COLUMNS_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, col) in columns.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        let mut name = col.name.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut name)
                                    .id(egui::Id::new(format!("{id_prefix}-col-name-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("name")
                                    .desired_width(96.0),
                            )
                            .changed()
                        {
                            col.name = name;
                            changed = true;
                        }
                        let mut ty = col.ty.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut ty)
                                    .id(egui::Id::new(format!("{id_prefix}-col-type-{idx}")))
                                    .font(font.clone())
                                    .hint_text("VARCHAR")
                                    .desired_width(80.0),
                            )
                            .changed()
                        {
                            col.ty = ty;
                            changed = true;
                        }
                        if ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                        {
                            remove_at = Some(idx);
                        }
                    });
                }
            });
    }
    if let Some(idx) = remove_at {
        columns.remove(idx);
        changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font))
        .clicked()
    {
        let existing: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        columns.push(TypedColumn {
            name: free_column_name("col", &existing),
            ty: "VARCHAR".to_string(),
        });
        changed = true;
    }
    changed.then(|| format_typed_columns(&columns))
}

/// The draft's value for a switch that is off unless set: `true` when on, and
/// no value when off, which leaves arc's own default.
#[must_use]
pub(super) fn on_or_unset(on: bool) -> String {
    if on {
        "true".to_string()
    } else {
        String::new()
    }
}

/// Whether the first row a reader reads holds the column names: arc's
/// default, unless the draft's `header` says `false`.
#[must_use]
pub(super) fn header_on(draft: &Draft) -> bool {
    draft.value("header").map(str::trim) != Some("false")
}

/// The draft's value for `header`: no value when on, which is arc's default,
/// and `false` when off.
#[must_use]
pub(super) fn header_value(on: bool) -> String {
    if on {
        String::new()
    } else {
        "false".to_string()
    }
}

#[cfg(test)]
pub(super) fn empty_description(long_name: &str) -> crate::operation::OperationDescription {
    crate::operation::OperationDescription {
        long_name: long_name.to_string(),
        title: super::title(long_name),
        sentence: String::new(),
        aliases: Vec::new(),
        summary: String::new(),
        reads: Vec::new(),
        parameters: Vec::new(),
        needed_together: Vec::new(),
    }
}

#[cfg(test)]
pub(crate) fn test_fact(column: &str, storage: &str) -> crate::one_step::ColumnFacts {
    crate::one_step::ColumnFacts {
        column: column.to_string(),
        label: None,
        leaf: storage.to_string(),
        storage: storage.to_string(),
        tile: None,
        because: String::new(),
        paired: None,
        coordinate: false,
        rows: 10,
        nulls: 0,
        invalid: 0,
        min: None,
        max: None,
        moments: None,
        distinct: 0,
        distinct_approximate: false,
        top_values: Vec::new(),
        temporal: None,
        title: None,
        icon: None,
        representation: crate::representation::Representation::default(),

        struct_path: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn column_list_round_trips_plain_and_comma_names() {
        let plain = cols(&["region", "product"]);
        let formatted = format_column_list(&plain);
        assert_eq!(formatted, "region, product");
        assert_eq!(parse_column_list(&formatted), plain);

        let with_comma = cols(&["price, usd", "region"]);
        let formatted = format_column_list(&with_comma);
        assert!(formatted.starts_with('['), "{formatted}");
        assert_eq!(parse_column_list(&formatted), with_comma);

        let with_bracket = cols(&["[raw]", "a"]);
        let formatted = format_column_list(&with_bracket);
        assert!(formatted.starts_with('['), "{formatted}");
        assert_eq!(parse_column_list(&formatted), with_bracket);
    }

    #[test]
    fn toggling_preserves_order_and_matches_case_insensitively() {
        let list = toggle_in_pick_order("region", "product");
        assert_eq!(list, "region, product");
        assert_eq!(toggle_in_pick_order(&list, "REGION"), "product");
        assert_eq!(remove_from_list("a, b, c", "B"), "a, c");

        let table = cols(&["city", "house_age", "rooms"]);
        let list = toggle_in_table_order("rooms", "city", &table);
        assert_eq!(list, "city, rooms");
        assert_eq!(toggle_in_table_order(&list, "CITY", &table), "rooms");
    }

    #[test]
    fn free_column_name_avoids_case_insensitive_clashes() {
        let existing = cols(&["Name", "value", "name_2"]);
        assert_eq!(free_column_name("name", &existing), "name_3");
        assert_eq!(free_column_name("value", &existing), "value_2");
        assert_eq!(free_column_name("split", &existing), "split");
    }

    #[test]
    fn typed_columns_round_trip_and_no_entries_is_no_value() {
        let entries = vec![
            TypedColumn {
                name: "id".to_string(),
                ty: "BIGINT".to_string(),
            },
            TypedColumn {
                name: "opened".to_string(),
                ty: "DATE".to_string(),
            },
        ];
        let text = format_typed_columns(&entries);
        assert_eq!(
            text,
            r#"[{"name":"id","type":"BIGINT"},{"name":"opened","type":"DATE"}]"#
        );
        assert_eq!(parse_typed_columns(&text), entries);
        assert_eq!(format_typed_columns(&[]), "");
        assert!(parse_typed_columns("").is_empty());
        assert!(parse_typed_columns("id BIGINT").is_empty());
    }

    #[test]
    fn a_switch_at_arcs_default_holds_no_value() {
        assert_eq!(on_or_unset(true), "true");
        assert_eq!(on_or_unset(false), "");
        assert_eq!(header_value(true), "");
        assert_eq!(header_value(false), "false");

        let mut draft = Draft::empty("read-ods");
        assert!(header_on(&draft));
        draft.set("header", header_value(false));
        assert!(!header_on(&draft));
        draft.set("header", " false ".to_string());
        assert!(!header_on(&draft));
        draft.set("header", header_value(true));
        assert!(header_on(&draft));
    }

    #[test]
    fn step_int_clamps_to_bounds_and_ignores_non_numbers() {
        assert_eq!(step_int("3", 1, 1, 1000).as_deref(), Some("4"));
        assert_eq!(step_int("3", -10, 1, 1000).as_deref(), Some("1"));
        assert_eq!(step_int("995", 10, 1, 1000).as_deref(), Some("1000"));
        assert_eq!(step_int("abc", 1, 1, 1000), None);
    }

    #[test]
    fn temporal_storage_matches_dates_and_timestamps_only() {
        assert!(is_temporal_storage("DATE"));
        assert!(is_temporal_storage("TIMESTAMP"));
        assert!(is_temporal_storage("TIMESTAMP WITH TIME ZONE"));
        assert!(is_temporal_storage("timestamp_ms"));
        assert!(!is_temporal_storage("BIGINT"));
        assert!(!is_temporal_storage("VARCHAR"));
    }

    #[test]
    fn available_columns_falls_back_to_preview_except_fixed_width_line() {
        use crate::data_grid::{GridColumn, GridPage};
        use crate::design::Mode;
        use crate::operation::{OperationDescription, StepRequest};
        use crate::operation_ui::draft::DraftModel;
        use crate::operation_ui::reads::DraftAnswer;
        use crate::operation_ui::Start;

        let desc = OperationDescription {
            long_name: "write-delimited".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        };
        let quote = |name: &str| name.to_string();
        let make_answer = |long_name: &str, args: Vec<(&str, &str)>, names: &[&str]| DraftAnswer {
            request: StepRequest {
                long_name: long_name.to_string(),
                on: Some("orders".to_string()),
                reads: Vec::new(),
                args: args
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
            name: "step".to_string(),
            model: DraftModel {
                model: String::new(),
                notes: Vec::new(),
                extensions: Vec::new(),
                preview_sql: None,
                outputs: Vec::new(),
            },
            page: GridPage {
                window: 0..0,
                columns: names
                    .iter()
                    .map(|name| GridColumn {
                        name: (*name).to_string(),
                        numeric: false,
                        unit: None,
                        storage: None,
                    })
                    .collect(),
                rows: Vec::new(),
            },
            rows: 0,
            rows_in: 0,
            missing: Vec::new(),
            unread: None,
            join_profile: None,
            join_subgrid: None,
        };

        let begin_cols = cols(&["id", "region"]);
        let delimited_answer = make_answer("write-delimited", vec![], &["id", "region", "note"]);
        let fixed_answer = make_answer("write-delimited", vec![("mode", "fixed_width")], &["line"]);

        let begin_with_cols = Begin {
            start: Start::Cell,
            table: Some("orders"),
            column: None,
            columns: &begin_cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &quote,
        };
        let cx_begin = FormCx {
            begin: &begin_with_cols,
            answer: Some(&fixed_answer),
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        assert_eq!(available_columns(&cx_begin), cols(&["id", "region"]));

        let begin_empty = Begin {
            columns: &[],
            ..begin_with_cols
        };
        let cx_delimited = FormCx {
            begin: &begin_empty,
            answer: Some(&delimited_answer),
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        assert_eq!(
            available_columns(&cx_delimited),
            cols(&["id", "region", "note"])
        );

        let cx_fixed = FormCx {
            begin: &begin_empty,
            answer: Some(&fixed_answer),
            other_tables: &[],
            protocol_dir: None,
            mode: Mode::Light,
        };
        assert!(available_columns(&cx_fixed).is_empty());
    }
}
