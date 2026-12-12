//! `join-positional` in the window: put two tables side by side, matching rows
//! by their position (`POSITIONAL JOIN`), with optional ordering on either side
//! and a prefix for the second table's columns, shaped in a form in the
//! inspector's Operation section.
//!
//! It starts from `p` on a cell, from "Put tables side by side" on a column
//! header's menu, or from the palette, and each opens the spine's pick first.
//! Once a table is taken, `begin` leaves all optional arguments unset so the
//! preview renders at once and Enter keeps the step (`<table>_beside_<other>`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use super::form::{caption, note, scroll_form, text_field};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's field for ordering the table in front.
pub const ORDER_BY_FIELD: &str = "join-positional-order-by";

/// The id of the form's field for ordering the second table.
pub const OTHER_ORDER_BY_FIELD: &str = "join-positional-other-order-by";

/// The id of the form's field for the prefix on the second table's columns.
pub const PREFIX_FIELD: &str = "join-positional-prefix";

/// The second table the draft reads under arc's `other` role.
fn other_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "other")
        .map_or("", |(_, table)| table.as_str())
}

/// How many columns the preview adds to the table in front (`None` before an
/// answer or while correcting a kept step whose `taken` list is empty).
fn added(cx: &FormCx<'_>) -> Option<usize> {
    if cx.begin.taken.is_empty() {
        return None;
    }
    let answer = cx.answer?;
    Some(
        answer
            .page
            .columns
            .len()
            .saturating_sub(cx.begin.columns.len()),
    )
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("join-positional")
        )
    })?;
    let (other, _) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the spine.",
            super::title("join-positional")
        )
    })?;
    let mut draft = Draft::empty("join-positional");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let mut changed = false;
    let table = draft.on.clone().unwrap_or_default();
    let other = other_of(draft).to_string();

    scroll_form(ui, "join-positional-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ORDER LEFT TABLE BY");
        if let Some(text) = text_field(ui, draft, "order_by", ORDER_BY_FIELD, "optional ORDER BY") {
            draft.set("order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, &format!("ORDER {other} BY"));
        if let Some(text) = text_field(
            ui,
            draft,
            "other_order_by",
            OTHER_ORDER_BY_FIELD,
            "optional ORDER BY",
        ) {
            draft.set("other_order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ITS COLUMNS START WITH");
        let hint = format!("{other}_");
        if let Some(text) = text_field(ui, draft, "prefix", PREFIX_FIELD, &hint) {
            draft.set("prefix", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        note(
            ui,
            cx,
            "Rows align by position; leave orders blank to keep table order.",
        );
        ui.add_space(spacing::SPACE_2);
        ui.label(
            egui::RichText::new(format!("{table} beside {other}"))
                .font(font.clone())
                .color(chrome::colour(sem.text.secondary)),
        );
        if let Some(count) = added(cx) {
            let words = match count {
                1 => "Adds 1 column".to_string(),
                n => format!("Adds {n} columns"),
            };
            ui.label(
                egui::RichText::new(words)
                    .font(font)
                    .color(chrome::colour(sem.text.muted)),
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
    long_name: "join-positional",
    verb: "join-positional",
    stage: Stage::Model,
    icon: "layout-columns",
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
        word: "beside",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `join-positional`'s slot.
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
            long_name: "join-positional".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn run_begin(table: Option<&str>, taken: &[(String, Vec<String>)]) -> Result<Draft, String> {
        let columns = vec!["house_age".to_string(), "rooms".to_string()];
        let description = desc();
        let quote = |s: &str| s.to_string();
        begin(&Begin {
            start: Start::Spine { role: "other" },
            table,
            column: Some("house_age"),
            columns: &columns,
            facts: &[],
            description: &description,
            taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &quote,
        })
    }

    #[test]
    fn begin_records_other_table_with_no_required_args() {
        let taken = vec![("by_age".to_string(), vec!["house_age".to_string()])];
        let draft = run_begin(Some("housing"), &taken).expect("begins");
        assert_eq!(draft.on.as_deref(), Some("housing"));
        assert_eq!(draft.reads, [("other".to_string(), "by_age".to_string())]);
        assert_eq!(other_of(&draft), "by_age");
        assert!(draft.values.is_empty());
    }

    #[test]
    fn begin_refuses_when_table_or_taken_is_missing() {
        let title = super::super::title("join-positional");
        let taken = vec![("by_age".to_string(), vec!["house_age".to_string()])];
        let no_table = run_begin(None, &taken).unwrap_err();
        assert!(no_table.starts_with(&title), "{no_table}");

        let no_taken = run_begin(Some("housing"), &[]).unwrap_err();
        assert!(no_taken.starts_with(&title), "{no_taken}");
    }
}
