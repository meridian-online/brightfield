//! `pick-survivor` in the window: collapse each group of matched records into
//! one surviving record using per-field survivorship rules, shaped in a form
//! in the inspector's Operation section.
//!
//! It starts from `c` on a cell, from "Pick a surviving record" on a column
//! header's menu, or from the palette. It opens grouped by the cursor column
//! with a `max` rule per remaining column so the preview renders at once, and
//! Enter keeps the step (`<table>_survivor_by_<group>`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{
    caption, choice_row, column_checklist, format_column_list, free_column_name, list_contains,
    note, parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's field for `default_order_by`.
pub const DEFAULT_ORDER_BY_FIELD: &str = "pick-survivor-default-order-by";

/// The id of the form's field for `count_column`.
pub const COUNT_COLUMN_FIELD: &str = "pick-survivor-count-column";

/// Maximum height of the scrollable field-rules list so controls below remain
/// reachable at narrow viewports.
const RULES_LIST_MAX_HEIGHT: f32 = 180.0;

const STRATEGIES: [(&str, &str); 12] = [
    ("max", "max"),
    ("min", "min"),
    ("latest", "latest"),
    ("earliest", "earliest"),
    ("first", "first"),
    ("last", "last"),
    ("longest", "longest"),
    ("shortest", "shortest"),
    ("mode", "mode"),
    ("concat", "concat"),
    ("sum", "sum"),
    ("avg", "avg"),
];

const IGNORE_NULLS_OPTIONS: [(&str, &str); 2] =
    [("true", "ignore nulls"), ("false", "include nulls")];

/// One per-field survivorship rule in `pick-survivor`'s `rules` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SurvivorRule {
    column: String,
    strategy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    order_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ignore_nulls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    separator: Option<String>,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    as_name: Option<String>,
}

fn parse_rules(text: &str) -> Vec<SurvivorRule> {
    serde_json::from_str::<Vec<SurvivorRule>>(text).unwrap_or_default()
}

fn format_rules(rules: &[SurvivorRule]) -> String {
    serde_json::to_string(rules).unwrap_or_else(|_| "[]".to_string())
}

