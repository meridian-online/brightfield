//! `write-columnar` in the window: write a table to an Avro or ORC file, or to
//! a new Apache Iceberg or Delta Lake table folder.
//!
//! It starts from the command palette, the Publish ribbon tab, or the Data menu
//! via the shared Destination modal (`Start::DestinationModal`), defaults to
//! `avro` so the required `format` parameter is valid immediately, previews the
//! rows to be written without creating files or folders, keeps on Enter
//! (`<table>_columnar_<format>`), saves through `arc`, and edits saved steps in
//! place via `Edit step`.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, note, parse_column_list, scroll_form,
    toggle_in_pick_order,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{default_destination, draft_field, DestinationOptions};

const FORMATS: [(&str, &str); 4] = [
    ("avro", "Avro"),
    ("orc", "ORC"),
    ("iceberg", "Iceberg"),
    ("delta", "Delta"),
];

fn active_format(draft: &Draft) -> &'static str {
    match draft.value("format").map(str::trim) {
        Some("orc") => "orc",
        Some("iceberg") => "iceberg",
        Some("delta") => "delta",
        _ => "avro",
    }
}

/// Destination mode and picker capabilities for `format`.
#[must_use]
fn destination_options(format: &str) -> (bool, DestinationOptions) {
    match format {
        "orc" => (
            false,
            DestinationOptions {
                default_ext: "orc",
                allow_directory: false,
                allow_remote: false,
                inside_only: false,
            },
        ),
        "iceberg" | "delta" => (
            true,
            DestinationOptions {
                default_ext: "",
                allow_directory: true,
                allow_remote: false,
                inside_only: false,
            },
        ),
        _ => (
            false,
            DestinationOptions {
                default_ext: "avro",
                allow_directory: false,
                allow_remote: true,
                inside_only: false,
            },
        ),
    }
}

fn default_path_for(table: &str, format: &str) -> String {
    let slug = crate::generated::slug(table);
    let (directory, options) = destination_options(format);
    default_destination(&slug, options.default_ext, directory)
}

fn is_auto_default_path(path: &str, table: &str) -> bool {
    let trimmed = path.trim();
    ["avro", "orc", "iceberg", "delta"]
        .iter()
        .any(|fmt| trimmed == default_path_for(table, fmt))
}

fn format_note(format: &str) -> &'static str {
    match format {
        "orc" => {
            "Uses the orc DuckDB extension. Local files only; DuckDB writes ORC columns as \
             column_0, column_1, ... instead of table column names."
        }
        "iceberg" => {
            "Uses the iceberg DuckDB extension. Writes a local Apache Iceberg table folder, \
             replaced on later runs."
        }
        "delta" => {
            "Uses the delta DuckDB extension. Writes a local Delta Lake table folder, replaced on \
             later runs."
        }
        _ => {
            "Uses the avro DuckDB extension. Supports local files and remote URLs; column names \
             must use letters, digits, and underscores."
        }
    }
}

/// Switch `format`, clearing `partition_by` off `delta` and updating `path`
/// only when it still holds one of the auto-generated default destinations
/// (`set_format_clears_partition_by_off_delta_and_updates_auto_default_paths_only`).
fn set_format(draft: &mut Draft, table: Option<&str>, next: &'static str) {
    draft.set("format", next.to_string());
    if next != "delta" {
        draft.set("partition_by", String::new());
    }
    if let Some(table) = table {
        let current_path = draft.value("path").unwrap_or_default().to_string();
        if is_auto_default_path(&current_path, table) {
            draft.set("path", default_path_for(table, next));
        }
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let Some(table) = b.table else {
        return Err("Write a columnar file or lake table needs a table.".to_string());
    };
    let mut draft = Draft::empty("write-columnar");
    draft.on = Some(table.to_string());
    draft.set("format", "avro".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut browse = None;
    let mut changed = false;
    scroll_form(ui, "write-columnar-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FORMAT");
        let format = active_format(draft);
        if let Some(chosen) = choice_row(ui, &FORMATS, format) {
            let table = draft
                .on
                .clone()
                .or_else(|| cx.begin.table.map(str::to_string));
            set_format(draft, table.as_deref(), chosen);
            changed = true;
        }
        let format = active_format(draft);
        note(ui, cx, format_note(format));

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DESTINATION");
        let (directory, options) = destination_options(format);
        match draft_field(ui, draft, "path", directory, options, cx.protocol_dir) {
            FormEvent::BrowseDestination(key, ask) => browse = Some((key, ask)),
            FormEvent::Changed => changed = true,
            _ => {}
        }

        if format == "delta" && !cx.begin.columns.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "PARTITION BY (OPTIONAL)");
            let selected = parse_column_list(draft.value("partition_by").unwrap_or_default());
            if let Some(clicked) = column_checklist(
                ui,
                cx,
                "write-columnar-partition-by",
                cx.begin.columns,
                &selected,
            ) {
                let next =
                    toggle_in_pick_order(draft.value("partition_by").unwrap_or_default(), &clicked);
                draft.set("partition_by", next);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "For Parquet files, use Write a file (.parquet) or Export to Parquet.",
        );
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
    long_name: "write-columnar",
    verb: "write-columnar",
    stage: Stage::Publish,
    icon: "table",
    starts: &[Start::DestinationModal {
        default_ext: "avro",
        allow_directory: true,
        allow_remote: true,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "columnar",
        from: By::Name("format"),
        with_by: false,
    },
};

/// `write-columnar`'s slot.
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
            long_name: "write-columnar".to_string(),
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
    fn begin_requires_table_and_defaults_to_avro() {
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
        assert!(
            err.starts_with("Write a columnar file or lake table"),
            "{err}"
        );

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
        assert_eq!(draft.value("format"), Some("avro"));
    }

    #[test]
    fn set_format_clears_partition_by_off_delta_and_updates_auto_default_paths_only() {
        let mut draft = Draft::empty("write-columnar");
        draft.on = Some("orders".to_string());
        draft.set("format", "avro".to_string());
        draft.set("path", "exports/orders.avro".to_string());

        set_format(&mut draft, Some("orders"), "orc");
        assert_eq!(draft.value("format"), Some("orc"));
        assert_eq!(draft.value("path"), Some("exports/orders.orc"));

        set_format(&mut draft, Some("orders"), "delta");
        assert_eq!(draft.value("path"), Some("exports/orders/"));
        draft.set("partition_by", "region".to_string());

        // Switching away from delta clears partition_by and updates the default path.
        set_format(&mut draft, Some("orders"), "iceberg");
        assert_eq!(draft.value("partition_by"), Some(""));
        assert_eq!(draft.value("path"), Some("exports/orders/"));

        set_format(&mut draft, Some("orders"), "avro");
        assert_eq!(draft.value("path"), Some("exports/orders.avro"));

        // A custom path typed by the analyst is preserved across format switches.
        draft.set("path", "custom/my_output".to_string());
        set_format(&mut draft, Some("orders"), "delta");
        assert_eq!(draft.value("path"), Some("custom/my_output"));
    }

    #[test]
    fn destination_options_match_format_rules() {
        let (dir, opts) = destination_options("avro");
        assert!(!dir && !opts.allow_directory && opts.allow_remote && opts.default_ext == "avro");

        let (dir, opts) = destination_options("orc");
        assert!(!dir && !opts.allow_directory && !opts.allow_remote && opts.default_ext == "orc");

        for fmt in ["iceberg", "delta"] {
            let (dir, opts) = destination_options(fmt);
            assert!(
                dir && opts.allow_directory && !opts.allow_remote && opts.default_ext.is_empty(),
                "{fmt}"
            );
        }
    }
}
