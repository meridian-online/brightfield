//! `cluster-rows` in the window: group similar rows by numeric columns with
//! k-means, hierarchical clustering, or DBSCAN, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu. It opens on `kmeans` with `clusters = 3` over up to four
//! numeric columns so the preview runs live at once, clears method-forbidden
//! parameters on every switch across `kmeans`, `hierarchical`, and `dbscan`,
//! and keeps on Enter (`<table>_clustered` or `<table>_clustered_<method>`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_checklist, format_column_list, free_column_name,
    is_numeric_column, note, on_or_unset, parse_column_list, scroll_form, stepped_int_field,
    text_field, toggle_in_pick_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 3] = [
    ("kmeans", "k-means"),
    ("hierarchical", "hierarchical"),
    ("dbscan", "DBSCAN"),
];

const LINKAGES: [(&str, &str); 3] = [
    ("average", "average"),
    ("complete", "complete"),
    ("single", "single"),
];

const INITIAL_FEATURE_CAP: usize = 4;

/// The id of the form's `clusters` stepped integer field.
pub const CLUSTERS_FIELD: &str = "cluster-rows-clusters";

/// The id of the form's `starts` stepped integer field.
pub const STARTS_FIELD: &str = "cluster-rows-starts";

/// The id of the form's `seed` stepped integer field.
pub const SEED_FIELD: &str = "cluster-rows-seed";

/// The id of the form's `radius` text field.
pub const RADIUS_FIELD: &str = "cluster-rows-radius";

/// The id of the form's `min_points` stepped integer field.
pub const MIN_POINTS_FIELD: &str = "cluster-rows-min-points";

/// The id of the form's `cluster_column` text field.
pub const CLUSTER_COLUMN_FIELD: &str = "cluster-rows-cluster-column";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("cluster-rows")))?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("cluster-rows")
        ));
    }
    let numeric: Vec<String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .cloned()
        .collect();
    let mut features = Vec::new();
    if let Some(cur) = b.column {
        if b.facts.is_empty() || is_numeric_column(b, cur) {
            features.push(cur.to_string());
        }
    }
    for col in &numeric {
        if features.len() >= INITIAL_FEATURE_CAP {
            break;
        }
        if !features.iter().any(|c| c.eq_ignore_ascii_case(col)) {
            features.push(col.clone());
        }
    }
    if features.is_empty() {
        features.push(
            b.column
                .map(str::to_string)
                .unwrap_or_else(|| b.columns[0].clone()),
        );
    }

    let mut draft = Draft::empty("cluster-rows");
    draft.on = Some(table.to_string());
    draft.set("features", format_column_list(&features));
    draft.set("clusters", "3".to_string());
    if b.columns.iter().any(|c| c.eq_ignore_ascii_case("cluster")) {
        draft.set("cluster_column", free_column_name("cluster", b.columns));
    }
    Ok(draft)
}

fn method_of(draft: &Draft) -> &str {
    draft
        .value("method")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("kmeans")
}

fn linkage_of(draft: &Draft) -> &str {
    draft
        .value("linkage")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("average")
}

