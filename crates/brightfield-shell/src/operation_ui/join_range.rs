//! `join-range` in the window: join two tables by nearest ordered key
//! (`asof`), value in range (`between`), or overlapping intervals (`overlap`),
//! shaped in a form in the inspector's Operation section.
//!
//! It starts from `r` on a cell, from "Join on a range or nearest time" on a
//! column header's menu, or from the palette, and each opens the spine's pick
//! first. Once a table is taken, `begin` opens in `asof` mode on a shared or
//! cursor column so previews evaluate at once, and switching modes clears
//! mode-forbidden parameters. Enter keeps the step
//! (`<table>_range_joined_<other>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, list_contains, parse_column_list,
    scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's field for the optional `asof` tolerance expression.
pub const TOLERANCE_FIELD: &str = "join-range-tolerance";

/// The id of the form's field for the prefix on `other`'s columns.
pub const PREFIX_FIELD: &str = "join-range-prefix";

/// The id of the fallback text field for `other_on` when correcting.
pub const OTHER_ON_FIELD: &str = "join-range-other-on";

/// The id of the fallback text field for `range_start` when correcting.
pub const RANGE_START_FIELD: &str = "join-range-range-start";

/// The id of the fallback text field for `range_end` when correcting.
pub const RANGE_END_FIELD: &str = "join-range-range-end";

const MODES: [(&str, &str); 3] = [
    ("asof", "as-of (nearest)"),
    ("between", "value in range"),
    ("overlap", "overlapping intervals"),
];

const KINDS: [(&str, &str); 2] = [("left", "left"), ("inner", "inner")];

const DIRECTIONS: [(&str, &str); 5] = [
    ("backward", "backward (<=)"),
    ("strictly_backward", "strictly backward (<)"),
    ("forward", "forward (>=)"),
    ("strictly_forward", "strictly forward (>)"),
    ("nearest", "nearest"),
];

const BOUNDS: [(&str, &str); 2] = [
    ("inclusive", "inclusive [a, b]"),
    ("half_open", "half-open [a, b)"),
];

fn other_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "other")
        .map_or("", |(_, table)| table.as_str())
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("asof")
}

fn kind_of(draft: &Draft) -> &str {
    draft
        .value("kind")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("left")
}

fn direction_of(draft: &Draft) -> &str {
    draft
        .value("direction")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("backward")
}

fn bounds_of(draft: &Draft) -> &str {
    draft
        .value("bounds")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("inclusive")
}

fn shared_columns(mine: &[String], theirs: &[String]) -> Vec<String> {
    mine.iter()
        .filter(|col| list_contains(theirs, col))
        .cloned()
        .collect()
}

fn non_empty(draft: &Draft, key: &str) -> bool {
    draft.value(key).is_some_and(|v| !v.trim().is_empty())
}

