//! `number-rows` in the window: add a row number, rank, dense rank, ntile
//! bucket, percent rank, or cumulative distribution column, asked in the
//! inspector's Operation section.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, free_column_name, note, scroll_form, stepped_int_field, text_field,
    SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Numbering and ranking kinds offered by arc's `number-rows`, in arc's order.
const KINDS: [(&str, &str); 6] = [
    ("row_number", "row number"),
    ("rank", "rank"),
    ("dense_rank", "dense rank"),
    ("ntile", "ntile"),
    ("percent_rank", "percent rank"),
    ("cume_dist", "cume dist"),
];

/// Default bucket count for `ntile`.
const DEFAULT_BUCKETS: &str = "4";

/// Default new column name stem for `kind`.
fn default_column_stem(kind: &str) -> &'static str {
    match kind {
        "rank" => "rank",
        "dense_rank" => "dense_rank",
        "ntile" => "bucket",
        "percent_rank" => "percent_rank",
        "cume_dist" => "cume_dist",
        _ => "row_number",
    }
}

/// Active kind of `draft`, defaulting to `"row_number"`.
fn kind_of(draft: &Draft) -> &str {
    draft
        .value("kind")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("row_number")
}

/// Switch `draft` to `to`, clearing parameters refused for other kinds and
/// keeping `order_by`, `buckets`, and auto-named `column` valid for live
/// preview.
fn switch_kind(draft: &mut Draft, to: &str, b: &Begin<'_>) {
    let previous = kind_of(draft).to_string();
    let prev_auto = free_column_name(default_column_stem(&previous), b.columns);
    let current_col = draft.value("column").unwrap_or_default().trim();
    if current_col.is_empty() || current_col.eq_ignore_ascii_case(&prev_auto) {
        draft.set(
            "column",
            free_column_name(default_column_stem(to), b.columns),
        );
    }

    let stored_kind = if to == "row_number" {
        String::new()
    } else {
        to.to_string()
    };
    draft.set("kind", stored_kind);

    if to != "row_number" {
        draft.set("start", String::new());
        if draft.value("order_by").is_none_or(|v| v.trim().is_empty()) {
            if let Some(col) = b.column.or_else(|| b.columns.first().map(String::as_str)) {
                draft.set("order_by", (b.quote)(col));
            }
        }
    }
    if to == "ntile" {
        if draft.value("buckets").is_none_or(|v| v.trim().is_empty()) {
            draft.set("buckets", DEFAULT_BUCKETS.to_string());
        }
    } else {
        draft.set("buckets", String::new());
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("number-rows")))?;
    let mut draft = Draft::empty("number-rows");
    draft.on = Some(table.to_string());
    draft.set("column", free_column_name("row_number", b.columns));
    if let Some(col) = b.column.or_else(|| b.columns.first().map(String::as_str)) {
        draft.set("order_by", (b.quote)(col));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;

    scroll_form(ui, "number-rows-form", |ui| {
        let kind = kind_of(draft).to_string();

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "KIND");
        if let Some(chosen) = choice_row(ui, &KINDS, &kind) {
            switch_kind(draft, chosen, cx.begin);
            changed = true;
        }

        let kind = kind_of(draft).to_string();
        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "NEW COLUMN");
        if let Some(text) = text_field(
            ui,
            draft,
            "column",
            "number-rows-column",
            default_column_stem(&kind),
        ) {
            draft.set("column", text);
            changed = true;
        }

        if kind == "row_number" {
            ui.add_space(spacing::SPACE_3);
            caption(ui, cx, "STARTING NUMBER (OPTIONAL)");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "start",
                    id: "number-rows-start",
                    prefix: "Start at",
                    suffix: "",
                    hint: "1",
                    bounds: (i64::MIN, i64::MAX),
                },
            ) {
                draft.set("start", next);
                changed = true;
            }
        } else if kind == "ntile" {
            ui.add_space(spacing::SPACE_3);
            caption(ui, cx, "BUCKETS");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "buckets",
                    id: "number-rows-buckets",
                    prefix: "Split into",
                    suffix: "buckets",
                    hint: DEFAULT_BUCKETS,
                    bounds: (1, i64::MAX),
                },
            ) {
                draft.set("buckets", next);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_3);
        let order_label = if kind == "row_number" {
            "ORDERED BY (OPTIONAL)"
        } else {
            "ORDERED BY"
        };
        caption(ui, cx, order_label);
        if let Some(text) = text_field(
            ui,
            draft,
            "order_by",
            "number-rows-order-by",
            "house_age desc",
        ) {
            draft.set("order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "WITHIN EACH GROUP (PARTITION BY, OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "partition_by",
            "number-rows-partition-by",
            "region, product",
        ) {
            draft.set("partition_by", text);
            changed = true;
        }

        if kind != "row_number" && draft.value("order_by").is_none_or(|v| v.trim().is_empty()) {
            ui.add_space(spacing::SPACE_1);
            note(ui, cx, "Enter an ORDER BY expression for ranking.");
        }
    });

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "number-rows",
    verb: "number-rows",
    stage: Stage::Shape,
    icon: "hash",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "numbered",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `number-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;
    use brightfield_protocol::silver::FinetypeTransforms;

    fn empty_desc() -> OperationDescription {
        OperationDescription {
            long_name: "number-rows".to_string(),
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
    fn switching_kind_clears_incompatible_args_and_updates_default_column() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let desc = empty_desc();
        let transforms = FinetypeTransforms::vendored();
        let quote = |name: &str| name.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("draft");
        assert_eq!(draft.value("column"), Some("row_number"));
        assert_eq!(draft.value("order_by"), Some("house_age"));

        draft.set("start", "0".to_string());
        switch_kind(&mut draft, "ntile", &b);
        assert_eq!(draft.value("kind"), Some("ntile"));
        assert_eq!(draft.value("start"), Some(""));
        assert_eq!(draft.value("buckets"), Some("4"));
        assert_eq!(draft.value("column"), Some("bucket"));

        // A user-chosen column name is preserved across kind switches.
        draft.set("column", "my_rank".to_string());
        switch_kind(&mut draft, "dense_rank", &b);
        assert_eq!(draft.value("column"), Some("my_rank"));
        assert_eq!(draft.value("buckets"), Some(""));
        assert_eq!(draft.value("kind"), Some("dense_rank"));
    }
}
