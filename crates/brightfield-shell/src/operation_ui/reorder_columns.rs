//! `reorder-columns` in the window: place chosen columns first in the order
//! named, keeping or dropping the remaining columns, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from `shift-q` on a cell, from "Reorder columns" on a column
//! header's menu, or from the palette. It opens with the cursor's column (or
//! the table's first column) placed first and `keep_others` left at arc's
//! default (`true`), so the preview renders at once and Enter keeps the step
//! (`<table>_reordered`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use meridian_egui::{list_row, ListRow, RowHeight};

use super::form::{
    caption, choice_row, format_column_list, list_contains, note, parse_column_list, scroll_form,
    COLUMN_LIST_MAX_HEIGHT,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

const KEEP_OPTIONS: [(&str, &str); 2] = [("true", "keep rest"), ("false", "drop rest")];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("reorder-columns")
        )
    })?;
    let first = b
        .column
        .and_then(|cur| b.columns.iter().find(|c| c.eq_ignore_ascii_case(cur)))
        .or_else(|| b.columns.first())
        .ok_or_else(|| {
            format!(
                "{} needs at least one column.",
                super::title("reorder-columns")
            )
        })?;
    let mut draft = Draft::empty("reorder-columns");
    draft.on = Some(table.to_string());
    draft.set("columns", format_column_list(std::slice::from_ref(first)));
    Ok(draft)
}

/// Move the column at `index` up (`delta = -1`) or down (`delta = 1`) in
/// `columns`. Returns `true` when the list changed.
fn move_item(columns: &mut [String], index: usize, delta: isize) -> bool {
    let Some(target) = index.checked_add_signed(delta) else {
        return false;
    };
    if target >= columns.len() || target == index {
        return false;
    }
    columns.swap(index, target);
    true
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let font = ui_font();

    scroll_form(ui, "reorder-columns-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FIRST COLUMNS");
        let mut chosen = parse_column_list(draft.value("columns").unwrap_or_default());
        if chosen.is_empty() {
            note(ui, cx, "Pick at least one column below.");
        } else {
            let mut action: Option<(usize, isize)> = None;
            let mut remove_at: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("reorder-columns-chosen")
                .max_height(COLUMN_LIST_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let count = chosen.len();
                    for (idx, col) in chosen.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{}. {col}", idx + 1))
                                    .font(font.clone())
                                    .color(primary),
                            );
                            if idx > 0
                                && ui
                                    .small_button(
                                        egui::RichText::new("\u{2191}").font(font.clone()),
                                    )
                                    .clicked()
                            {
                                action = Some((idx, -1));
                            }
                            if idx + 1 < count
                                && ui
                                    .small_button(
                                        egui::RichText::new("\u{2193}").font(font.clone()),
                                    )
                                    .clicked()
                            {
                                action = Some((idx, 1));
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
            if let Some((idx, delta)) = action {
                if move_item(&mut chosen, idx, delta) {
                    draft.set("columns", format_column_list(&chosen));
                    changed = true;
                }
            } else if let Some(idx) = remove_at {
                chosen.remove(idx);
                draft.set("columns", format_column_list(&chosen));
                changed = true;
            }
        }

        let remaining: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| !list_contains(&chosen, c))
            .cloned()
            .collect();
        if !remaining.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "ADD COLUMNS");
            let mut added = None;
            egui::ScrollArea::vertical()
                .id_salt("reorder-columns-add")
                .max_height(COLUMN_LIST_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for col in &remaining {
                        let row = list_row(ui, ListRow::new(RowHeight::Dense), |ui, _| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("+ {col}"))
                                        .font(font.clone())
                                        .color(primary),
                                )
                                .selectable(false),
                            );
                        });
                        if row.clicked() {
                            added = Some(col.clone());
                        }
                    }
                });
            if let Some(col) = added {
                chosen.push(col);
                draft.set("columns", format_column_list(&chosen));
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OTHER COLUMNS");
        let keep = match draft.value("keep_others").map(str::trim) {
            Some("false") => "false",
            _ => "true",
        };
        if let Some(choice) = choice_row(ui, &KEEP_OPTIONS, keep) {
            if choice == "true" {
                draft.set("keep_others", String::new());
            } else {
                draft.set("keep_others", "false".to_string());
            }
            changed = true;
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "reorder-columns",
    verb: "reorder-columns",
    stage: Stage::Shape,
    icon: "arrows-sort",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "reordered",
        from: By::Nothing,
        with_by: false,
    },
};

/// `reorder-columns`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "reorder-columns".to_string(),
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
    fn begin_puts_cursor_column_first_and_move_item_swaps() {
        let cols: Vec<String> = ["city", "house_age", "rooms"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("columns"), Some("house_age"));
        assert_eq!(draft.value("keep_others"), None);

        let mut list = vec!["house_age".to_string(), "city".to_string()];
        assert!(move_item(&mut list, 1, -1));
        assert_eq!(list, ["city", "house_age"]);
        assert!(!move_item(&mut list, 0, -1));
        assert!(!move_item(&mut list, 1, 1));
    }
}