/// Switch `draft` to `mode`, clearing mode-forbidden arguments and seeding
/// required columns when available so previews stay live.
fn switch_mode(draft: &mut Draft, mode: &str, left_cols: &[String], right_cols: &[String]) {
    if mode == "asof" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    match mode {
        "asof" => {
            draft.set("end_column", String::new());
            draft.set("range_start", String::new());
            draft.set("range_end", String::new());
            draft.set("bounds", String::new());
            let on = draft.value("on").unwrap_or_default().to_string();
            if !non_empty(draft, "other_on")
                && !right_cols.is_empty()
                && !list_contains(right_cols, &on)
            {
                draft.set("other_on", right_cols[0].clone());
            }
        }
        "between" => {
            draft.set("direction", String::new());
            draft.set("other_on", String::new());
            draft.set("tolerance", String::new());
            draft.set("end_column", String::new());
            if !non_empty(draft, "range_start") {
                if let Some(first) = right_cols.first() {
                    draft.set("range_start", first.clone());
                }
            }
            if !non_empty(draft, "range_end") {
                if let Some(second) = right_cols.get(1).or_else(|| right_cols.first()) {
                    draft.set("range_end", second.clone());
                }
            }
        }
        "overlap" => {
            draft.set("direction", String::new());
            draft.set("other_on", String::new());
            draft.set("tolerance", String::new());
            if !non_empty(draft, "end_column") {
                let on = draft.value("on").unwrap_or_default().to_string();
                let picked = left_cols
                    .iter()
                    .find(|c| !c.eq_ignore_ascii_case(&on))
                    .or_else(|| left_cols.first());
                if let Some(col) = picked {
                    draft.set("end_column", col.clone());
                }
            }
            if !non_empty(draft, "range_start") {
                if let Some(first) = right_cols.first() {
                    draft.set("range_start", first.clone());
                }
            }
            if !non_empty(draft, "range_end") {
                if let Some(second) = right_cols.get(1).or_else(|| right_cols.first()) {
                    draft.set("range_end", second.clone());
                }
            }
        }
        _ => {}
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("join-range")))?;
    let (other, theirs) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("join-range")
        )
    })?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("join-range")
        ));
    }
    let on = b
        .column
        .filter(|col| list_contains(theirs, col))
        .or_else(|| {
            b.columns
                .iter()
                .map(String::as_str)
                .find(|col| list_contains(theirs, col))
        })
        .or(b.column)
        .unwrap_or(&b.columns[0])
        .to_string();
    let mut draft = Draft::empty("join-range");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    draft.set("on", on.clone());
    if !theirs.is_empty() && !list_contains(theirs, &on) {
        draft.set("other_on", theirs[0].clone());
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let other = other_of(draft).to_string();
    let right_cols: Vec<String> = cx
        .begin
        .taken
        .first()
        .map(|(_, cols)| cols.clone())
        .unwrap_or_default();
    let shared = shared_columns(cx.begin.columns, &right_cols);

    scroll_form(ui, "join-range-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            switch_mode(draft, chosen, cx.begin.columns, &right_cols);
            changed = true;
        }
        let mode = mode_of(draft).to_string();

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "JOIN KIND");
        let kind = kind_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &KINDS, &kind) {
            if chosen == "left" {
                draft.set("kind", String::new());
            } else {
                draft.set("kind", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        let on_label = if mode == "overlap" {
            "LEFT INTERVAL START"
        } else {
            "LEFT ORDERED KEY"
        };
        caption(ui, cx, on_label);
        if let Some(Some(picked)) = column_single_select(
            ui,
            cx,
            "join-range-on",
            cx.begin.columns,
            draft.value("on"),
            None,
        ) {
            draft.set("on", picked);
            changed = true;
        }

        if mode == "overlap" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "LEFT INTERVAL END");
            if let Some(Some(picked)) = column_single_select(
                ui,
                cx,
                "join-range-end-column",
                cx.begin.columns,
                draft.value("end_column"),
                None,
            ) {
                draft.set("end_column", picked);
                changed = true;
            }
        }

        if mode == "asof" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, &format!("RIGHT KEY ({other})"));
            if right_cols.is_empty() {
                if let Some(text) =
                    text_field(ui, draft, "other_on", OTHER_ON_FIELD, "same as left key")
                {
                    draft.set("other_on", text);
                    changed = true;
                }
            } else if let Some(picked) = column_single_select(
                ui,
                cx,
                "join-range-other-on",
                &right_cols,
                draft.value("other_on"),
                Some("same as left key"),
            ) {
                draft.set("other_on", picked.unwrap_or_default());
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "DIRECTION");
            let dir = direction_of(draft).to_string();
            if let Some(chosen) = choice_row(ui, &DIRECTIONS, &dir) {
                if chosen == "backward" {
                    draft.set("direction", String::new());
                } else {
                    draft.set("direction", chosen.to_string());
                }
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TOLERANCE (OPTIONAL)");
            if let Some(text) = text_field(
                ui,
                draft,
                "tolerance",
                TOLERANCE_FIELD,
                "INTERVAL '1 day' or 7",
            ) {
                draft.set("tolerance", text);
                changed = true;
            }
        } else {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, &format!("RIGHT RANGE START ({other})"));
            if right_cols.is_empty() {
                if let Some(text) =
                    text_field(ui, draft, "range_start", RANGE_START_FIELD, "start column")
                {
                    draft.set("range_start", text);
                    changed = true;
                }
            } else if let Some(Some(picked)) = column_single_select(
                ui,
                cx,
                "join-range-range-start",
                &right_cols,
                draft.value("range_start"),
                None,
            ) {
                draft.set("range_start", picked);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, &format!("RIGHT RANGE END ({other})"));
            if right_cols.is_empty() {
                if let Some(text) =
                    text_field(ui, draft, "range_end", RANGE_END_FIELD, "end column")
                {
                    draft.set("range_end", text);
                    changed = true;
                }
            } else if let Some(Some(picked)) = column_single_select(
                ui,
                cx,
                "join-range-range-end",
                &right_cols,
                draft.value("range_end"),
                None,
            ) {
                draft.set("range_end", picked);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "BOUNDS");
            let bounds = bounds_of(draft).to_string();
            if let Some(chosen) = choice_row(ui, &BOUNDS, &bounds) {
                if chosen == "inclusive" {
                    draft.set("bounds", String::new());
                } else {
                    draft.set("bounds", chosen.to_string());
                }
                changed = true;
            }
        }

        if !shared.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "EXACT MATCH BY (OPTIONAL)");
            let selected = parse_column_list(draft.value("by").unwrap_or_default());
            if let Some(col) = column_checklist(ui, cx, "join-range-by", &shared, &selected) {
                let before = draft.value("by").unwrap_or_default().to_string();
                draft.set("by", toggle_in_pick_order(&before, &col));
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ITS COLUMNS START WITH");
        let hint = format!("{other}_");
        if let Some(text) = text_field(ui, draft, "prefix", PREFIX_FIELD, &hint) {
            draft.set("prefix", text);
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
    long_name: "join-range",
    verb: "join-range",
    stage: Stage::Model,
    icon: "arrows-join",
    starts: &[
        Start::Spine { role: "other" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "range_joined",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `join-range`'s slot.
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
            long_name: "join-range".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn begin_sets_on_and_seeds_other_on_only_when_unshared() {
        let mine = cols(&["ts", "ts_end", "val"]);
        let theirs = cols(&["ts", "lo", "hi"]);
        let taken = vec![("bands".to_string(), theirs)];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Spine { role: "other" },
            table: Some("events"),
            column: Some("ts"),
            columns: &mine,
            facts: &[],
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("on"), Some("ts"));
        assert_eq!(draft.value("other_on"), None);

        let disjoint = vec![("bands".to_string(), cols(&["lo", "hi"]))];
        let draft = begin(&Begin {
            start: Start::Spine { role: "other" },
            table: Some("events"),
            column: Some("ts"),
            columns: &mine,
            facts: &[],
            description: &d,
            taken: &disjoint,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("on"), Some("ts"));
        assert_eq!(draft.value("other_on"), Some("lo"));
    }

    #[test]
    fn switch_mode_clears_mode_forbidden_parameters() {
        let left = cols(&["ts", "ts_end"]);
        let right = cols(&["lo", "hi"]);
        let mut draft = Draft::empty("join-range");
        draft.set("on", "ts".to_string());
        draft.set("direction", "nearest".to_string());
        draft.set("other_on", "lo".to_string());
        draft.set("tolerance", "5".to_string());

        switch_mode(&mut draft, "between", &left, &right);
        assert_eq!(draft.value("mode"), Some("between"));
        assert_eq!(draft.value("direction"), Some(""));
        assert_eq!(draft.value("other_on"), Some(""));
        assert_eq!(draft.value("tolerance"), Some(""));
        assert_eq!(draft.value("range_start"), Some("lo"));
        assert_eq!(draft.value("range_end"), Some("hi"));

        switch_mode(&mut draft, "overlap", &left, &right);
        assert_eq!(draft.value("mode"), Some("overlap"));
        assert_eq!(draft.value("end_column"), Some("ts_end"));

        draft.set("bounds", "half_open".to_string());
        switch_mode(&mut draft, "asof", &left, &right);
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("end_column"), Some(""));
        assert_eq!(draft.value("range_start"), Some(""));
        assert_eq!(draft.value("range_end"), Some(""));
        assert_eq!(draft.value("bounds"), Some(""));
        assert_eq!(draft.value("other_on"), Some("lo"));
    }
}
