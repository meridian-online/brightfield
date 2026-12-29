//! Shared table-driven form driver for the ten map operations.
//!
//! Each map operation describes its fields as a static slice of [`Field`] and
//! delegates drawing and choice switching to [`form`] and [`switch`], keeping
//! one-file-per-operation slots concise while guaranteeing that switching a
//! mode or kind clears every parameter forbidden under the new choice.

use meridian_design::spacing;

use super::form::{
    available_columns, caption, choice_row, column_checklist, column_single_select, note,
    parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{Begin, Draft, FormCx, FormEvent};
use crate::chart_kinds::type_base;

/// Column names treated as likely map-shape columns when a taken table's
/// storage types are not known.
const SHAPE_NAMES: &[&str] = &["geometry", "geom", "shape", "wkb_geometry", "the_geom"];

/// Condition under which a [`Field`] is shown and kept in the draft.
#[derive(Clone, Copy, Debug)]
pub struct When {
    /// Draft key whose effective value is tested.
    pub key: &'static str,
    /// Allowed effective values of `key` for which the field is shown.
    pub values: &'static [&'static str],
}

/// Optional helper note drawn under a field.
#[derive(Clone, Copy, Debug)]
pub enum FieldNote {
    /// Fixed note always drawn under the field.
    Static(&'static str),
    /// Note that varies with the draft's effective `surface` value (`plane` vs `earth`).
    BySurface {
        plane: &'static str,
        earth: &'static str,
    },
}

/// Widget shape of one row in a map-operation form.
#[derive(Clone, Copy, Debug)]
pub enum FieldKind {
    /// Single column of the table in front. `optional` supplies the label for
    /// clearing the value when the column is optional.
    TableColumn { optional: Option<&'static str> },
    /// Single column of the table read under `role`. `optional` supplies the
    /// label for clearing the value when the column is optional.
    RoleColumn {
        role: &'static str,
        optional: Option<&'static str>,
        hint: &'static str,
    },
    /// Ordered multi-select list of columns from the table read under `role`.
    RoleColumnList {
        role: &'static str,
        hint: &'static str,
    },
    /// One word of a few, drawn as selectable chips. When `default` is `Some`,
    /// picking the default stores an empty string so arc uses its own default.
    Choice {
        options: &'static [(&'static str, &'static str)],
        default: Option<&'static str>,
    },
    /// Number input (drawn as a single-line text field with hint).
    Number { hint: &'static str },
    /// Single-line text input (CRS, SQL literal, prefix).
    Text { hint: &'static str },
    /// Optional new column name, showing arc's default in its hint.
    NewColumn { hint: &'static str },
}

/// One row of a table-driven map-operation form.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// Draft argument key (matching arc's schema).
    pub key: &'static str,
    /// Upper-case section caption drawn above the control.
    pub caption: &'static str,
    /// Widget kind.
    pub kind: FieldKind,
    /// Optional visibility condition; when unmet the field is hidden and
    /// cleared on [`switch`].
    pub when: Option<When>,
    /// Optional helper note (for example, coordinate units or metres).
    pub note: Option<FieldNote>,
}

/// Whether a DuckDB storage type string represents a `GEOMETRY` column,
/// ignoring any attached CRS parameter such as `GEOMETRY('EPSG:4326')`.
#[must_use]
pub fn is_shape_storage(storage: &str) -> bool {
    type_base(storage) == "GEOMETRY"
}

/// Columns of `b`'s table whose storage type's base is `GEOMETRY`, in table
/// order.
#[must_use]
pub fn shape_columns(b: &Begin<'_>) -> Vec<String> {
    b.columns
        .iter()
        .filter(|col| {
            b.facts
                .iter()
                .find(|f| f.column.eq_ignore_ascii_case(col))
                .is_some_and(|f| is_shape_storage(&f.storage))
        })
        .cloned()
        .collect()
}

/// Whether storage types are known for all columns of `b`'s table.
#[must_use]
pub fn storage_known(b: &Begin<'_>) -> bool {
    !b.columns.is_empty()
        && b.columns.iter().all(|col| {
            b.facts
                .iter()
                .find(|f| f.column.eq_ignore_ascii_case(col))
                .is_some_and(|f| !f.storage.trim().is_empty())
        })
}

/// The shape column a map operation opens on: the cursor's column when it is a
/// shape, else the first shape column. When storage is known for the table and
/// none is a shape, refuses with a sentence naming `make-geometry`. When
/// storage is unknown (a kept step's preview with no profile), opens on the
/// cursor's column (or first column) and lets arc or DuckDB validate.
///
/// # Errors
///
/// A sentence opening with `title` when the table holds no shape column or no
/// column at all.
pub fn shape_or_refuse(b: &Begin<'_>, title: &str) -> Result<String, String> {
    let shapes = shape_columns(b);
    if let Some(col) = b.column {
        if shapes.iter().any(|s| s.eq_ignore_ascii_case(col)) {
            return Ok(col.to_string());
        }
    }
    if let Some(first) = shapes.first() {
        return Ok(first.clone());
    }
    if !storage_known(b) {
        if let Some(col) = b.column.or_else(|| b.columns.first().map(String::as_str)) {
            return Ok(col.to_string());
        }
    }
    Err(format!(
        "{title} needs a column of map shapes. Make one first with {}.",
        super::title("make-geometry")
    ))
}

/// First column of `columns` whose name looks like a map-shape column
/// (`geometry`, `geom`, `shape`, `wkb_geometry`, or `the_geom`, case-insensitive).
#[must_use]
pub fn named_like_a_shape(columns: &[String]) -> Option<String> {
    columns
        .iter()
        .find(|col| {
            SHAPE_NAMES
                .iter()
                .any(|candidate| col.eq_ignore_ascii_case(candidate))
        })
        .cloned()
}

/// Default `other_geometry` value for a two-table map operation: empty when
/// `other_columns` already has a column named like `geometry` (arc's default),
/// otherwise the first column of `other_columns` matching [`named_like_a_shape`],
/// otherwise empty so arc's refusal names what is missing.
#[must_use]
pub fn other_shape_default(geometry: &str, other_columns: &[String]) -> String {
    if other_columns
        .iter()
        .any(|c| c.eq_ignore_ascii_case(geometry))
    {
        return String::new();
    }
    named_like_a_shape(other_columns).unwrap_or_default()
}

/// The default value declared on the [`FieldKind::Choice`] for `key`, if any.
fn choice_default(fields: &[Field], key: &str) -> Option<&'static str> {
    fields.iter().find_map(|f| {
        if f.key == key {
            match f.kind {
                FieldKind::Choice { default, .. } => default,
                _ => None,
            }
        } else {
            None
        }
    })
}

/// Effective value of `key` in `draft`: the draft's trimmed non-empty value, or
/// the field's declared default when unset.
#[must_use]
pub fn effective_value<'a>(draft: &'a Draft, fields: &[Field], key: &str) -> &'a str {
    draft
        .value(key)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| choice_default(fields, key))
        .unwrap_or("")
}

