//! `write-feed`: write a table as an RSS 2.0 or Atom feed, one item per row,
//! using DuckDB's vetted `webbed` extension.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, is_temporal_column, note, scroll_form, text_field,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

/// Widget id for the feed title input.
pub const TITLE_FIELD: &str = "op-write-feed-title";

/// Widget id for the feed link input (`http://` or `https://`).
pub const LINK_FIELD: &str = "op-write-feed-link";

/// Widget id for the optional feed description input.
pub const DESCRIPTION_FIELD: &str = "op-write-feed-description";

/// Widget id for the Atom author input.
pub const AUTHOR_FIELD: &str = "op-write-feed-author";

const FORMATS: [(&str, &str); 2] = [("", "RSS 2.0"), ("atom", "Atom")];

const DEST_OPTIONS: DestinationOptions = DestinationOptions {
    default_ext: "xml",
    allow_directory: false,
    allow_remote: true,
    inside_only: false,
};

fn is_atom(draft: &Draft) -> bool {
    draft.value("format").map(str::trim) == Some("atom")
}

fn preferred_item_title<'a>(b: &'a Begin<'a>) -> Option<&'a str> {
    const TITLE_NAMES: [&str; 4] = ["title", "name", "headline", "subject"];
    for wanted in TITLE_NAMES {
        if let Some(col) = b.columns.iter().find(|c| c.eq_ignore_ascii_case(wanted)) {
            return Some(col.as_str());
        }
    }
    b.column.or_else(|| b.columns.first().map(String::as_str))
}

fn first_temporal_column<'a>(b: &'a Begin<'a>) -> Option<&'a str> {
    b.columns
        .iter()
        .find(|col| is_temporal_column(b, col))
        .map(String::as_str)
}

