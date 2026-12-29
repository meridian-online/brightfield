//! Declarative window slot for `stata_write@1`: writes a table to a Stata data
//! file (`.dta`) inside the Protocol's folder.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let stem = begin
        .table
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(slug_step_name)
        .unwrap_or_else(|| "export".to_string());
    BTreeMap::from([(
        "dest".to_string(),
        serde_json::Value::String(destination_picker::default_destination(&stem, "dta", false)),
    )])
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "dest" => destination_picker::operator_field(key, cx, ui, "dta", false),
        _ => false,
    }
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || "export_stata".to_string(),
            |input| slug_step_name(&format!("export_{input}_stata")),
        )
}

/// The `stata_write@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "stata_write",
    op_ref: "stata_write@1",
    verb: "op-stata-write",
    stage: Stage::Publish,
    icon: "chart-histogram",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: None,
    full_edition: false,
    name_rule: step_name,
    follow: None,
    notes: None,
};

/// Slot reader registered in [`super::OPERATORS`].
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperatorDescription;

    fn empty_desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "stata_write".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Write a Stata file".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        }
    }

    fn begun(table: Option<&str>) -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table,
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with = defaults(&begin);
        if let Some(table) = table {
            draft
                .with
                .insert("input".to_string(), serde_json::json!(table));
        }
        draft
    }

    #[test]
    fn fresh_draft_defaults_destination_and_passes_arcs_check() {
        let draft = begun(Some("survey_results"));
        assert_eq!(
            draft.with.get("dest").and_then(serde_json::Value::as_str),
            Some("exports/survey_results.dta")
        );
        assert_eq!(step_name(&draft), "export_survey_results_stata");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("stata_write@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn fallback_step_name_and_non_dta_rejection() {
        let mut draft = begun(None);
        assert_eq!(step_name(&draft), "export_stata");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("survey"));
        draft
            .with
            .insert("dest".to_string(), serde_json::json!("exports/survey.csv"));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("stata_write@1 is in arc's catalogue");
        assert!(!checked.valid, "non-.dta destination must be rejected");
    }
}
