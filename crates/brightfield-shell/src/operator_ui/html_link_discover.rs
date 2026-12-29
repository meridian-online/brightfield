//! Declarative window slot for `html_link_discover@1`: fetches an HTML index
//! page and writes every matching `href` address (one per line) to a file
//! inside the Protocol folder.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::web_creds;
use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};

/// Default output file for discovered addresses until the analyst names one.
pub const DEFAULT_OUT: &str = "raw/discovered_links.txt";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    )])
}

fn url_stem(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let before_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let path = before_query
        .split_once('/')
        .map(|(_, rest)| rest.trim_end_matches('/'))
        .filter(|rest| !rest.is_empty());
    if let Some(p) = path {
        if let Some(stem) = file_stem_slug(p) {
            return Some(stem);
        }
    }
    let host = before_query.split('/').next().unwrap_or_default();
    let host_only = host.split(':').next().unwrap_or(host);
    host_only
        .chars()
        .any(|c| c.is_ascii_alphanumeric())
        .then(|| slug_step_name(host_only))
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("url")
        .and_then(serde_json::Value::as_str)
        .and_then(url_stem)
        .map_or_else(
            || "discover_links".to_string(),
            |stem| slug_step_name(&format!("discover_{stem}")),
        )
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "out" => destination_picker::operator_field("out", cx, ui, "txt", false),
        "headers_env" => {
            web_creds::draw_headers_env_widget(cx, ui);
            true
        }
        _ => false,
    }
}

/// The `html_link_discover@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "html_link_discover",
    op_ref: "html_link_discover@1",
    verb: "op-html-link-discover",
    stage: Stage::Connect,
    icon: "link",
    start: OperatorStart::Protocol,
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
            long_name: "html_link_discover".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Discover links on a web page".to_string(),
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

    #[test]
    fn url_and_pattern_pass_arcs_check_and_bad_regex_is_refused() {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table: None,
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
        assert_eq!(step_name(&draft), "discover_links");

        draft.with.insert(
            "url".to_string(),
            serde_json::json!("https://example.org/downloads/"),
        );
        draft
            .with
            .insert("pattern".to_string(), serde_json::json!(r"\.csv$"));
        assert_eq!(step_name(&draft), "discover_downloads");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("html_link_discover checks");
        assert!(checked.valid, "{:?}", checked.faults);

        draft
            .with
            .insert("pattern".to_string(), serde_json::json!("[unclosed"));
        let bad = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("html_link_discover checks");
        assert!(!bad.valid);
    }
}