/// Whether `field` is shown under `draft`'s current choices.
#[must_use]
pub fn is_shown(draft: &Draft, fields: &[Field], field: &Field) -> bool {
    match field.when {
        None => true,
        Some(When { key, values }) => {
            let current = effective_value(draft, fields, key);
            values.contains(&current)
        }
    }
}

/// Set `key` to `value` (storing empty when `value` equals the field's default)
/// and clear every field in `fields` whose condition no longer holds.
pub fn switch(draft: &mut Draft, fields: &[Field], key: &'static str, value: &str) {
    if choice_default(fields, key) == Some(value) {
        draft.set(key, String::new());
    } else {
        draft.set(key, value.to_string());
    }
    for field in fields {
        if !is_shown(draft, fields, field) {
            draft.set(field.key, String::new());
        }
    }
}

/// Columns of the table read under `role`: first from `cx.begin.taken`, then
/// from `cx.other_tables` matching the table recorded in `draft.reads`.
fn role_columns(draft: &Draft, cx: &FormCx<'_>, role: &str) -> Vec<String> {
    let table_name = draft
        .reads
        .iter()
        .find(|(r, _)| r == role)
        .map(|(_, table)| table.as_str());
    if let Some(target) = table_name {
        if let Some((_, cols)) = cx
            .begin
            .taken
            .iter()
            .find(|(t, cols)| t.eq_ignore_ascii_case(target) && !cols.is_empty())
        {
            return cols.clone();
        }
        if let Some((_, cols)) = cx
            .other_tables
            .iter()
            .find(|(t, cols)| t.eq_ignore_ascii_case(target) && !cols.is_empty())
        {
            return cols.clone();
        }
    }
    cx.begin
        .taken
        .first()
        .map(|(_, cols)| cols.clone())
        .unwrap_or_default()
}

