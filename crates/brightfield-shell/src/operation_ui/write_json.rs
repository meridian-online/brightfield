//! `write-json` in the window: write a table to a JSON file, as one JSON array
//! of objects or as one object per line (JSON Lines / NDJSON).
//!
//! It starts from the command palette, the Publish ribbon tab, or the Data menu
//! via the shared Destination modal (`Start::DestinationModal`), previews the
//! rows to be written on the locked preview connection without writing to disk,
//! keeps on Enter (`<table>_json`), saves through `arc`, and edits saved steps
//! in place via `Edit step`.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, note, parse_column_list, scroll_form, text_field,
    toggle_in_pick_order,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

const LAYOUTS: [(&str, &str); 3] = [
    ("", "auto (by name)"),
    ("array", "JSON array"),
    ("lines", "JSON Lines (NDJSON)"),
];

const COMPRESSIONS: [(&str, &str); 4] = [
    ("", "auto"),
    ("none", "none"),
    ("gzip", "gzip"),
    ("zstd", "zstd"),
];

/// Destination mode and picker capabilities for `draft` as it stands.
#[must_use]
fn destination_options(draft: &Draft) -> (bool, DestinationOptions) {
    let partitioned =
        !parse_column_list(draft.value("partition_by").unwrap_or_default()).is_empty();
    let default_ext = if draft.value("layout").map(str::trim) == Some("lines") {
        "ndjson"
    } else {
        "json"
    };
    (
        partitioned,
        DestinationOptions {
            default_ext,
            allow_directory: true,
            allow_remote: !partitioned,
            inside_only: false,
        },
    )
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let Some(table) = b.table else {
        return Err("Write a JSON file needs a table.".to_string());
    };
    let mut draft = Draft::empty("write-json");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut browse = None;
    let mut changed = false;
    scroll_form(ui, "write-json-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DESTINATION");
        let (directory, options) = destination_options(draft);
        match draft_field(ui, draft, "path", directory, options, cx.protocol_dir) {
            FormEvent::BrowseDestination(key, ask) => browse = Some((key, ask)),
            FormEvent::Changed => changed = true,
            _ => {}
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LAYOUT");
        let layout = draft.value("layout").map(str::trim).unwrap_or_default();
        if let Some(choice) = choice_row(ui, &LAYOUTS, layout) {
            draft.set("layout", choice.to_string());
            changed = true;
        }
        note(
            ui,
            cx,
            "Omit to write JSON Lines for .ndjson/.jsonl endings and a JSON array otherwise.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COMPRESSION");
        let compression = draft
            .value("compression")
            .map(str::trim)
            .unwrap_or_default();
        if let Some(choice) = choice_row(ui, &COMPRESSIONS, compression) {
            draft.set("compression", choice.to_string());
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DATE AND TIMESTAMP FORMATS (OPTIONAL)");
        if let Some(next) = text_field(
            ui,
            draft,
            "date_format",
            "write-json-date-format",
            "date strftime (e.g. %d/%m/%Y)",
        ) {
            draft.set("date_format", next);
            changed = true;
        }
        if let Some(next) = text_field(
            ui,
            draft,
            "timestamp_format",
            "write-json-timestamp-format",
            "timestamp strftime (e.g. %Y-%m-%dT%H:%M:%S)",
        ) {
            draft.set("timestamp_format", next);
            changed = true;
        }

        if !cx.begin.columns.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "PARTITION BY (OPTIONAL)");
            let selected = parse_column_list(draft.value("partition_by").unwrap_or_default());
            if let Some(clicked) = column_checklist(
                ui,
                cx,
                "write-json-partition-by",
                cx.begin.columns,
                &selected,
            ) {
                let next =
                    toggle_in_pick_order(draft.value("partition_by").unwrap_or_default(), &clicked);
                draft.set("partition_by", next);
                changed = true;
            }
            note(
                ui,
                cx,
                "Partitioned exports write a local folder of column=value subfolders.",
            );
        }
    });
    if let Some((key, ask)) = browse {
        FormEvent::BrowseDestination(key, ask)
    } else if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "write-json",
    verb: "write-json",
    stage: Stage::Publish,
    icon: "code",
    starts: &[Start::DestinationModal {
        default_ext: "json",
        allow_directory: true,
        allow_remote: true,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "json",
        from: By::Nothing,
        with_by: false,
    },
};

/// `write-json`'s slot.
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
            long_name: "write-json".to_string(),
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
    fn begin_requires_table_and_sets_on() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let err = begin(&Begin {
            start: UI.starts[0],
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect_err("requires a table");
        assert!(err.starts_with("Write a JSON file"), "{err}");

        let draft = begin(&Begin {
            start: UI.starts[0],
            table: Some("orders"),
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.on.as_deref(), Some("orders"));
    }

    #[test]
    fn destination_options_track_layout_and_partitioning() {
        let mut draft = Draft::empty("write-json");
        let (dir, opts) = destination_options(&draft);
        assert!(!dir);
        assert_eq!(opts.default_ext, "json");
        assert!(opts.allow_remote);

        draft.set("layout", "lines".to_string());
        let (dir, opts) = destination_options(&draft);
        assert!(!dir);
        assert_eq!(opts.default_ext, "ndjson");
        assert!(opts.allow_remote);

        draft.set("partition_by", "region".to_string());
        let (dir, opts) = destination_options(&draft);
        assert!(dir);
        assert!(!opts.allow_remote);
    }
}
