//! `walk-graph` in the window: analyse an edge list or parent-child hierarchy
//! across five modes (`degree`, `reachability`, `hierarchy_paths`, `closure`,
//! `rollup`), asked in a form in the inspector's Operation section.
//!
//! It starts from `u` on a cell, from "Analyse a network" on a column header's
//! menu, from the Model ribbon tab, or from the palette. It opens in `degree`
//! mode with disjoint `source_column` and `target_column` picks so the preview
//! runs live at once without guessing a `start` expression, clears
//! mode-forbidden parameters when switching modes
//! (`mode_switches_clear_forbidden_arguments_and_seed_columns`), and Enter
//! keeps the step (`<table>_graph`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, is_numeric_column, note, scroll_form,
    stepped_int_field, text_field, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 5] = [
    ("degree", "degree"),
    ("reachability", "reachability"),
    ("hierarchy_paths", "hierarchy paths"),
    ("closure", "closure"),
    ("rollup", "rollup"),
];

/// The id of the form's `start` expression field.
pub const START_FIELD: &str = "walk-graph-start";

/// The id of the form's `separator` text field.
pub const SEPARATOR_FIELD: &str = "walk-graph-separator";

/// The id of the form's `max_depth` stepped integer field.
pub const MAX_DEPTH_FIELD: &str = "walk-graph-max-depth";

fn looks_like_source(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("source") || lower.contains("src") || lower == "from" || lower.ends_with("_from")
}

fn looks_like_target(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("target") || lower.contains("dst") || lower == "to" || lower.ends_with("_to")
}

fn looks_like_id(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "id" || lower.ends_with("_id") || lower.contains("node")
}

fn looks_like_parent(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("parent") || lower.contains("manager") || lower.contains("ancestor")
}

fn pick_edge_columns(b: &Begin<'_>) -> (String, String) {
    let src = b
        .columns
        .iter()
        .find(|c| looks_like_source(c))
        .unwrap_or(&b.columns[0])
        .clone();
    let dst = b
        .columns
        .iter()
        .find(|c| looks_like_target(c) && !c.eq_ignore_ascii_case(&src))
        .or_else(|| {
            b.column.and_then(|cur| {
                b.columns
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case(cur) && !c.eq_ignore_ascii_case(&src))
            })
        })
        .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(&src)))
        .cloned()
        .unwrap_or_else(|| b.columns[1].clone());
    (src, dst)
}

fn pick_hierarchy_columns(b: &Begin<'_>) -> (String, String) {
    // Pick the parent column first so `parent_id` or `manager_id` is not
    // captured by `looks_like_id` (which matches `*_id`)
    // (`hierarchy_columns_do_not_swap_when_parent_id_precedes_node_id`).
    let parent_by_name = b.columns.iter().find(|c| looks_like_parent(c)).cloned();
    let id = b
        .columns
        .iter()
        .find(|c| {
            looks_like_id(c)
                && !looks_like_parent(c)
                && parent_by_name
                    .as_deref()
                    .is_none_or(|p| !c.eq_ignore_ascii_case(p))
        })
        .or_else(|| {
            b.columns.iter().find(|c| {
                parent_by_name
                    .as_deref()
                    .is_none_or(|p| !c.eq_ignore_ascii_case(p))
            })
        })
        .unwrap_or(&b.columns[0])
        .clone();
    let parent = parent_by_name
        .filter(|p| !p.eq_ignore_ascii_case(&id))
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(&id))
                .cloned()
        })
        .unwrap_or_else(|| b.columns[1].clone());
    (id, parent)
}

