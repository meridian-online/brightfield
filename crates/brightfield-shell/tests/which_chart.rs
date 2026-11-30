//! **Chart works over any table or view, and asks which when several read
//! it.** Chart over a node no chart reads opens a draft on the suggestion
//! four-square; over a node one chart reads it opens that chart; over a node
//! several read it asks which, in the order the graph lists them, with New
//! chart last. New chart opens the four-square whatever reads the node.
//!
//! A saved chart or dashboard opens from its file in the Protocol's folder,
//! drawn beside the rows of the table it reads, over the rows of every table it
//! reads: the held table's, and the others' from the Protocol's last run.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_engine::RowsAudience;
use brightfield_keys::activity::{NEW_CHART, SHOW_CHART};
use brightfield_shell::window::{CanvasHolds, WHICH_CHART_NEW};

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";
const PLOT_OVER_BANDS: &str =
    "plot:\n  - mark: dot\n    data: { from: price_bands }\n    x: total\n    y: band\n";
const DASHBOARD_NAMING_A: &str = "vconcat:\n  - chart: a\n";

fn opened() -> String {
    scenes::TWO_TABLES_OPENED.to_string()
}

fn generated() -> String {
    brightfield_protocol::graph::generated_dashboard_id(&opened())
}

/// A window over the two tables with a chart `a` and a dashboard `d` naming it,
/// both reading the opened table, and the opened table's grid on the canvas.
fn three_readers(stem: &str) -> scenes::Window {
    let mut win = scenes::two_tables(
        stem,
        &[
            ("charts/a.yaml", PLOT_OVER_PRICES),
            ("dashboards/d.yaml", DASHBOARD_NAMING_A),
        ],
    );
    win.press("cmd-alt-g");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::View { node, .. } if *node == opened()),
        "the opened table's grid is not on the canvas: {:?}",
        win.app.canvas_holds()
    );
    win
}

fn key(win: &mut scenes::Window, key: egui::Key) {
    win.frame(egui::Modifiers::NONE, vec![scenes::press(key)]);
    win.settle();
}

#[test]
fn several_readers_ask_which_with_new_chart_last() {
    let mut win = three_readers("several");
    let proto = win.app.protocol_model().protocol.clone();
    let readers = win.app.protocol_model().charts_reading(&opened());
    assert_eq!(
        readers,
        [
            generated(),
            format!("chart.{proto}.a"),
            format!("dashboard.{proto}.d"),
        ]
    );
    let before = win.app.canvas_holds().clone();
    win.press("cmd-alt-c");
    assert_eq!(win.answered, [SHOW_CHART]);
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    assert_eq!(
        win.app.which_chart_choices(),
        Some(vec![
            "prices · dashboard".to_string(),
            "a · chart".to_string(),
            "d · dashboard".to_string(),
            WHICH_CHART_NEW.to_string(),
        ])
    );
    assert!(
        win.drawn.iter().any(|(_, t)| t == "a · chart"),
        "the sheet drew no row for the chart"
    );
    assert_eq!(win.app.canvas_holds(), &before, "asking moved the canvas");

    // Escape opens nothing.
    key(&mut win, egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.canvas_holds(), &before);
}

#[test]
fn choosing_a_saved_chart_opens_it_beside_its_rows_and_it_stays() {
    let mut win = three_readers("choose");
    let proto = win.app.protocol_model().protocol.clone();
    let chart = format!("chart.{proto}.a");
    win.press("cmd-alt-c");
    key(&mut win, egui::Key::ArrowDown);
    key(&mut win, egui::Key::Enter);
    for _ in 0..3 {
        win.settle();
    }
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart));
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the chart document names its file");
    assert!(spec.ends_with("charts/a.yaml"), "{}", spec.display());
    assert_eq!(win.app.chart_doc().composed.plots.len(), 1);
    assert_eq!(win.app.chart_doc().stacked_tiles(), Some(0));
    if !win.app.split_is_open() {
        win.press("cmd-\\");
    }
    assert!(
        win.app.split_partner().is_some(),
        "the saved chart does not draw beside its table's rows"
    );

    // The table's own dashboard, chosen again, brings its page back.
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    key(&mut win, egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));
    assert!(
        !win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/a.yaml")),
        "the chart document still holds the saved chart"
    );
}

#[test]
fn new_chart_last_in_the_sheet_opens_the_four_square() {
    let mut win = three_readers("sheetnew");
    win.press("cmd-alt-c");
    for _ in 0..3 {
        key(&mut win, egui::Key::ArrowDown);
    }
    key(&mut win, egui::Key::Enter);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft { table: opened() },
        "{}",
        win.said()
    );
    assert!(win.app.four_square_cells().is_some());
}

#[test]
fn new_chart_opens_the_four_square_over_a_node_a_chart_reads() {
    let mut win = scenes::data_file();
    let table = win.app.protocol_model().table().cloned().expect("a table");
    assert_eq!(win.app.protocol_model().charts_reading(&table).len(), 1);
    win.choose(NEW_CHART);
    assert_eq!(win.applied, [NEW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft {
            table: table.clone()
        },
        "{}",
        win.said()
    );
    assert!(win.app.four_square_cells().is_some());
}

#[test]
fn new_chart_from_the_grid_opens_the_four_square() {
    let mut win = scenes::data_file();
    let table = win.app.protocol_model().table().cloned().expect("a table");
    win.press("cmd-alt-g");
    win.press("cmd-alt-n");
    assert_eq!(win.answered, [NEW_CHART]);
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Draft { table });
}

#[test]
fn opening_a_chart_that_reads_two_tables_draws_both() {
    // A dashboard naming two charts, one over the held table and one over the
    // second table, which only the Protocol's last run holds.
    let mut win = scenes::two_tables(
        "twotables",
        &[
            ("charts/p.yaml", PLOT_OVER_PRICES),
            ("charts/b.yaml", PLOT_OVER_BANDS),
            (
                "dashboards/both.yaml",
                "hconcat:\n  - chart: p\n  - chart: b\n",
            ),
        ],
    );
    let proto = win.app.protocol_model().protocol.clone();
    let both = format!("dashboard.{proto}.both");
    let readers = win.app.protocol_model().charts_reading(&opened());
    let at = readers
        .iter()
        .position(|r| *r == both)
        .unwrap_or_else(|| panic!("the dashboard does not read the table: {readers:?}"));
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    for _ in 0..at {
        key(&mut win, egui::Key::ArrowDown);
    }
    key(&mut win, egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: both,
            table: opened(),
        },
        "{}",
        win.said()
    );
    let doc = win.app.chart_doc();
    assert_eq!(doc.composed.plots.len(), 2, "both named charts are drawn");
    assert!(
        doc.composed.mark_faults.is_empty(),
        "{:?}",
        doc.composed.mark_faults
    );
    let mut rows = |step| {
        win.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("the dashboard has a live session")
            .session()
            .step_rows_count(step, RowsAudience::Reader)
            .expect("the mark counts its rows")
    };
    assert_eq!(rows(0), 3, "the held table's chart draws its three rows");
    assert_eq!(rows(1), 2, "the second table's chart draws its two rows");
}