fn switch_format(draft: &mut Draft, next: &'static str, b: &Begin<'_>) {
    draft.set("format", next.to_string());
    if next != "atom" {
        // `arc` forbids `author` in RSS mode.
        draft.set("author", String::new());
    } else if draft.value("item_date").is_none_or(|v| v.trim().is_empty()) {
        if let Some(col) = first_temporal_column(b) {
            draft.set("item_date", col.to_string());
        }
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table.", super::title("write-feed")))?;
    let mut draft = Draft::empty("write-feed");
    draft.on = Some(table.to_string());
    draft.set("title", table.to_string());
    if let Some(col) = preferred_item_title(b) {
        draft.set("item_title", col.to_string());
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut event = FormEvent::None;
    let atom = is_atom(draft);
    scroll_form(ui, "op-write-feed", |ui| {
        caption(ui, cx, "FORMAT");
        let current_format = if atom { "atom" } else { "" };
        if let Some(next) = choice_row(ui, &FORMATS, current_format) {
            switch_format(draft, next, cx.begin);
            event = FormEvent::Changed;
        }
        let atom = is_atom(draft);

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "DESTINATION");
        let dest_ev = draft_field(ui, draft, "path", false, DEST_OPTIONS, cx.protocol_dir);
        if dest_ev != FormEvent::None {
            event = dest_ev;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "FEED DETAILS");
        if let Some(title) = text_field(ui, draft, "title", TITLE_FIELD, "Feed title") {
            draft.set("title", title);
            event = FormEvent::Changed;
        }
        ui.add_space(spacing::SPACE_1);
        if let Some(link) = text_field(ui, draft, "link", LINK_FIELD, "https://example.com") {
            draft.set("link", link);
            event = FormEvent::Changed;
        }
        ui.add_space(spacing::SPACE_1);
        if let Some(desc) = text_field(
            ui,
            draft,
            "description",
            DESCRIPTION_FIELD,
            "Description (optional)",
        ) {
            draft.set("description", desc);
            event = FormEvent::Changed;
        }
        if atom {
            ui.add_space(spacing::SPACE_1);
            if let Some(author) = text_field(ui, draft, "author", AUTHOR_FIELD, "Feed author") {
                draft.set("author", author);
                event = FormEvent::Changed;
            }
            note(
                ui,
                cx,
                "Atom feeds require author, item date, and either item link or item id.",
            );
        } else {
            note(ui, cx, "RSS 2.0 feed. Uses the webbed extension.");
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "ITEM TITLE COLUMN");
        if draw_column_field(
            ui,
            draft,
            cx,
            "op-write-feed-item-title",
            "op-write-feed-item-title-text",
            "item_title",
            None,
            "Column name",
        ) {
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        caption(
            ui,
            cx,
            if atom {
                "ITEM LINK COLUMN (REQUIRED UNLESS ITEM ID IS SET)"
            } else {
                "ITEM LINK COLUMN (OPTIONAL)"
            },
        );
        if draw_column_field(
            ui,
            draft,
            cx,
            "op-write-feed-item-link",
            "op-write-feed-item-link-text",
            "item_link",
            Some("None"),
            "Column name (optional)",
        ) {
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "ITEM DESCRIPTION COLUMN (OPTIONAL)");
        if draw_column_field(
            ui,
            draft,
            cx,
            "op-write-feed-item-description",
            "op-write-feed-item-description-text",
            "item_description",
            Some("None"),
            "Column name (optional)",
        ) {
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        caption(
            ui,
            cx,
            if atom {
                "ITEM DATE COLUMN (REQUIRED FOR ATOM)"
            } else {
                "ITEM DATE COLUMN (OPTIONAL)"
            },
        );
        if draw_column_field(
            ui,
            draft,
            cx,
            "op-write-feed-item-date",
            "op-write-feed-item-date-text",
            "item_date",
            if atom { None } else { Some("None") },
            if atom {
                "Timestamp or date column"
            } else {
                "Column name (optional)"
            },
        ) {
            event = FormEvent::Changed;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "ITEM ID COLUMN (OPTIONAL)");
        if draw_column_field(
            ui,
            draft,
            cx,
            "op-write-feed-item-id",
            "op-write-feed-item-id-text",
            "item_id",
            Some("None"),
            "Column name (optional)",
        ) {
            event = FormEvent::Changed;
        }
    });
    event
}

/// Draw a column selector when `cx.begin.columns` is populated, or fall back to
/// a plain text input when no upstream table schema is loaded yet (for example
/// editing a saved feed step on an unrun derived table, where `write-feed`'s
/// preview emits a synthetic `line` column rather than upstream columns).
#[allow(clippy::too_many_arguments)]
fn draw_column_field(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    cx: &FormCx<'_>,
    select_id: &str,
    text_id: &str,
    key: &'static str,
    none_label: Option<&str>,
    hint: &str,
) -> bool {
    if cx.begin.columns.is_empty() {
        if let Some(typed) = text_field(ui, draft, key, text_id, hint) {
            draft.set(key, typed);
            return true;
        }
        return false;
    }
    let mut columns = cx.begin.columns.to_vec();
    if let Some(current) = draft.value(key).map(str::trim).filter(|v| !v.is_empty()) {
        if !columns.iter().any(|c| c.eq_ignore_ascii_case(current)) {
            columns.push(current.to_string());
        }
    }
    if let Some(picked) =
        column_single_select(ui, cx, select_id, &columns, draft.value(key), none_label)
    {
        draft.set(key, picked.unwrap_or_default());
        return true;
    }
    false
}

/// The `write-feed` operation in the window.
pub static UI: OperationUi = OperationUi {
    long_name: "write-feed",
    verb: "write-feed",
    stage: Stage::Publish,
    icon: "world",
    starts: &[Start::DestinationModal {
        default_ext: "xml",
        allow_directory: false,
        allow_remote: true,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "feed",
        from: By::Nothing,
        with_by: false,
    },
};

/// Slot reader for [`super::OPERATIONS`].
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::{empty_description, test_fact};
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_prefers_title_column_leaves_link_empty_and_format_switch_cleans_author() {
        let cols = vec![
            "id".to_string(),
            "title".to_string(),
            "published".to_string(),
            "url".to_string(),
        ];
        let facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("title", "VARCHAR"),
            test_fact("published", "TIMESTAMP"),
            test_fact("url", "VARCHAR"),
        ];
        let desc = empty_description("write-feed");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();
        let b = Begin {
            start: UI.starts[0],
            table: Some("posts"),
            column: Some("id"),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins on table");
        assert_eq!(draft.value("title"), Some("posts"));
        assert_eq!(draft.value("item_title"), Some("title"));
        assert_eq!(draft.value("link"), None);

        // Switching to Atom proposes the temporal column for `item_date`.
        switch_format(&mut draft, "atom", &b);
        assert!(is_atom(&draft));
        assert_eq!(draft.value("item_date"), Some("published"));
        draft.set("author", "Editorial".to_string());
        draft.set("path", "exports/posts.xml".to_string());
        draft.set("link", "https://example.com/posts".to_string());
        draft.set("item_link", "url".to_string());

        let args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::String(v)))
            .collect();
        let built = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-feed",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "posts_feed",
            arguments: &args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
        })
        .expect("arc accepts atom write-feed request");
        assert!(crate::generated::is_sink_model(&built.model));
        assert!(built.model.contains("http://www.w3.org/2005/Atom"));

        // Switching back to RSS clears `author` so arc accepts RSS mode.
        switch_format(&mut draft, "", &b);
        assert!(!is_atom(&draft));
        assert!(draft.request().args.iter().all(|(k, _)| k != "author"));
        let rss_args: serde_json::Map<String, serde_json::Value> = draft
            .request()
            .args
            .into_iter()
            .map(|(k, v)| (k, serde_json::Value::String(v)))
            .collect();
        let rss = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "write-feed",
            on: draft.on.as_deref(),
            reads: &serde_json::Map::new(),
            name: "posts_feed",
            arguments: &rss_args,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
        })
        .expect("arc accepts rss write-feed request");
        assert!(rss.model.contains("<rss version=\"2.0\">"));
    }
}