fn pick_value_column(b: &Begin<'_>, id: &str, parent: &str) -> Option<String> {
    b.columns
        .iter()
        .find(|c| {
            !c.eq_ignore_ascii_case(id)
                && !c.eq_ignore_ascii_case(parent)
                && is_numeric_column(b, c)
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(id) && !c.eq_ignore_ascii_case(parent))
        })
        .cloned()
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("walk-graph")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("walk-graph")
        ));
    }
    let (src, dst) = pick_edge_columns(b);
    let mut draft = Draft::empty("walk-graph");
    draft.on = Some(table.to_string());
    // Open in `degree` mode so preview runs live at once without guessing a
    // `start` node literal.
    draft.set("mode", "degree".to_string());
    draft.set("source_column", src);
    draft.set("target_column", dst);
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("reachability")
}

fn clear_keys(draft: &mut Draft, keys: &[&'static str]) {
    for &key in keys {
        draft.set(key, String::new());
    }
}

/// Switch `mode`, clearing every mode-forbidden parameter and seeding disjoint
/// required columns (`mode_switches_clear_forbidden_arguments_and_seed_columns`).
fn set_mode(draft: &mut Draft, mode: &str, b: &Begin<'_>) {
    if mode == "reachability" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    match mode {
        "reachability" => {
            clear_keys(
                draft,
                &[
                    "id_column",
                    "parent_column",
                    "label_column",
                    "separator",
                    "value_column",
                ],
            );
            if draft
                .value("source_column")
                .is_none_or(|v| v.trim().is_empty())
                || draft
                    .value("target_column")
                    .is_none_or(|v| v.trim().is_empty())
            {
                let (src, dst) = pick_edge_columns(b);
                draft.set("source_column", src);
                draft.set("target_column", dst);
            }
        }
        "degree" => {
            clear_keys(
                draft,
                &[
                    "start",
                    "directed",
                    "id_column",
                    "parent_column",
                    "label_column",
                    "separator",
                    "value_column",
                    "max_depth",
                ],
            );
            if draft
                .value("source_column")
                .is_none_or(|v| v.trim().is_empty())
                || draft
                    .value("target_column")
                    .is_none_or(|v| v.trim().is_empty())
            {
                let (src, dst) = pick_edge_columns(b);
                draft.set("source_column", src);
                draft.set("target_column", dst);
            }
        }
        "hierarchy_paths" => {
            clear_keys(
                draft,
                &[
                    "source_column",
                    "target_column",
                    "start",
                    "directed",
                    "value_column",
                ],
            );
            if draft.value("id_column").is_none_or(|v| v.trim().is_empty())
                || draft
                    .value("parent_column")
                    .is_none_or(|v| v.trim().is_empty())
            {
                let (id, parent) = pick_hierarchy_columns(b);
                draft.set("id_column", id);
                draft.set("parent_column", parent);
            }
        }
        "closure" => {
            clear_keys(
                draft,
                &[
                    "source_column",
                    "target_column",
                    "start",
                    "directed",
                    "label_column",
                    "separator",
                    "value_column",
                ],
            );
            if draft.value("id_column").is_none_or(|v| v.trim().is_empty())
                || draft
                    .value("parent_column")
                    .is_none_or(|v| v.trim().is_empty())
            {
                let (id, parent) = pick_hierarchy_columns(b);
                draft.set("id_column", id);
                draft.set("parent_column", parent);
            }
        }
        "rollup" => {
            clear_keys(
                draft,
                &[
                    "source_column",
                    "target_column",
                    "start",
                    "directed",
                    "label_column",
                    "separator",
                ],
            );
            if draft.value("id_column").is_none_or(|v| v.trim().is_empty())
                || draft
                    .value("parent_column")
                    .is_none_or(|v| v.trim().is_empty())
            {
                let (id, parent) = pick_hierarchy_columns(b);
                draft.set("id_column", id);
                draft.set("parent_column", parent);
            }
            if draft
                .value("value_column")
                .is_none_or(|v| v.trim().is_empty())
            {
                let id = draft.value("id_column").unwrap_or_default().to_string();
                let parent = draft.value("parent_column").unwrap_or_default().to_string();
                if let Some(val) = pick_value_column(b, &id, &parent) {
                    draft.set("value_column", val);
                }
            }
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "walk-graph-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen, cx.begin);
            changed = true;
        }

        let mode_now = mode_of(draft).to_string();
        match mode_now.as_str() {
            "degree" | "reachability" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "SOURCE COLUMN");
                let src_now = draft.value("source_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "walk-graph-source",
                    cx.begin.columns,
                    src_now.as_deref(),
                    None,
                ) {
                    let prev = src_now.unwrap_or_default();
                    if draft
                        .value("target_column")
                        .is_some_and(|t| t.eq_ignore_ascii_case(&col))
                        && !prev.is_empty()
                    {
                        draft.set("target_column", prev);
                    }
                    draft.set("source_column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "TARGET COLUMN");
                let dst_now = draft.value("target_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "walk-graph-target",
                    cx.begin.columns,
                    dst_now.as_deref(),
                    None,
                ) {
                    let prev = dst_now.unwrap_or_default();
                    if draft
                        .value("source_column")
                        .is_some_and(|s| s.eq_ignore_ascii_case(&col))
                        && !prev.is_empty()
                    {
                        draft.set("source_column", prev);
                    }
                    draft.set("target_column", col);
                    changed = true;
                }

                if mode_now == "reachability" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "START NODE (SQL LITERAL)");
                    if let Some(text) = text_field(ui, draft, "start", START_FIELD, "e.g. 'a' or 1")
                    {
                        draft.set("start", text);
                        changed = true;
                    }

                    ui.add_space(spacing::SPACE_4);
                    let directed = !draft
                        .value("directed")
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"));
                    if let Some(next) = bool_toggle(ui, cx, "Directed edges", directed) {
                        draft.set(
                            "directed",
                            if next {
                                String::new()
                            } else {
                                "false".to_string()
                            },
                        );
                        changed = true;
                    }
                }
            }
            "hierarchy_paths" | "closure" | "rollup" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NODE ID COLUMN");
                let id_now = draft.value("id_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "walk-graph-id",
                    cx.begin.columns,
                    id_now.as_deref(),
                    None,
                ) {
                    let prev = id_now.unwrap_or_default();
                    if draft
                        .value("parent_column")
                        .is_some_and(|p| p.eq_ignore_ascii_case(&col))
                        && !prev.is_empty()
                    {
                        draft.set("parent_column", prev.clone());
                    }
                    if mode_now == "rollup"
                        && draft
                            .value("value_column")
                            .is_some_and(|v| v.eq_ignore_ascii_case(&col))
                    {
                        draft.set("value_column", prev);
                    }
                    draft.set("id_column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "PARENT COLUMN");
                let parent_now = draft.value("parent_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "walk-graph-parent",
                    cx.begin.columns,
                    parent_now.as_deref(),
                    None,
                ) {
                    let prev = parent_now.unwrap_or_default();
                    if draft
                        .value("id_column")
                        .is_some_and(|i| i.eq_ignore_ascii_case(&col))
                        && !prev.is_empty()
                    {
                        draft.set("id_column", prev.clone());
                    }
                    if mode_now == "rollup"
                        && draft
                            .value("value_column")
                            .is_some_and(|v| v.eq_ignore_ascii_case(&col))
                    {
                        draft.set("value_column", prev);
                    }
                    draft.set("parent_column", col);
                    changed = true;
                }

                if mode_now == "hierarchy_paths" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "LABEL COLUMN (OPTIONAL)");
                    let label_now = draft
                        .value("label_column")
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(str::to_string);
                    if let Some(picked) = column_single_select(
                        ui,
                        cx,
                        "walk-graph-label",
                        cx.begin.columns,
                        label_now.as_deref(),
                        Some("(use id_column)"),
                    ) {
                        draft.set("label_column", picked.unwrap_or_default());
                        changed = true;
                    }

                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "PATH SEPARATOR");
                    if let Some(text) =
                        text_field(ui, draft, "separator", SEPARATOR_FIELD, "default ' > '")
                    {
                        draft.set("separator", text);
                        changed = true;
                    }
                }

                if mode_now == "rollup" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "VALUE COLUMN");
                    let id = draft.value("id_column").unwrap_or_default().to_string();
                    let parent = draft.value("parent_column").unwrap_or_default().to_string();
                    let candidates: Vec<String> = cx
                        .begin
                        .columns
                        .iter()
                        .filter(|c| {
                            !c.eq_ignore_ascii_case(&id) && !c.eq_ignore_ascii_case(&parent)
                        })
                        .cloned()
                        .collect();
                    if candidates.is_empty() {
                        note(
                            ui,
                            cx,
                            "Rollup needs a third numeric column distinct from node ID and parent.",
                        );
                    } else {
                        let val_now = draft.value("value_column").map(str::to_string);
                        if let Some(Some(col)) = column_single_select(
                            ui,
                            cx,
                            "walk-graph-value",
                            &candidates,
                            val_now.as_deref(),
                            None,
                        ) {
                            draft.set("value_column", col);
                            changed = true;
                        }
                    }
                }
            }
            _ => {}
        }

        if mode_now != "degree" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "MAX DEPTH");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "max_depth",
                    id: MAX_DEPTH_FIELD,
                    prefix: "",
                    suffix: "hops",
                    hint: "50",
                    bounds: (1, 1_000),
                },
            ) {
                draft.set("max_depth", next);
                changed = true;
            }
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "walk-graph",
    verb: "walk-graph",
    stage: Stage::Model,
    icon: "hierarchy",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "graph",
        from: By::Nothing,
        with_by: false,
    },
};

