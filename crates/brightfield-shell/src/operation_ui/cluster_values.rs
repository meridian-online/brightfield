//! `cluster-values` in the window: group near-duplicate text values by
//! fingerprint, Soundex, or edit distance and merge each cluster or add a
//! matching key column, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-v` on a cell, from "Merge near-duplicate values" on a
//! column header's menu, or from the palette. It opens in `fingerprint` +
//! `merge` mode on the cursor's column, so the preview renders at once and
//! Enter keeps the step (`<table>_clustered_<column>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, note, scroll_form, stepped_int_field, text_field,
    SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 3] = [
    ("fingerprint", "fingerprint"),
    ("soundex", "soundex"),
    ("levenshtein", "levenshtein"),
];

const OUTPUTS: [(&str, &str); 2] = [("merge", "merge values"), ("key", "cluster key")];

/// The id of the form's `max_distance` stepped integer field.
pub const MAX_DISTANCE_FIELD: &str = "cluster-values-max-distance";

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "cluster-values-into";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("cluster-values")))?;
    let mut draft = Draft::empty("cluster-values");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    Ok(draft)
}

/// Switch `method`, clearing `max_distance` outside `levenshtein` and resetting
/// `output` from `key` to `merge` when entering `levenshtein`.
fn set_method(draft: &mut Draft, method: &str) {
    if method == "fingerprint" {
        draft.set("method", String::new());
    } else {
        draft.set("method", method.to_string());
    }
    if method == "levenshtein" {
        if draft.value("output").map(str::trim) == Some("key") {
            draft.set("output", String::new());
        }
        if draft
            .value("max_distance")
            .is_none_or(|v| v.trim().is_empty())
        {
            draft.set("max_distance", "1".to_string());
        }
    } else {
        draft.set("max_distance", String::new());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "cluster-values-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "cluster-values-source",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("fingerprint")
            .to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            set_method(draft, chosen);
            changed = true;
        }

        let method_now = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("fingerprint");

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT");
        if method_now == "levenshtein" {
            note(
                ui,
                cx,
                "Levenshtein clusters always merge to each cluster's most common value.",
            );
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "MAX EDIT DISTANCE");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "max_distance",
                    id: MAX_DISTANCE_FIELD,
                    prefix: "At most",
                    suffix: "edits",
                    hint: "1",
                    bounds: (1, 5),
                },
            ) {
                draft.set("max_distance", next);
                changed = true;
            }
        } else {
            let output = draft
                .value("output")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("merge")
                .to_string();
            if let Some(chosen) = choice_row(ui, &OUTPUTS, &output) {
                if chosen == "merge" {
                    draft.set("output", String::new());
                } else {
                    draft.set("output", chosen.to_string());
                }
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT COLUMN");
        if let Some(text) = text_field(ui, draft, "into", INTO_FIELD, "blank replaces in place") {
            draft.set("into", text);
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
    long_name: "cluster-values",
    verb: "cluster-values",
    stage: Stage::Shape,
    icon: "list-details",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "clustered",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `cluster-values`'s slot.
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
            long_name: "cluster-values".to_string(),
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
    fn switching_to_levenshtein_resets_key_output_and_seeds_max_distance() {
        let cols = vec!["city".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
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
        draft.set("output", "key".to_string());

        set_method(&mut draft, "levenshtein");
        assert_eq!(draft.value("method"), Some("levenshtein"));
        assert_eq!(draft.value("output"), Some(""));
        assert_eq!(draft.value("max_distance"), Some("1"));

        set_method(&mut draft, "soundex");
        assert_eq!(draft.value("method"), Some("soundex"));
        assert_eq!(draft.value("max_distance"), Some(""));
    }
}
