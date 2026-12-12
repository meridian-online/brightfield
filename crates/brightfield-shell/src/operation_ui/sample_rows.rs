//! `sample-rows` in the window: take a repeatable random or stratified sample
//! of rows, or label every row into train, validation, and test splits, asked
//! in the inspector's Operation section.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, free_column_name, note, scroll_form, stepped_int_field,
    text_field, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Default sample row count.
const DEFAULT_COUNT: &str = "10";

/// Default sample percentage in percent mode.
const DEFAULT_PERCENT: &str = "10";

/// Default training share percentage in train/test split mode.
const DEFAULT_TRAIN_PERCENT: &str = "80";

/// Default repeatability seed.
const DEFAULT_SEED: &str = "42";

/// Sampling modes offered by the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleMode {
    Rows,
    Percent,
    Split,
}

impl SampleMode {
    const OPTIONS: [(&'static str, &'static str); 3] = [
        ("rows", "rows"),
        ("percent", "percent"),
        ("split", "train / test"),
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Rows => "rows",
            Self::Percent => "percent",
            Self::Split => "split",
        }
    }

    fn from_draft(draft: &Draft) -> Self {
        match draft.form_mode {
            Some("rows") => return Self::Rows,
            Some("percent") => return Self::Percent,
            Some("split") => return Self::Split,
            _ => {}
        }
        let non_empty = |key: &str| draft.value(key).is_some_and(|v| !v.trim().is_empty());
        if non_empty("split_column") {
            Self::Split
        } else if non_empty("percent") && !non_empty("count") {
            Self::Percent
        } else {
            Self::Rows
        }
    }
}

/// `USING SAMPLE` methods allowed in rows mode (`bernoulli` is refused with `count`).
const ROW_METHODS: [(&str, &str); 2] = [("reservoir", "reservoir"), ("system", "system")];

/// `USING SAMPLE` methods allowed in percent mode.
const PERCENT_METHODS: [(&str, &str); 3] = [
    ("bernoulli", "bernoulli"),
    ("reservoir", "reservoir"),
    ("system", "system"),
];

/// Parse a comma-separated list of SQL partition items into trimmed names
/// (stripping surrounding double quotes for column matching).
fn parse_stratify_items(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
                .map_or_else(|| s.to_string(), |inner| inner.replace("\"\"", "\""))
        })
        .collect()
}

/// Toggle `column` inside `stratify_by`, spelling each selected column for SQL.
fn toggle_stratify(current: &str, column: &str, b: &Begin<'_>) -> String {
    let mut items: Vec<String> = current
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let unquoted = |s: &str| {
        s.strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .map_or_else(|| s.to_string(), |inner| inner.replace("\"\"", "\""))
    };
    if let Some(pos) = items
        .iter()
        .position(|item| unquoted(item).eq_ignore_ascii_case(column))
    {
        items.remove(pos);
    } else {
        items.push((b.quote)(column));
    }
    items.join(", ")
}

