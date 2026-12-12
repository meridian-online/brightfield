//! `group-matches` in the window: turn matched record pairs into one cluster id
//! per record by following matches transitively (`WITH RECURSIVE`), with an
//! optional `nodes` table so unmatched records receive singleton group ids,
//! shaped in a form in the inspector's Operation section.
//!
//! It starts from `g` on a cell, from "Group matched records" on a column
//! header's menu, or from the palette. Because `nodes` is optional in arc, the
//! form opens directly on the pairs table in front and offers an optional table
//! selector populated from the Protocol's other tables. Enter keeps the step
//! (`<table>_grouped`).

use meridian_design::spacing;

use super::form::{
    caption, column_single_select, is_numeric_column, list_contains, note, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's field for the output record-id column name.
pub const ID_COLUMN_FIELD: &str = "group-matches-id-column";

/// The id of the form's field for the output cluster-id column name.
pub const GROUP_COLUMN_FIELD: &str = "group-matches-group-column";

/// The id of the form's field for the record-id column in the optional `nodes`
/// table.
pub const NODE_COLUMN_FIELD: &str = "group-matches-node-column";

/// Current optional `nodes` table read by `draft`, if any.
fn nodes_table_of(draft: &Draft) -> Option<&str> {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "nodes")
        .map(|(_, table)| table.as_str())
}

/// Attach `table` under arc's optional `nodes` role and seed `node_column`
/// when `known_columns` are available and `node_column` is unset or absent.
fn set_nodes_table(draft: &mut Draft, table: &str, known_columns: &[String]) {
    draft.reads.retain(|(role, _)| role != "nodes");
    draft.reads.push(("nodes".to_string(), table.to_string()));
    let current = draft.value("node_column").unwrap_or_default().trim();
    if !known_columns.is_empty() && (current.is_empty() || !list_contains(known_columns, current)) {
        let left = draft.value("left_column").unwrap_or_default();
        let picked = known_columns
            .iter()
            .find(|c| c.eq_ignore_ascii_case(left))
            .or_else(|| known_columns.first());
        if let Some(col) = picked {
            draft.set("node_column", col.clone());
        }
    }
}