fn opt_trimmed(text: String) -> Option<String> {
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn needs_order(strategy: &str) -> bool {
    matches!(strategy, "latest" | "earliest" | "first" | "last")
}

fn forbids_include_nulls(strategy: &str) -> bool {
    matches!(strategy, "longest" | "shortest")
}

/// Update `rule.strategy` and clear fields arc refuses for that strategy.
fn set_rule_strategy(rule: &mut SurvivorRule, strategy: &str) {
    rule.strategy = strategy.to_string();
    if !needs_order(strategy) {
        rule.order_by = None;
    }
    if strategy != "concat" {
        rule.separator = None;
    }
    if forbids_include_nulls(strategy) {
        rule.ignore_nulls = None;
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("pick-survivor")))?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("pick-survivor")
        ));
    }
    let group_col = b
        .column
        .filter(|col| list_contains(b.columns, col))
        .unwrap_or(&b.columns[0])
        .to_string();
    let mut rules: Vec<SurvivorRule> = b
        .columns
        .iter()
        .filter(|col| !col.eq_ignore_ascii_case(&group_col))
        .map(|col| SurvivorRule {
            column: col.clone(),
            strategy: "max".to_string(),
            order_by: None,
            ignore_nulls: None,
            separator: None,
            as_name: None,
        })
        .collect();
    if rules.is_empty() {
        rules.push(SurvivorRule {
            column: group_col.clone(),
            strategy: "max".to_string(),
            order_by: None,
            ignore_nulls: None,
            separator: None,
            as_name: Some(free_column_name(&format!("{group_col}_value"), b.columns)),
        });
    }
    let mut draft = Draft::empty("pick-survivor");
    draft.on = Some(table.to_string());
    draft.set(
        "group_by",
        format_column_list(std::slice::from_ref(&group_col)),
    );
    draft.set("rules", format_rules(&rules));
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    scroll_form(ui, "pick-survivor-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "GROUP BY");
        let group_by = parse_column_list(draft.value("group_by").unwrap_or_default());
        if let Some(col) = column_checklist(
            ui,
            cx,
            "pick-survivor-group-by",
            cx.begin.columns,
            &group_by,
        ) {
            let before = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", toggle_in_pick_order(&before, &col));
            changed = true;
        }
        let group_by = parse_column_list(draft.value("group_by").unwrap_or_default());

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DEFAULT ORDER BY (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "default_order_by",
            DEFAULT_ORDER_BY_FIELD,
            "SQL expression for latest / earliest / first / last",
        ) {
            draft.set("default_order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "RECORD COUNT COLUMN (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "count_column",
            COUNT_COLUMN_FIELD,
            "e.g. merged_count",
        ) {
            draft.set("count_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FIELD RULES");
        let mut rules = parse_rules(draft.value("rules").unwrap_or_default());
        let mut rules_changed = false;
        let mut remove_at: Option<usize> = None;

        egui::ScrollArea::vertical()
            .id_salt("pick-survivor-rules")
            .max_height(RULES_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let count = rules.len();
                for (idx, rule) in rules.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        let mut col = rule.column.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut col)
                                    .id(egui::Id::new(format!("pick-survivor-col-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("source column")
                                    .desired_width(120.0),
                            )
                            .changed()
                        {
                            rule.column = col;
                            rules_changed = true;
                        }
                        if count > 1
                            && ui
                                .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                                .clicked()
                        {
                            remove_at = Some(idx);
                        }
                    });

                    let current_strategy = rule.strategy.clone();
                    if let Some(chosen) = choice_row(ui, &STRATEGIES, &current_strategy) {
                        set_rule_strategy(rule, chosen);
                        rules_changed = true;
                    }

                    if needs_order(&rule.strategy) {
                        let mut order_by = rule.order_by.clone().unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut order_by)
                                    .id(egui::Id::new(format!("pick-survivor-order-{idx}")))
                                    .font(font.clone())
                                    .hint_text("order expression (or use default)")
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            rule.order_by = opt_trimmed(order_by);
                            rules_changed = true;
                        }
                    }

                    if rule.strategy == "concat" {
                        let mut sep = rule.separator.clone().unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut sep)
                                    .id(egui::Id::new(format!("pick-survivor-sep-{idx}")))
                                    .font(font.clone())
                                    .hint_text("separator (default ', ')")
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            rule.separator = if sep.is_empty() { None } else { Some(sep) };
                            rules_changed = true;
                        }
                    }

                    if !forbids_include_nulls(&rule.strategy) {
                        let cur_ign = match rule.ignore_nulls {
                            Some(false) => "false",
                            _ => "true",
                        };
                        if let Some(chosen) = choice_row(ui, &IGNORE_NULLS_OPTIONS, cur_ign) {
                            rule.ignore_nulls = if chosen == "false" { Some(false) } else { None };
                            rules_changed = true;
                        }
                    }

                    let mut as_name = rule.as_name.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut as_name)
                                .id(egui::Id::new(format!("pick-survivor-as-{idx}")))
                                .font(font.clone())
                                .hint_text("output name (optional)")
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        rule.as_name = opt_trimmed(as_name);
                        rules_changed = true;
                    }
                    ui.add_space(spacing::SPACE_2);
                }
            });

        if let Some(idx) = remove_at {
            rules.remove(idx);
            rules_changed = true;
        }

        if ui
            .button(egui::RichText::new("+ Add rule").font(font))
            .clicked()
        {
            let mut existing_out: Vec<String> = group_by.clone();
            for r in &rules {
                existing_out.push(r.as_name.clone().unwrap_or_else(|| r.column.clone()));
            }
            let next_col = cx
                .begin
                .columns
                .iter()
                .find(|c| !list_contains(&existing_out, c))
                .or_else(|| cx.begin.columns.first())
                .cloned()
                .unwrap_or_else(|| "value".to_string());
            let as_name = if list_contains(&existing_out, &next_col) {
                Some(free_column_name(&format!("{next_col}_rule"), &existing_out))
            } else {
                None
            };
            rules.push(SurvivorRule {
                column: next_col,
                strategy: "max".to_string(),
                order_by: None,
                ignore_nulls: None,
                separator: None,
                as_name,
            });
            rules_changed = true;
        }

        if rules_changed {
            draft.set("rules", format_rules(&rules));
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Strategies latest, earliest, first, and last use a rule order or default order.",
        );
    });

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "pick-survivor",
    verb: "pick-survivor",
    stage: Stage::Model,
    icon: "check",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "survivor",
        from: By::Value("group_by"),
        with_by: true,
    },
};

/// `pick-survivor`'s slot.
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
            long_name: "pick-survivor".to_string(),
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
    fn begin_seeds_group_by_and_max_rules_for_other_columns() {
        let columns = cols(&["city", "house_age", "median_income"]);
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &columns,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("group_by"), Some("city"));
        let rules = parse_rules(draft.value("rules").expect("rules"));
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].column, "house_age");
        assert_eq!(rules[0].strategy, "max");
        assert_eq!(rules[1].column, "median_income");
        assert!(!draft.value("rules").unwrap().contains("order_by"));
    }

    #[test]
    fn begin_handles_single_column_table_with_aliased_rule() {
        let columns = cols(&["city"]);
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("cities"),
            column: Some("city"),
            columns: &columns,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        let rules = parse_rules(draft.value("rules").expect("rules"));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].as_name.as_deref(), Some("city_value"));
    }

    #[test]
    fn set_rule_strategy_clears_strategy_forbidden_fields() {
        let mut rule = SurvivorRule {
            column: "name".to_string(),
            strategy: "latest".to_string(),
            order_by: Some("updated_at".to_string()),
            ignore_nulls: Some(false),
            separator: None,
            as_name: None,
        };
        set_rule_strategy(&mut rule, "concat");
        assert_eq!(rule.order_by, None);
        assert_eq!(rule.ignore_nulls, Some(false));
        rule.separator = Some(" | ".to_string());

        set_rule_strategy(&mut rule, "longest");
        assert_eq!(rule.separator, None);
        assert_eq!(rule.ignore_nulls, None);
    }
}
