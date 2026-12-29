//! `route-network` in the window: find the cheapest path between two places
//! over a table of links, or the places reachable within a cost.

use super::map_shapes::{form as draw_fields, Field, FieldKind, When};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const DIRECTED: [(&str, &str); 2] = [("true", "One-way"), ("false", "Both ways")];
const MODES: [(&str, &str); 2] = [("path", "Shortest path"), ("reach", "Reachable places")];

const FROM_NAMES: &[&str] = &["from", "source", "origin"];
const TO_NAMES: &[&str] = &["to", "target", "destination"];
const LINK_END_NAMES: &[&str] = &["from", "to", "source", "target", "origin", "destination"];

/// Fields drawn for `route-network` in the inspector's Operation section.
pub static FIELDS: [Field; 8] = [
    Field {
        key: "from_column",
        caption: "LINK START COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "to_column",
        caption: "LINK END COLUMN",
        kind: FieldKind::TableColumn { optional: None },
        when: None,
        note: None,
    },
    Field {
        key: "cost_column",
        caption: "LINK COST COLUMN (OPTIONAL)",
        kind: FieldKind::TableColumn {
            optional: Some("1 per link (fewest links)"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "directed",
        caption: "DIRECTION",
        kind: FieldKind::Choice {
            options: &DIRECTED,
            default: Some("true"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "mode",
        caption: "MODE",
        kind: FieldKind::Choice {
            options: &MODES,
            default: Some("path"),
        },
        when: None,
        note: None,
    },
    Field {
        key: "start",
        caption: "START PLACE",
        kind: FieldKind::Text {
            hint: "SQL literal, e.g. 'Central' or 1",
        },
        when: None,
        note: None,
    },
    Field {
        key: "end",
        caption: "END PLACE",
        kind: FieldKind::Text {
            hint: "SQL literal, e.g. 'Harbour' or 4",
        },
        when: Some(When {
            key: "mode",
            values: &["path"],
        }),
        note: None,
    },
    Field {
        key: "max_cost",
        caption: "MAXIMUM COST (OPTIONAL)",
        kind: FieldKind::Number { hint: "no limit" },
        when: Some(When {
            key: "mode",
            values: &["reach"],
        }),
        note: None,
    },
];

fn pick_link_ends(columns: &[String]) -> Option<(String, String)> {
    let find_in = |names: &[&str], skip: Option<&str>| {
        columns
            .iter()
            .find(|c| {
                skip.is_none_or(|s| !c.eq_ignore_ascii_case(s))
                    && names.iter().any(|n| c.eq_ignore_ascii_case(n))
            })
            .cloned()
    };
    if let (Some(from), Some(to)) = (find_in(FROM_NAMES, None), find_in(TO_NAMES, None)) {
        if !from.eq_ignore_ascii_case(&to) {
            return Some((from, to));
        }
    }
    let named: Vec<String> = columns
        .iter()
        .filter(|c| LINK_END_NAMES.iter().any(|n| c.eq_ignore_ascii_case(n)))
        .cloned()
        .collect();
    if named.len() >= 2 {
        return Some((named[0].clone(), named[1].clone()));
    }
    if columns.len() >= 2 {
        return Some((columns[0].clone(), columns[1].clone()));
    }
    None
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let title = super::title("route-network");
    let table = b.table.ok_or_else(|| format!("{title} needs a table."))?;
    let (from_col, to_col) = pick_link_ends(b.columns)
        .ok_or_else(|| format!("{title} needs at least two columns for link ends."))?;
    let mut draft = Draft::empty("route-network");
    draft.on = Some(table.to_string());
    draft.set("from_column", from_col);
    draft.set("to_column", to_col);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    draw_fields(draft, ui, cx, &FIELDS)
}

static UI: OperationUi = OperationUi {
    long_name: "route-network",
    verb: "route-network",
    stage: Stage::Model,
    icon: "hierarchy",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "routed",
        from: By::Nothing,
        with_by: false,
    },
};

/// Brightfield's slot for `route-network`.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_ui::form::empty_description;
    use crate::operation_ui::map_shapes::switch;
    use brightfield_protocol::silver::FinetypeTransforms;

    #[test]
    fn begin_picks_link_end_columns_leaves_start_empty_and_switches_clear() {
        let desc = empty_description("route-network");
        let transforms = FinetypeTransforms::vendored();
        let quote = |s: &str| s.to_string();

        let cols = vec!["id".into(), "target".into(), "source".into(), "cost".into()];
        let b = Begin {
            start: Start::Cell,
            table: Some("edges"),
            column: Some("id"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let mut draft = begin(&b).expect("begins on source and target");
        assert_eq!(draft.value("from_column"), Some("source"));
        assert_eq!(draft.value("to_column"), Some("target"));
        assert_eq!(draft.value("start"), None);
        assert_eq!(draft.value("end"), None);

        // Switching to `reach` clears `end`, and switching back clears `max_cost`.
        draft.set("end", "'D'".into());
        switch(&mut draft, &FIELDS, "mode", "reach");
        assert_eq!(draft.value("end"), Some(""));
        draft.set("max_cost", "5".into());
        switch(&mut draft, &FIELDS, "mode", "path");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("max_cost"), Some(""));

        // Falls back to first two columns when no link-end names match.
        let plain = vec!["node_a".into(), "node_b".into(), "weight".into()];
        let b_plain = Begin {
            columns: &plain,
            ..b
        };
        let draft_plain = begin(&b_plain).expect("falls back to first two");
        assert_eq!(draft_plain.value("from_column"), Some("node_a"));
        assert_eq!(draft_plain.value("to_column"), Some("node_b"));
    }
}