fn switch_mode(draft: &mut Draft, to: &str, b: &Begin<'_>) {
    let prev_mode = SampleMode::from_draft(draft);
    match to {
        "rows" => {
            draft.form_mode = Some("rows");
            if draft.value("count").is_none_or(|v| v.trim().is_empty()) {
                draft.set("count", DEFAULT_COUNT.to_string());
            }
            draft.set("percent", String::new());
            draft.set("split_column", String::new());
            draft.set("validation_percent", String::new());
            if draft.value("method") == Some("bernoulli") {
                draft.set("method", String::new());
            }
        }
        "percent" => {
            draft.form_mode = Some("percent");
            if draft.value("percent").is_none_or(|v| v.trim().is_empty())
                || (prev_mode == SampleMode::Split
                    && draft.value("percent") == Some(DEFAULT_TRAIN_PERCENT))
            {
                draft.set("percent", DEFAULT_PERCENT.to_string());
            }
            draft.set("count", String::new());
            draft.set("split_column", String::new());
            draft.set("validation_percent", String::new());
        }
        "split" => {
            draft.form_mode = Some("split");
            if draft
                .value("split_column")
                .is_none_or(|v| v.trim().is_empty())
            {
                draft.set("split_column", free_column_name("split", b.columns));
            }
            if draft.value("percent").is_none_or(|v| v.trim().is_empty())
                || draft.value("percent") == Some(DEFAULT_PERCENT)
            {
                draft.set("percent", DEFAULT_TRAIN_PERCENT.to_string());
            }
            draft.set("count", String::new());
            draft.set("method", String::new());
        }
        _ => {}
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("sample-rows")))?;
    let mut draft = Draft::empty("sample-rows");
    draft.on = Some(table.to_string());
    draft.form_mode = Some("rows");
    draft.set("count", DEFAULT_COUNT.to_string());
    draft.set("seed", DEFAULT_SEED.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;

    scroll_form(ui, "sample-rows-form", |ui| {
        let mode = SampleMode::from_draft(draft);

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "MODE");
        if let Some(chosen) = choice_row(ui, &SampleMode::OPTIONS, mode.as_str()) {
            switch_mode(draft, chosen, cx.begin);
            changed = true;
        }

        let mode = SampleMode::from_draft(draft);
        ui.add_space(spacing::SPACE_3);
        match mode {
            SampleMode::Rows => {
                caption(ui, cx, "SAMPLE SIZE");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "count",
                        id: "sample-rows-count",
                        prefix: "Keep",
                        suffix: "rows",
                        hint: DEFAULT_COUNT,
                        bounds: (0, i64::MAX),
                    },
                ) {
                    draft.set("count", next);
                    changed = true;
                }
            }
            SampleMode::Percent => {
                caption(ui, cx, "PERCENTAGE (0 TO 100)");
                if let Some(text) =
                    text_field(ui, draft, "percent", "sample-rows-percent", DEFAULT_PERCENT)
                {
                    draft.set("percent", text);
                    changed = true;
                }
            }
            SampleMode::Split => {
                caption(ui, cx, "SPLIT COLUMN");
                if let Some(text) =
                    text_field(ui, draft, "split_column", "sample-rows-split-col", "split")
                {
                    draft.set("split_column", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "TRAIN SHARE (%)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "percent",
                    "sample-rows-train-percent",
                    DEFAULT_TRAIN_PERCENT,
                ) {
                    draft.set("percent", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "VALIDATION SHARE (%, OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "validation_percent",
                    "sample-rows-val-percent",
                    "leave blank for train / test",
                ) {
                    draft.set("validation_percent", text);
                    changed = true;
                }
            }
        }

        let has_stratify = draft
            .value("stratify_by")
            .is_some_and(|v| !v.trim().is_empty());
        if mode != SampleMode::Split && !has_stratify {
            ui.add_space(spacing::SPACE_3);
            caption(ui, cx, "METHOD");
            let (options, default_method): (&[(&str, &str)], &str) = match mode {
                SampleMode::Rows => (&ROW_METHODS, "reservoir"),
                SampleMode::Percent => (&PERCENT_METHODS, "bernoulli"),
                SampleMode::Split => unreachable!(),
            };
            let current = draft
                .value("method")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(default_method);
            if let Some(chosen) = choice_row(ui, options, current) {
                let value = if chosen == default_method {
                    String::new()
                } else {
                    chosen.to_string()
                };
                draft.set("method", value);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "SEED (REPEATABLE)");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "seed",
                id: "sample-rows-seed",
                prefix: "Seed",
                suffix: "",
                hint: "random",
                bounds: (0, i64::MAX),
            },
        ) {
            draft.set("seed", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "STRATIFY BY (OPTIONAL)");
        if !cx.begin.columns.is_empty() {
            let selected = parse_stratify_items(draft.value("stratify_by").unwrap_or_default());
            if let Some(clicked) = column_checklist(
                ui,
                cx,
                "sample-rows-stratify-list",
                cx.begin.columns,
                &selected,
            ) {
                let next = toggle_stratify(
                    draft.value("stratify_by").unwrap_or_default(),
                    &clicked,
                    cx.begin,
                );
                if !next.trim().is_empty() {
                    draft.set("method", String::new());
                }
                draft.set("stratify_by", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_1);
        }
        if let Some(text) = text_field(
            ui,
            draft,
            "stratify_by",
            "sample-rows-stratify",
            "region, product",
        ) {
            if !text.trim().is_empty() {
                draft.set("method", String::new());
            }
            draft.set("stratify_by", text);
            changed = true;
        }
        if mode == SampleMode::Split {
            ui.add_space(spacing::SPACE_1);
            note(
                ui,
                cx,
                "Keeps every row and labels it 'train', 'validation', or 'test'.",
            );
        }
    });

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "sample-rows",
    verb: "sample-rows",
    stage: Stage::Shape,
    icon: "percentage",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "sampled",
        from: By::Nothing,
        with_by: false,
    },
};

/// `sample-rows`'s slot.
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
            long_name: "sample-rows".to_string(),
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
    fn sample_rows_mode_switches_clear_incompatible_parameters() {
        let cols = vec!["city".to_string(), "split".to_string()];
        let desc = empty_desc();
        let transforms = FinetypeTransforms::vendored();
        let quote = |name: &str| name.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("draft");
        assert_eq!(draft.value("count"), Some("10"));
        assert_eq!(draft.value("seed"), Some("42"));
        assert_eq!(SampleMode::from_draft(&draft), SampleMode::Rows);

        switch_mode(&mut draft, "percent", &b);
        assert_eq!(SampleMode::from_draft(&draft), SampleMode::Percent);
        assert_eq!(draft.value("percent"), Some("10"));
        assert_eq!(draft.value("count"), Some(""));

        draft.set("method", "bernoulli".to_string());
        switch_mode(&mut draft, "rows", &b);
        assert_eq!(draft.value("method"), Some(""));
        assert_eq!(draft.value("count"), Some("10"));

        switch_mode(&mut draft, "split", &b);
        assert_eq!(SampleMode::from_draft(&draft), SampleMode::Split);
        assert_eq!(draft.value("split_column"), Some("split_2"));
        assert_eq!(draft.value("percent"), Some("80"));
        assert_eq!(draft.value("count"), Some(""));
        assert_eq!(draft.value("method"), Some(""));

        // Clearing split_column or percent mid-edit keeps the selected mode
        // so the field stays visible while the analyst types a replacement.
        draft.set("split_column", String::new());
        assert_eq!(SampleMode::from_draft(&draft), SampleMode::Split);

        // Switching from split back to percent resets the default train share (80)
        // to the percent default (10), while clearing percent mid-edit keeps Percent mode.
        switch_mode(&mut draft, "percent", &b);
        assert_eq!(draft.value("percent"), Some("10"));
        draft.set("percent", String::new());
        assert_eq!(SampleMode::from_draft(&draft), SampleMode::Percent);
        assert!(
            draft.request().args.iter().all(|(k, _)| k != "form_mode"),
            "form_mode must not be sent to arc"
        );
    }
}
