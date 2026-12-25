//! `parse-address` in the window: split a column of United States addresses
//! into street number, street name, unit, city, state, ZIP code and nine other
//! parts with DuckDB's `us_address_standardizer` extension, asked in a form in
//! the inspector's Operation section.
//!
//! It starts from `ctrl-u` on a cell, from "Split US addresses" on a column
//! header's menu, from the Shape ribbon tab, from the Data menu, or from the
//! palette. It opens on the cursor's column with arc's defaults (the `address_`
//! prefix, the source column kept), so its preview is an answer as it opens.

use meridian_design::spacing;

use super::form::{bool_toggle, caption, column_single_select, note, scroll_form, text_field};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `prefix` text field.
pub const PREFIX_FIELD: &str = "parse-address-prefix";

/// The prefix arc puts before each new column when the draft gives none.
pub const DEFAULT_PREFIX: &str = "address_";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("parse-address")))?;
    let mut draft = Draft::empty("parse-address");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "parse-address-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ADDRESS COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "parse-address-column",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }
        note(
            ui,
            cx,
            "Adds street number, street name, unit, city, state, ZIP code and nine other \
             parts, one column each. Uses the us_address_standardizer DuckDB extension \
             (loaded before preview locks).",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NEW COLUMNS START WITH");
        if let Some(next) = text_field(ui, draft, "prefix", PREFIX_FIELD, DEFAULT_PREFIX) {
            draft.set("prefix", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        let keep_source = draft.value("keep_source").map(str::trim) != Some("false");
        if let Some(next) = bool_toggle(ui, cx, "Keep the address column", keep_source) {
            draft.set(
                "keep_source",
                if next {
                    String::new()
                } else {
                    "false".to_string()
                },
            );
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
    long_name: "parse-address",
    verb: "parse-address",
    stage: Stage::Shape,
    icon: "mailbox",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "address",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `parse-address`'s slot.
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
            long_name: "parse-address".to_string(),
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
    fn begin_takes_the_cursors_column_and_leaves_arcs_defaults_unset() {
        let cols = vec!["id".to_string(), "addr".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("offices"),
            column: Some("addr"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.long_name, "parse-address");
        assert_eq!(draft.on.as_deref(), Some("offices"));
        assert_eq!(draft.value("column"), Some("addr"));
        assert_eq!(draft.value("prefix"), None);
        assert_eq!(draft.value("keep_source"), None);
    }

    #[test]
    fn begin_without_a_column_says_it_needs_one() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let refused = begin(&Begin {
            start: Start::Cell,
            table: Some("offices"),
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect_err("no column, no draft");
        assert!(refused.ends_with("needs a column."), "{refused}");
    }
}
