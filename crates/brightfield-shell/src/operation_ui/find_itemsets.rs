//! `find-itemsets` in the window: find co-occurring item pairs or directed
//! association rules (`antecedent` → `consequent`) with support, confidence,
//! and lift across deduplicated transactions, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from `b` on a cell, from "Find items that occur together" on a
//! column header's menu, from the Model ribbon tab, or from the palette. It
//! opens in `pairs` mode with disjoint transaction and item columns, so the
//! preview runs live at once and Enter keeps the step (`<table>_itemsets`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, is_numeric_storage, scroll_form,
    stepped_int_field, text_field, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 2] = [("pairs", "item pairs"), ("rules", "association rules")];

/// The id of the form's `min_count` stepped integer field.
pub const MIN_COUNT_FIELD: &str = "find-itemsets-min-count";

/// The id of the form's `min_support` text field.
pub const MIN_SUPPORT_FIELD: &str = "find-itemsets-min-support";

/// The id of the form's `min_confidence` text field.
pub const MIN_CONFIDENCE_FIELD: &str = "find-itemsets-min-confidence";

/// The id of the form's `min_lift` text field.
pub const MIN_LIFT_FIELD: &str = "find-itemsets-min-lift";

fn is_explicit_transaction_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("order")
        || lower.contains("basket")
        || lower.contains("trans")
        || lower.contains("tx")
}

fn is_generic_id_suffix(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with("_id")
}

fn is_text_or_id_item(b: &Begin<'_>, column: &str) -> bool {
    if is_generic_id_suffix(column) {
        return true;
    }
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .is_some_and(|f| !is_numeric_storage(&f.storage))
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("find-itemsets")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("find-itemsets")
        ));
    }
    // Rank explicit basket/order names ahead of exact `id` and generic `*_id`
    // so `[product_id, order_id]` picks `order_id` as transaction
    // (`explicit_transaction_name_beats_generic_id_prefix`).
    let tx_col = b
        .columns
        .iter()
        .find(|c| is_explicit_transaction_name(c))
        .or_else(|| b.columns.iter().find(|c| c.eq_ignore_ascii_case("id")))
        .or_else(|| b.columns.iter().find(|c| is_generic_id_suffix(c)))
        .unwrap_or(&b.columns[0])
        .clone();
    let generic_tx = !is_explicit_transaction_name(&tx_col) && is_generic_id_suffix(&tx_col);
    let item_col = b
        .column
        .and_then(|cur| {
            b.columns
                .iter()
                .find(|c| c.eq_ignore_ascii_case(cur) && !c.eq_ignore_ascii_case(&tx_col))
        })
        .or_else(|| {
            generic_tx.then(|| {
                b.columns
                    .iter()
                    .find(|c| !c.eq_ignore_ascii_case(&tx_col) && is_text_or_id_item(b, c))
            })?
        })
        .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(&tx_col)))
        .cloned()
        .unwrap_or_else(|| b.columns[1].clone());

    let mut draft = Draft::empty("find-itemsets");
    draft.on = Some(table.to_string());
    draft.set("transaction_column", tx_col);
    draft.set("item_column", item_col);
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("pairs")
}

/// Switch `mode`, clearing `min_confidence` when leaving `rules`
/// (`switching_to_pairs_clears_min_confidence`).
fn set_mode(draft: &mut Draft, mode: &str) {
    if mode == "pairs" {
        draft.set("mode", String::new());
        draft.set("min_confidence", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "find-itemsets-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TRANSACTION COLUMN");
        let tx_now = draft.value("transaction_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "find-itemsets-tx",
            cx.begin.columns,
            tx_now.as_deref(),
            None,
        ) {
            let prev_tx = tx_now.unwrap_or_default();
            if draft
                .value("item_column")
                .is_some_and(|it| it.eq_ignore_ascii_case(&col))
                && !prev_tx.is_empty()
            {
                draft.set("item_column", prev_tx);
            }
            draft.set("transaction_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ITEM COLUMN");
        let item_now = draft.value("item_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "find-itemsets-item",
            cx.begin.columns,
            item_now.as_deref(),
            None,
        ) {
            let prev_item = item_now.unwrap_or_default();
            if draft
                .value("transaction_column")
                .is_some_and(|tx| tx.eq_ignore_ascii_case(&col))
                && !prev_item.is_empty()
            {
                draft.set("transaction_column", prev_item);
            }
            draft.set("item_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "THRESHOLDS");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "min_count",
                id: MIN_COUNT_FIELD,
                prefix: "min count",
                suffix: "baskets",
                hint: "1",
                bounds: (1, 1_000_000),
            },
        ) {
            draft.set("min_count", next);
            changed = true;
        }
        ui.add_space(spacing::SPACE_1);
        if let Some(text) = text_field(
            ui,
            draft,
            "min_support",
            MIN_SUPPORT_FIELD,
            "min support (0 to 1, optional)",
        ) {
            draft.set("min_support", text);
            changed = true;
        }
        if mode_of(draft) == "rules" {
            ui.add_space(spacing::SPACE_1);
            if let Some(text) = text_field(
                ui,
                draft,
                "min_confidence",
                MIN_CONFIDENCE_FIELD,
                "min confidence (0 to 1, optional)",
            ) {
                draft.set("min_confidence", text);
                changed = true;
            }
        }
        ui.add_space(spacing::SPACE_1);
        if let Some(text) = text_field(
            ui,
            draft,
            "min_lift",
            MIN_LIFT_FIELD,
            "min lift (>= 0, optional)",
        ) {
            draft.set("min_lift", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        let norm = draft
            .value("normalise")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        if let Some(next) = bool_toggle(ui, cx, "Normalise item text", norm) {
            draft.set(
                "normalise",
                if next {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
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
    long_name: "find-itemsets",
    verb: "find-itemsets",
    stage: Stage::Model,
    icon: "link",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "itemsets",
        from: By::Nothing,
        with_by: false,
    },
};

/// `find-itemsets`' slot.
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
            long_name: "find-itemsets".to_string(),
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
    fn switching_to_pairs_clears_min_confidence() {
        let cols: Vec<String> = ["city", "order_id", "item"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("baskets"),
            column: Some("item"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("transaction_column"), Some("order_id"));
        assert_eq!(draft.value("item_column"), Some("item"));

        set_mode(&mut draft, "rules");
        draft.set("min_confidence", "0.5".to_string());
        assert_eq!(draft.value("mode"), Some("rules"));
        assert_eq!(draft.value("min_confidence"), Some("0.5"));

        set_mode(&mut draft, "pairs");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("min_confidence"), Some(""));
    }

    #[test]
    fn explicit_transaction_name_beats_generic_id_prefix() {
        let d = desc();
        let q = |s: &str| s.to_string();

        // Explicit `order_id` beats a preceding `product_id`.
        let cols: Vec<String> = ["product_id", "order_id", "qty"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("lines"),
            column: Some("order_id"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("transaction_column"), Some("order_id"));
        assert_eq!(draft.value("item_column"), Some("product_id"));

        // When transaction falls back to a generic `*_id`, prefer another
        // `*_id` or text column over a numeric quantity for `item_column`.
        let generic_cols: Vec<String> = ["line_id", "qty", "sku_id"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            super::super::form::test_fact("line_id", "BIGINT"),
            super::super::form::test_fact("qty", "INTEGER"),
            super::super::form::test_fact("sku_id", "VARCHAR"),
        ];
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("lines"),
            column: None,
            columns: &generic_cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins on generic id");
        assert_eq!(draft.value("transaction_column"), Some("line_id"));
        assert_eq!(draft.value("item_column"), Some("sku_id"));
    }
}