/// `walk-graph`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::test_fact;
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "walk-graph".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    #[test]
    fn mode_switches_clear_forbidden_arguments_and_seed_columns() {
        let cols: Vec<String> = ["node_id", "parent_id", "amount"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("node_id", "BIGINT"),
            test_fact("parent_id", "BIGINT"),
            test_fact("amount", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("org"),
            column: Some("parent_id"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        assert_eq!(draft.value("mode"), Some("degree"));
        assert_eq!(draft.value("source_column"), Some("node_id"));
        assert_eq!(draft.value("target_column"), Some("parent_id"));

        set_mode(&mut draft, "rollup", &b);
        assert_eq!(draft.value("mode"), Some("rollup"));
        assert_eq!(draft.value("source_column"), Some(""));
        assert_eq!(draft.value("target_column"), Some(""));
        assert_eq!(draft.value("id_column"), Some("node_id"));
        assert_eq!(draft.value("parent_column"), Some("parent_id"));
        assert_eq!(draft.value("value_column"), Some("amount"));

        draft.set("max_depth", "10".to_string());
        set_mode(&mut draft, "degree", &b);
        assert_eq!(draft.value("id_column"), Some(""));
        assert_eq!(draft.value("value_column"), Some(""));
        assert_eq!(draft.value("max_depth"), Some(""));
        assert_eq!(draft.value("source_column"), Some("node_id"));
        assert_eq!(draft.value("target_column"), Some("parent_id"));
    }

    #[test]
    fn hierarchy_columns_do_not_swap_when_parent_id_precedes_node_id() {
        let cols: Vec<String> = ["parent_id", "node_id", "amount"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("parent_id", "BIGINT"),
            test_fact("node_id", "BIGINT"),
            test_fact("amount", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("org"),
            column: Some("parent_id"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        set_mode(&mut draft, "hierarchy_paths", &b);
        assert_eq!(draft.value("id_column"), Some("node_id"));
        assert_eq!(draft.value("parent_column"), Some("parent_id"));

        set_mode(&mut draft, "rollup", &b);
        assert_eq!(draft.value("id_column"), Some("node_id"));
        assert_eq!(draft.value("parent_column"), Some("parent_id"));
        assert_eq!(draft.value("value_column"), Some("amount"));
    }
}
