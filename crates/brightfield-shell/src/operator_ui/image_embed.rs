//! Declarative window slot for `image_embed@1`: turns image files named by a
//! table column into 512-number CLIP ViT-B/32 vectors (`FLOAT[]`), using a
//! pinned local asset pack (`clip-vit-b32`) downloaded once.

use std::collections::BTreeMap;

use super::{
    output_beside_input, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi,
    Stage,
};

/// The pinned pack `image_embed@1` reads.
pub const CLIP_PACK: &str = "clip-vit-b32";

/// What the form says about the model the step reads. The pack's size is said
/// where arc's catalogue is read: by the band over the canvas once the step is
/// saved, and by the sheet a Run raises.
pub const MODEL_NOTE: &str = "Needs the CLIP ViT-B/32 image encoder, downloaded once for this \
     computer and pinned in this Protocol. Run shows its size and asks before downloading.";

fn follow(draft: &OperatorDraft) -> Option<(&'static str, String)> {
    output_beside_input(draft, "_vectors")
}

const IMAGE_WORDS: [&str; 4] = ["image", "photo", "picture", "img"];
const PATH_WORDS: [&str; 2] = ["path", "file"];

fn has_any_word(column: &str, targets: &[&str]) -> bool {
    super::standardise_contact::words(column)
        .iter()
        .any(|word| targets.contains(&word.as_str()))
}

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut with = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    with.insert(
        "output".to_string(),
        serde_json::Value::String(slug_step_name(&format!("{table}_vectors"))),
    );
    let column = begin
        .column
        .filter(|column| !column.is_empty())
        .or_else(|| {
            begin
                .columns
                .iter()
                .map(String::as_str)
                .find(|column| has_any_word(column, &IMAGE_WORDS))
        })
        .or_else(|| {
            begin
                .columns
                .iter()
                .map(String::as_str)
                .find(|column| has_any_word(column, &PATH_WORDS))
        })
        .or_else(|| begin.columns.first().map(String::as_str));
    if let Some(column) = column {
        with.insert(
            "column".to_string(),
            serde_json::Value::String(column.to_string()),
        );
    }
    with
}

fn step_name(draft: &OperatorDraft) -> String {
    let text = |key: &str| {
        draft
            .with
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let table = text("input").unwrap_or("table");
    match text("column") {
        Some(column) => slug_step_name(&format!("{table}_vectors_{column}")),
        None => slug_step_name(&format!("{table}_vectors")),
    }
}

fn notes(_: &OperatorDraft) -> Vec<String> {
    vec![MODEL_NOTE.to_string()]
}

/// The `image_embed@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "image_embed",
    op_ref: "image_embed@1",
    verb: "op-image-embed",
    stage: Stage::Model,
    icon: "eye",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults,
    field_widget: None,
    check: None,
    full_edition: false,
    name_rule: step_name,
    notes: Some(notes),
    follow: Some(follow),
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
            long_name: "image_embed".to_string(),
            kind: "operator".to_string(),
            stage: "model".to_string(),
            version: "1".to_string(),
            title: "Turn images into vectors".to_string(),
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

    fn seeded(columns: &[&str], cursor: Option<&str>) -> BTreeMap<String, serde_json::Value> {
        let desc = empty_desc();
        let columns: Vec<String> = columns.iter().map(|c| (*c).to_string()).collect();
        let begin = OperatorBegin {
            table: Some("photos"),
            column: cursor,
            columns: &columns,
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        defaults(&begin)
    }

    fn column(with: &BTreeMap<String, serde_json::Value>) -> Option<&str> {
        with.get("column").and_then(serde_json::Value::as_str)
    }

    #[test]
    fn defaults_take_the_cursors_column_and_pass_arcs_check() {
        let mut with = seeded(&["id", "caption", "image_path"], Some("caption"));
        assert_eq!(column(&with), Some("caption"));
        assert_eq!(
            with.get("output").and_then(serde_json::Value::as_str),
            Some("photos_vectors")
        );
        with.insert("input".to_string(), serde_json::json!("photos"));
        let with_obj = serde_json::Value::Object(with.into_iter().collect());
        let checked = arc::spec::check_operator_with("image_embed@1", &with_obj)
            .expect("image_embed@1 is in arc's catalogue");
        assert!(
            checked.valid,
            "seeded defaults must pass check_operator_with: {:?}",
            checked.faults
        );
    }

    #[test]
    fn with_no_cursor_prefers_image_or_path_column_then_first() {
        assert_eq!(
            column(&seeded(&["id", "caption", "image_path"], None)),
            Some("image_path")
        );
        assert_eq!(
            column(&seeded(&["profile_id", "pathology", "image_path"], None)),
            Some("image_path")
        );
        assert_eq!(
            column(&seeded(&["file_size", "photo"], None)),
            Some("photo")
        );
        assert_eq!(
            column(&seeded(&["id", "file_path"], None)),
            Some("file_path")
        );
        assert_eq!(column(&seeded(&["id", "caption"], None)), Some("id"));
        assert_eq!(column(&seeded(&[], None)), None);
    }

    #[test]
    fn step_name_holds_the_table_and_the_column() {
        let mut draft = OperatorDraft::empty("image_embed", "image_embed@1");
        draft
            .with
            .insert("input".to_string(), serde_json::json!("Photos"));
        assert_eq!(step_name(&draft), "photos_vectors");
        draft
            .with
            .insert("column".to_string(), serde_json::json!("Image Path"));
        assert_eq!(step_name(&draft), "photos_vectors_image_path");
    }

    #[test]
    fn the_note_names_the_model_and_that_run_asks() {
        let draft = OperatorDraft::empty("image_embed", "image_embed@1");
        let said = (UI.notes.expect("the slot has notes"))(&draft);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("CLIP ViT-B/32"), "{said:?}");
        assert!(said[0].contains("asks before downloading"), "{said:?}");
    }
}
