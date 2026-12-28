//! Declarative window slot for `opendal_list@1`: lists the files held by a
//! bucket, file server, or HDFS folder into a Parquet file inside the Protocol
//! folder.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::web_creds;
use super::{
    slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart, OperatorUi, Stage,
};

/// Default Parquet listing destination inside the Protocol folder.
pub const DEFAULT_TO: &str = "raw/stored_files.parquet";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "to".to_string(),
        serde_json::Value::String(DEFAULT_TO.to_string()),
    )])
}

/// Extract a bucket or folder label from `from` for the default step name.
fn uri_bucket_or_folder(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let without_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme)
        .trim_end_matches('/');
    if without_query.is_empty() {
        return None;
    }
    let chosen = match without_query.split_once('/') {
        Some((_, path)) if !path.trim_matches('/').is_empty() => path
            .rsplit('/')
            .find(|seg| !seg.trim().is_empty())
            .unwrap_or(without_query),
        Some((authority, _)) => authority.split(':').next().unwrap_or(authority),
        None => without_query.split(':').next().unwrap_or(without_query),
    };
    let slug = slug_step_name(chosen);
    (slug != "step").then_some(slug)
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .and_then(uri_bucket_or_folder)
        .map_or_else(
            || "list_stored_files".to_string(),
            |seg| slug_step_name(&format!("list_{seg}")),
        )
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "from" => destination_picker::operator_remote_field(
            "from",
            cx,
            ui,
            true,
            true,
            Some(destination_picker::SOURCE_TITLE),
        ),
        "to" => destination_picker::operator_field("to", cx, ui, "parquet", false),
        "credential" => {
            web_creds::draw_store_credential_widget(cx, ui, "from", false);
            true
        }
        _ => false,
    }
}

static UI: OperatorUi = OperatorUi {
    op_name: "opendal_list",
    op_ref: "opendal_list@1",
    verb: "op-opendal-list",
    stage: Stage::Connect,
    icon: "folder",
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

/// `opendal_list@1`'s slot.
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_ui::GroupCandidate;
    use crate::secrets::GroupTemplate;

    #[test]
    fn defaults_and_step_name_follow_bucket_and_folder() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        assert_eq!(step_name(&draft), "list_stored_files");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://analytics-bucket/"),
        );
        assert_eq!(step_name(&draft), "list_analytics_bucket");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://analytics-bucket/raw/2026-04/"),
        );
        assert_eq!(step_name(&draft), "list_2026_04");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("sftp://files.example:22/incoming/drops"),
        );
        assert_eq!(step_name(&draft), "list_drops");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("webhdfs://namenode:9870/"),
        );
        assert_eq!(step_name(&draft), "list_namenode");
    }

    #[test]
    fn s3_list_with_credential_and_recursive_validates_with_arc() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft
            .with
            .insert("from".to_string(), serde_json::json!("s3://warehouse/raw/"));
        draft
            .with
            .insert("to".to_string(), serde_json::json!(DEFAULT_TO));
        draft
            .with
            .insert("recursive".to_string(), serde_json::json!(false));
        let group = GroupCandidate {
            id: "g-s3".to_string(),
            label: "Warehouse S3".to_string(),
            template: GroupTemplate::S3R2,
            slots: vec!["key_id".to_string(), "secret".to_string()],
        };
        let mut picks = BTreeMap::new();
        web_creds::apply_store_credential_group(&mut draft, &mut picks, "s3", &group);
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("opendal_list checks");
        assert!(checked.valid, "{:?}", checked.faults);
        assert_eq!(picks.len(), 2);
    }
}