/// Switch `method`, clearing every parameter arc forbids for the chosen method
/// and seeding the required parameter (`clusters` or `radius`) when blank
/// (`method_switches_clear_forbidden_arguments`).
fn set_method(draft: &mut Draft, method: &str) {
    if method == "kmeans" {
        draft.set("method", String::new());
    } else {
        draft.set("method", method.to_string());
    }
    match method {
        "kmeans" => {
            draft.set("linkage", String::new());
            draft.set("radius", String::new());
            draft.set("min_points", String::new());
            if draft.value("clusters").is_none_or(|v| v.trim().is_empty()) {
                draft.set("clusters", "3".to_string());
            }
        }
        "hierarchical" => {
            draft.set("radius", String::new());
            draft.set("min_points", String::new());
            draft.set("starts", String::new());
            draft.set("seed", String::new());
            if draft.value("clusters").is_none_or(|v| v.trim().is_empty()) {
                draft.set("clusters", "3".to_string());
            }
        }
        _ => {
            draft.set("clusters", String::new());
            draft.set("linkage", String::new());
            draft.set("starts", String::new());
            draft.set("seed", String::new());
            if draft.value("radius").is_none_or(|v| v.trim().is_empty()) {
                draft.set("radius", "1".to_string());
            }
        }
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "cluster-rows-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = method_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            set_method(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FEATURE COLUMNS");
        let selected = parse_column_list(draft.value("features").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "cluster-rows-features", cx.begin.columns, &selected)
        {
            let before = draft.value("features").unwrap_or_default().to_string();
            draft.set("features", toggle_in_pick_order(&before, &col));
            changed = true;
        }

        let current_method = method_of(draft).to_string();
        match current_method.as_str() {
            "kmeans" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CLUSTERS");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "clusters",
                        id: CLUSTERS_FIELD,
                        prefix: "k =",
                        suffix: "clusters",
                        hint: "3",
                        bounds: (1, 1_000),
                    },
                ) {
                    draft.set("clusters", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "STARTS (OPTIONAL)");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "starts",
                        id: STARTS_FIELD,
                        prefix: "",
                        suffix: "starts",
                        hint: "10",
                        bounds: (1, 100),
                    },
                ) {
                    draft.set("starts", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "SEED (OPTIONAL)");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "seed",
                        id: SEED_FIELD,
                        prefix: "",
                        suffix: "",
                        hint: "1",
                        bounds: (0, 1_000_000),
                    },
                ) {
                    draft.set("seed", next);
                    changed = true;
                }
            }
            "hierarchical" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CLUSTERS");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "clusters",
                        id: CLUSTERS_FIELD,
                        prefix: "k =",
                        suffix: "clusters",
                        hint: "3",
                        bounds: (1, 1_000),
                    },
                ) {
                    draft.set("clusters", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "LINKAGE");
                let linkage = linkage_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &LINKAGES, &linkage) {
                    if chosen == "average" {
                        draft.set("linkage", String::new());
                    } else {
                        draft.set("linkage", chosen.to_string());
                    }
                    changed = true;
                }
                note(ui, cx, "Hierarchical clustering handles up to 10,000 rows.");
            }
            _ => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "RADIUS");
                if let Some(text) = text_field(ui, draft, "radius", RADIUS_FIELD, "e.g. 1.0") {
                    draft.set("radius", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "MINIMUM POINTS (OPTIONAL)");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "min_points",
                        id: MIN_POINTS_FIELD,
                        prefix: "",
                        suffix: "rows",
                        hint: "5",
                        bounds: (1, 1_000),
                    },
                ) {
                    draft.set("min_points", next);
                    changed = true;
                }
            }
        }

        ui.add_space(spacing::SPACE_4);
        let std_on = draft
            .value("standardise")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        if let Some(next) = bool_toggle(ui, cx, "Standardise features (z-score)", std_on) {
            draft.set("standardise", on_or_unset(next));
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CLUSTER COLUMN");
        if let Some(text) = text_field(
            ui,
            draft,
            "cluster_column",
            CLUSTER_COLUMN_FIELD,
            "default cluster",
        ) {
            draft.set("cluster_column", text);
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
    long_name: "cluster-rows",
    verb: "cluster-rows",
    stage: Stage::Model,
    icon: "chart-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "clustered",
        from: By::Value("method"),
        with_by: false,
    },
};

/// `cluster-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::{empty_description, test_fact};
    use super::*;

    #[test]
    fn method_switches_clear_forbidden_arguments() {
        let cols: Vec<String> = ["city", "x", "y"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("x", "DOUBLE"),
            test_fact("y", "DOUBLE"),
        ];
        let d = empty_description("cluster-rows");
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("pts"),
            column: Some("city"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("features"), Some("x, y"));
        assert_eq!(draft.value("clusters"), Some("3"));
        assert_eq!(draft.value("method"), None);

        draft.set("starts", "5".to_string());
        draft.set("seed", "7".to_string());

        set_method(&mut draft, "hierarchical");
        assert_eq!(draft.value("method"), Some("hierarchical"));
        assert_eq!(draft.value("clusters"), Some("3"));
        assert_eq!(draft.value("starts"), Some(""));
        assert_eq!(draft.value("seed"), Some(""));
        draft.set("linkage", "complete".to_string());

        set_method(&mut draft, "dbscan");
        assert_eq!(draft.value("method"), Some("dbscan"));
        assert_eq!(draft.value("radius"), Some("1"));
        assert_eq!(draft.value("clusters"), Some(""));
        assert_eq!(draft.value("linkage"), Some(""));
        draft.set("min_points", "4".to_string());

        set_method(&mut draft, "kmeans");
        assert_eq!(draft.value("method"), Some(""));
        assert_eq!(draft.value("clusters"), Some("3"));
        assert_eq!(draft.value("radius"), Some(""));
        assert_eq!(draft.value("min_points"), Some(""));
    }

    #[test]
    fn begin_avoids_existing_cluster_column_name() {
        let cols: Vec<String> = ["x", "y", "cluster"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("x", "DOUBLE"),
            test_fact("y", "DOUBLE"),
            test_fact("cluster", "BIGINT"),
        ];
        let d = empty_description("cluster-rows");
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("pts_clustered"),
            column: Some("x"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("cluster_column"), Some("cluster_2"));
    }
}