/// Remove arc's optional `nodes` role and clear `node_column`, which arc
/// refuses when `nodes` is not read.
fn clear_nodes_table(draft: &mut Draft) {
    draft.reads.retain(|(role, _)| role != "nodes");
    draft.set("node_column", String::new());
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("group-matches")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns for matched record pairs.",
            super::title("group-matches")
        ));
    }
    let left = b
        .column
        .filter(|col| list_contains(b.columns, col))
        .unwrap_or(&b.columns[0])
        .to_string();
    let left_num = !b.facts.is_empty() && is_numeric_column(b, &left);
    let right = b
        .columns
        .iter()
        .find(|c| {
            !c.eq_ignore_ascii_case(&left)
                && (b.facts.is_empty() || is_numeric_column(b, c) == left_num)
        })
        .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(&left)))
        .cloned()
        .unwrap_or_else(|| left.clone());

    let mut draft = Draft::empty("group-matches");
    draft.on = Some(table.to_string());
    draft.set("left_column", left);
    draft.set("right_column", right);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;

    scroll_form(ui, "group-matches-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LEFT ID COLUMN");
        if let Some(Some(picked)) = column_single_select(
            ui,
            cx,
            "group-matches-left-column",
            cx.begin.columns,
            draft.value("left_column"),
            None,
        ) {
            draft.set("left_column", picked);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "RIGHT ID COLUMN");
        if let Some(Some(picked)) = column_single_select(
            ui,
            cx,
            "group-matches-right-column",
            cx.begin.columns,
            draft.value("right_column"),
            None,
        ) {
            draft.set("right_column", picked);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT ID COLUMN");
        if let Some(text) = text_field(ui, draft, "id_column", ID_COLUMN_FIELD, "id") {
            draft.set("id_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT GROUP COLUMN");
        if let Some(text) = text_field(ui, draft, "group_column", GROUP_COLUMN_FIELD, "group_id") {
            draft.set("group_column", text);
            changed = true;
        }

        // Optional `nodes` table for singleton unmatched records.
        let current_nodes = nodes_table_of(draft).map(str::to_string);
        let mut table_names: Vec<String> = cx
            .other_tables
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(cur) = &current_nodes {
            if !list_contains(&table_names, cur) {
                table_names.push(cur.clone());
            }
        }
        if !table_names.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "ALL RECORDS TABLE (OPTIONAL)");
            if let Some(picked) = column_single_select(
                ui,
                cx,
                "group-matches-nodes-table",
                &table_names,
                current_nodes.as_deref(),
                Some("None (matched pairs only)"),
            ) {
                match picked {
                    None => clear_nodes_table(draft),
                    Some(name) => {
                        let known_cols = cx
                            .other_tables
                            .iter()
                            .find(|(t, _)| t.eq_ignore_ascii_case(&name))
                            .map(|(_, cols)| cols.as_slice())
                            .unwrap_or(&[]);
                        set_nodes_table(draft, &name, known_cols);
                    }
                }
                changed = true;
            }
        }

        if let Some(nodes_name) = nodes_table_of(draft).map(str::to_string) {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, &format!("NODE ID COLUMN ({nodes_name})"));
            let known_cols = cx
                .other_tables
                .iter()
                .find(|(t, _)| t.eq_ignore_ascii_case(&nodes_name))
                .map(|(_, cols)| cols.as_slice())
                .unwrap_or(&[]);
            if !known_cols.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "group-matches-node-column-select",
                    known_cols,
                    draft.value("node_column"),
                    None,
                ) {
                    draft.set("node_column", picked);
                    changed = true;
                }
            }
            if let Some(text) = text_field(
                ui,
                draft,
                "node_column",
                NODE_COLUMN_FIELD,
                "record id column in nodes table",
            ) {
                draft.set("node_column", text);
                changed = true;
            }
            note(
                ui,
                cx,
                "Unmatched ids from this table receive their own singleton group id.",
            );
        }
    });

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "group-matches",
    verb: "group-matches",
    stage: Stage::Model,
    icon: "hierarchy",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "grouped",
        from: By::Nothing,
        with_by: false,
    },
};

/// `group-matches`' slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;
    use crate::operation_ui::form::test_fact;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "group-matches".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn begin_pairs_matching_storage_family_columns() {
        let mine = cols(&["city", "left_id", "right_id"]);
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("left_id", "BIGINT"),
            test_fact("right_id", "BIGINT"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("pairs"),
            column: Some("left_id"),
            columns: &mine,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("left_column"), Some("left_id"));
        assert_eq!(draft.value("right_column"), Some("right_id"));
        assert!(draft.reads.is_empty());
    }

    #[test]
    fn set_and_clear_nodes_table_manage_reads_and_node_column() {
        let mut draft = Draft::empty("group-matches");
        draft.set("left_column", "id".to_string());

        set_nodes_table(&mut draft, "all_ids", &cols(&["label", "ID"]));
        assert_eq!(draft.reads, [("nodes".to_string(), "all_ids".to_string())]);
        assert_eq!(draft.value("node_column"), Some("ID"));

        clear_nodes_table(&mut draft);
        assert!(draft.reads.is_empty());
        assert_eq!(draft.value("node_column"), Some(""));
    }

    #[test]
    fn begin_refuses_missing_table_or_single_column() {
        let title = super::super::title("group-matches");
        let d = desc();
        let q = |s: &str| s.to_string();
        let one = cols(&["only"]);
        let err = begin(&Begin {
            start: Start::Cell,
            table: Some("pairs"),
            column: Some("only"),
            columns: &one,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .unwrap_err();
        assert!(err.starts_with(&title), "{err}");
    }
}