/// Draw the table-driven form for `fields` inside a scrollable area.
pub fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>, fields: &[Field]) -> FormEvent {
    let mut changed = false;
    let table_cols = available_columns(cx);
    let op = draft.long_name;
    scroll_form(ui, &format!("{op}-form"), |ui| {
        for field in fields {
            if !is_shown(draft, fields, field) {
                continue;
            }
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, field.caption);
            let field_id = format!("{op}-{}", field.key);
            match field.kind {
                FieldKind::TableColumn { optional } => {
                    if !table_cols.is_empty() {
                        if let Some(picked) = column_single_select(
                            ui,
                            cx,
                            &field_id,
                            &table_cols,
                            draft.value(field.key),
                            optional,
                        ) {
                            draft.set(field.key, picked.unwrap_or_default());
                            changed = true;
                        }
                    } else if let Some(next) = text_field(ui, draft, field.key, &field_id, "") {
                        draft.set(field.key, next);
                        changed = true;
                    }
                }
                FieldKind::RoleColumn {
                    role,
                    optional,
                    hint,
                } => {
                    let cols = role_columns(draft, cx, role);
                    if !cols.is_empty() {
                        if let Some(picked) = column_single_select(
                            ui,
                            cx,
                            &field_id,
                            &cols,
                            draft.value(field.key),
                            optional,
                        ) {
                            draft.set(field.key, picked.unwrap_or_default());
                            changed = true;
                        }
                    } else if let Some(next) = text_field(ui, draft, field.key, &field_id, hint) {
                        draft.set(field.key, next);
                        changed = true;
                    }
                }
                FieldKind::RoleColumnList { role, hint } => {
                    let cols = role_columns(draft, cx, role);
                    if !cols.is_empty() {
                        let selected =
                            parse_column_list(draft.value(field.key).unwrap_or_default());
                        if let Some(clicked) = column_checklist(ui, cx, &field_id, &cols, &selected)
                        {
                            let next = toggle_in_pick_order(
                                draft.value(field.key).unwrap_or_default(),
                                &clicked,
                            );
                            draft.set(field.key, next);
                            changed = true;
                        }
                    } else if let Some(next) = text_field(ui, draft, field.key, &field_id, hint) {
                        draft.set(field.key, next);
                        changed = true;
                    }
                }
                FieldKind::Choice { options, .. } => {
                    let current = effective_value(draft, fields, field.key).to_string();
                    if let Some(chosen) = choice_row(ui, options, &current) {
                        switch(draft, fields, field.key, chosen);
                        changed = true;
                    }
                }
                FieldKind::Number { hint }
                | FieldKind::Text { hint }
                | FieldKind::NewColumn { hint } => {
                    if let Some(next) = text_field(ui, draft, field.key, &field_id, hint) {
                        draft.set(field.key, next);
                        changed = true;
                    }
                }
            }
            if let Some(field_note) = field.note {
                let text = match field_note {
                    FieldNote::Static(s) => s,
                    FieldNote::BySurface { plane, earth } => {
                        if effective_value(draft, fields, "surface") == "earth" {
                            earth
                        } else {
                            plane
                        }
                    }
                };
                note(ui, cx, text);
            }
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use crate::operation_ui::Start;
    use brightfield_protocol::silver::FinetypeTransforms;

    static SAMPLE_FIELDS: [Field; 4] = [
        Field {
            key: "mode",
            caption: "MODE",
            kind: FieldKind::Choice {
                options: &[("a", "A"), ("b", "B")],
                default: Some("a"),
            },
            when: None,
            note: None,
        },
        Field {
            key: "only_a",
            caption: "ONLY A",
            kind: FieldKind::Text { hint: "" },
            when: Some(When {
                key: "mode",
                values: &["a"],
            }),
            note: None,
        },
        Field {
            key: "only_b",
            caption: "ONLY B",
            kind: FieldKind::Number { hint: "" },
            when: Some(When {
                key: "mode",
                values: &["b"],
            }),
            note: None,
        },
        Field {
            key: "always",
            caption: "ALWAYS",
            kind: FieldKind::NewColumn { hint: "" },
            when: None,
            note: None,
        },
    ];

    #[test]
    fn field_visibility_and_switch_clearing_follow_conditions_and_defaults() {
        let mut draft = Draft::empty("test-op");
        draft.set("only_a", "hello".into());
        draft.set("always", "out".into());

        // `mode` is unset, so its default `"a"` holds: `only_a` is shown, `only_b` is not.
        assert_eq!(effective_value(&draft, &SAMPLE_FIELDS, "mode"), "a");
        assert!(is_shown(&draft, &SAMPLE_FIELDS, &SAMPLE_FIELDS[1]));
        assert!(!is_shown(&draft, &SAMPLE_FIELDS, &SAMPLE_FIELDS[2]));

        // Switching to `"b"` stores `"b"` and empties `only_a`, leaving `always`.
        switch(&mut draft, &SAMPLE_FIELDS, "mode", "b");
        assert_eq!(draft.value("mode"), Some("b"));
        assert_eq!(draft.value("only_a"), Some(""));
        assert_eq!(draft.value("always"), Some("out"));
        assert!(!is_shown(&draft, &SAMPLE_FIELDS, &SAMPLE_FIELDS[1]));
        assert!(is_shown(&draft, &SAMPLE_FIELDS, &SAMPLE_FIELDS[2]));

        // Typing `only_b` then switching back to `"a"` stores empty for `"mode"`
        // (arc's default) and empties `only_b`.
        draft.set("only_b", "42".into());
        switch(&mut draft, &SAMPLE_FIELDS, "mode", "a");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("only_b"), Some(""));
        assert_eq!(draft.value("always"), Some("out"));
    }

    #[test]
    fn shape_columns_recognises_crs_parameterised_geometry_and_excludes_varchar() {
        let cols = vec!["name".to_string(), "pt".to_string(), "poly".to_string()];
        let facts = vec![
            test_fact("name", "VARCHAR"),
            test_fact("pt", "GEOMETRY('EPSG:4326')"),
            test_fact("poly", "GEOMETRY"),
        ];
        let desc = empty_description("measure-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let begin = Begin {
            start: Start::Cell,
            table: Some("places"),
            column: Some("name"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        assert_eq!(shape_columns(&begin), vec!["pt", "poly"]);
        assert!(is_shape_storage("GEOMETRY('EPSG:4326')"));
        assert!(!is_shape_storage("VARCHAR"));
    }

    #[test]
    fn shape_or_refuse_prefers_cursor_falls_back_refuses_and_handles_unknown_storage() {
        let desc = empty_description("measure-geometry");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let cols = vec!["name".to_string(), "pt".to_string(), "poly".to_string()];
        let facts = vec![
            test_fact("name", "VARCHAR"),
            test_fact("pt", "GEOMETRY('EPSG:4326')"),
            test_fact("poly", "GEOMETRY"),
        ];

        // Prefers cursor when cursor is a shape.
        let on_poly = Begin {
            start: Start::Cell,
            table: Some("places"),
            column: Some("poly"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        assert_eq!(
            shape_or_refuse(&on_poly, "Measure shapes").as_deref(),
            Ok("poly")
        );

        // Falls back to first shape when cursor is not a shape.
        let on_name = Begin {
            column: Some("name"),
            ..on_poly
        };
        assert_eq!(
            shape_or_refuse(&on_name, "Measure shapes").as_deref(),
            Ok("pt")
        );

        // Refuses when storage is known and holds no shape.
        let no_shapes = vec![test_fact("name", "VARCHAR"), test_fact("x", "DOUBLE")];
        let no_shape_cols = vec!["name".to_string(), "x".to_string()];
        let refused_begin = Begin {
            column: Some("name"),
            columns: &no_shape_cols,
            facts: &no_shapes,
            ..on_poly
        };
        let err = shape_or_refuse(&refused_begin, "Measure shapes").expect_err("must refuse");
        assert!(
            err.starts_with("Measure shapes needs a column of map shapes."),
            "{err}"
        );
        assert!(err.contains(&super::super::title("make-geometry")), "{err}");

        // Opens on cursor column when storage is unknown (e.g. kept step preview).
        let unknown_begin = Begin {
            column: Some("x"),
            columns: &no_shape_cols,
            facts: &[],
            ..on_poly
        };
        assert_eq!(
            shape_or_refuse(&unknown_begin, "Measure shapes").as_deref(),
            Ok("x")
        );
    }

    #[test]
    fn other_shape_default_matches_same_name_or_shape_names() {
        let same = vec!["id".to_string(), "shape_col".to_string()];
        assert_eq!(other_shape_default("shape_col", &same), "");

        let named = vec!["id".to_string(), "WKB_Geometry".to_string()];
        assert_eq!(other_shape_default("pt", &named), "WKB_Geometry");

        let none = vec!["id".to_string(), "label".to_string()];
        assert_eq!(other_shape_default("pt", &none), "");
    }
}
