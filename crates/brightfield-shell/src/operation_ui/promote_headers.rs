//! `promote-headers` in the window: promote a data row to column headers,
//! demote headers into the first row, or clean existing column names, asked in
//! a form in the inspector's Operation section.
//!
//! It starts from `shift-h` on a cell, from "Promote a row to headers" on a
//! column header's menu, or from the palette. It opens in `promote` mode on
//! row `1`, so the preview renders at once and Enter keeps the step
//! (`<table>_headers`).

use meridian_design::spacing;

use super::form::{caption, choice_row, note, scroll_form, stepped_int_field, SteppedIntField};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 3] = [
    ("promote", "promote row"),
    ("demote", "demote headers"),
    ("clean", "clean names"),
];

const CLEAN_STYLES: [(&str, &str); 4] = [
    ("snake", "snake_case"),
    ("lower", "lower"),
    ("upper", "UPPER"),
    ("trim", "trim"),
];

/// The id of the form's `row` stepped integer field.
pub const ROW_FIELD: &str = "promote-headers-row";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("promote-headers")
        )
    })?;
    let mut draft = Draft::empty("promote-headers");
    draft.on = Some(table.to_string());
    draft.set("row", "1".to_string());
    Ok(draft)
}

/// Switch `mode`, clearing mode-forbidden options (`row` outside `promote`,
/// `style` outside `clean`) and restoring defaults for the new mode.
fn set_mode(draft: &mut Draft, mode: &str) {
    if mode == "promote" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    match mode {
        "promote" => {
            draft.set("style", String::new());
            if draft.value("row").is_none_or(|v| v.trim().is_empty()) {
                draft.set("row", "1".to_string());
            }
        }
        "demote" => {
            draft.set("row", String::new());
            draft.set("style", String::new());
        }
        "clean" => {
            draft.set("row", String::new());
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "promote-headers-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("promote")
            .to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen);
            changed = true;
        }

        let mode_now = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("promote");
        match mode_now {
            "promote" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "HEADER ROW");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "row",
                        id: ROW_FIELD,
                        prefix: "Row",
                        suffix: "",
                        hint: "1",
                        bounds: (1, 100_000),
                    },
                ) {
                    draft.set("row", next);
                    changed = true;
                }
                note(ui, cx, "Rows up to and including this row are removed.");
            }
            "clean" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NAMING STYLE");
                let style = draft
                    .value("style")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("snake")
                    .to_string();
                if let Some(chosen) = choice_row(ui, &CLEAN_STYLES, &style) {
                    if chosen == "snake" {
                        draft.set("style", String::new());
                    } else {
                        draft.set("style", chosen.to_string());
                    }
                    changed = true;
                }
            }
            _ => {
                ui.add_space(spacing::SPACE_4);
                note(
                    ui,
                    cx,
                    "Current headers become the first data row under column0, column1, \u{2026}",
                );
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
    long_name: "promote-headers",
    verb: "promote-headers",
    stage: Stage::Shape,
    icon: "table",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "headers",
        from: By::Nothing,
        with_by: false,
    },
};

/// `promote-headers`'s slot.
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
            long_name: "promote-headers".to_string(),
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
    fn mode_switches_clear_row_and_style_for_incompatible_modes() {
        let cols = vec!["city".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("raw"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("row"), Some("1"));
        assert_eq!(draft.value("mode"), None);

        set_mode(&mut draft, "clean");
        assert_eq!(draft.value("mode"), Some("clean"));
        assert_eq!(draft.value("row"), Some(""));

        draft.set("style", "upper".to_string());
        set_mode(&mut draft, "demote");
        assert_eq!(draft.value("mode"), Some("demote"));
        assert_eq!(draft.value("style"), Some(""));

        set_mode(&mut draft, "promote");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("row"), Some("1"));
    }
}
