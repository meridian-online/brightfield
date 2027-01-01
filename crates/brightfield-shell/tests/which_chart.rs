//! **Chart works over any table or view, and asks which when several read
//! it.** Chart over a node no chart reads opens a draft on the suggestion
//! four-square; over a node one chart reads it opens that chart; over a node
//! several read it asks which, in the order the graph lists them, with New
//! chart last. New chart opens the four-square whatever reads the node.
//!
//! A saved chart or dashboard opens from its file in the Protocol's folder,
//! drawn over a few rows of the table it reads, from the rows of every table it
//! reads: the held table's, and the others' from the Protocol's last run.

use crate::support::scenes;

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

/// Open the saved chart `a` of [`three_readers`] through the sheet.
fn open_chart_a(win: &mut scenes::Window) -> String {
    let proto = win.app.protocol_model().protocol.clone();
    let chart = format!("chart.{proto}.a");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    key(win, egui::Key::ArrowDown);
    key(win, egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    chart
}

/// A folder's model with one of its tables open in the grid.
fn model_table_in_the_grid() -> scenes::Window {
    use brightfield_render::model_scene::Selection;
    let mut win = scenes::own_files();
    let dataset = win
        .app
        .model_pane_mut()
        .and_then(|pane| pane.layout().cards.first().map(|card| card.dataset.clone()))
        .expect("the model lists a table");
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset(dataset)));
    win.settle();
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    win
}

/// The rows of a folder's model table open on their grid with the chart
/// generated for them a press of Chart away, and Grid goes back to the rows.
#[test]
fn chart_over_a_models_table_in_the_grid_shows_its_generated_chart() {
    use brightfield_keys::Availability;
    let mut win = model_table_in_the_grid();
    let CanvasHolds::View { node: table, .. } = win.app.canvas_holds().clone() else {
        panic!(
            "the rows are not on the canvas: {:?}",
            win.app.canvas_holds()
        );
    };
    assert_eq!(
        win.app.availability_of(SHOW_CHART),
        Some(Availability::Available)
    );
    win.press("cmd-alt-c");
    assert_eq!(win.answered, [SHOW_CHART]);
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: brightfield_protocol::graph::generated_dashboard_id(&table),
            table: table.clone(),
        },
        "{}",
        win.said()
    );
    assert!(win.app.chart_doc().is_live(), "its chart is not drawn");
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    win.press("cmd-alt-g");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::View { node, .. } if *node == table),
        "Grid did not go back to the rows: {:?}",
        win.app.canvas_holds()
    );
}

/// A chart of a model's table with columns enough for a shelf has its rows
/// beneath it and other columns' cards beside it, as one opened from a file
/// does, with the model still waiting behind.
#[test]
fn a_chart_of_a_models_table_has_its_rows_beneath_it() {
    use brightfield_render::model_scene::Selection;
    use std::fmt::Write as _;
    let mut homes = String::from("price,area,rooms,age\n");
    for i in 0..40 {
        let (price, area) = (200 + i * 7, 50 + (i * 13) % 90);
        writeln!(homes, "{price}.5,{area}.25,{}.5,{}.75", i % 6, (i * 3) % 50).expect("a row");
    }
    let mut win = scenes::folder_of_tables(
        "homes_model",
        &[
            ("homes.csv", homes.as_str()),
            ("agents.csv", "id,name\n1,Ada\n2,Bo\n3,Cy\n"),
        ],
    );
    // Tall enough for rows under the picture with the run log open.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("homes".to_string())));
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "{}",
        win.said()
    );
    assert!(win.app.is_model_behind_grid(), "the model is not waiting");
    assert!(win.app.rows_beneath(), "the chart has no rows beneath it");
    assert!(win.app.canvas_panes().pane("rows").is_some());
    let listed = win.app.chart_doc().grid_drawn().expect("rows were listed");
    assert!(listed.on_screen() > 0);
    let note = win.app.canvas_header().size_note;
    assert!(
        note.as_deref().is_some_and(|n| n.contains("40 rows")),
        "the header does not count the rows: {note:?}"
    );
    let rail = win.app.column_explorer_drawn().expect("the rail drew");
    assert!(!rail.cards.is_empty(), "no column's card stands open");
    let split = win
        .app
        .availability_of(brightfield_keys::activity::SPLIT_CANVAS);
    assert!(
        matches!(split, Some(brightfield_keys::Availability::Missing(_))),
        "Split is offered over the model's table: {split:?}"
    );
}

/// Over the model itself there is no table to chart: Chart is greyed, and its
/// key says why rather than doing nothing.
#[test]
fn chart_over_the_model_is_greyed_and_its_key_says_why() {
    use brightfield_keys::Availability;
    let mut win = scenes::own_files();
    let Some(Availability::Missing(sentence)) = win.app.availability_of(SHOW_CHART) else {
        panic!(
            "Chart reads {:?} over the model",
            win.app.availability_of(SHOW_CHART)
        );
    };
    let before = win.app.canvas_holds().clone();
    win.press("cmd-alt-c");
    assert!(!win.answered.contains(&SHOW_CHART), "{:?}", win.answered);
    assert_eq!(win.app.canvas_holds(), &before);
    assert_eq!(win.app.menu_said(), Some(sentence.as_str()));
}

#[test]
fn new_chart_over_a_models_table_is_greyed_and_its_key_says_why() {
    use brightfield_keys::Availability;
    let mut win = model_table_in_the_grid();
    let Some(Availability::Missing(sentence)) = win.app.availability_of(NEW_CHART) else {
        panic!(
            "New chart reads {:?} over the model's table",
            win.app.availability_of(NEW_CHART)
        );
    };
    assert!(sentence.contains("Protocol's own"), "{sentence}");
    let before = win.app.canvas_holds().clone();
    let toasts = win.app.toasts().len();
    win.press("cmd-alt-n");
    assert!(!win.answered.contains(&NEW_CHART), "{:?}", win.answered);
    assert_eq!(win.app.canvas_holds(), &before);
    assert!(win.app.toasts().len() > toasts, "nothing said why");
}

/// A saved chart's edits are saved into its own file, which still reads its
/// table by name, and never into the page of the table the Protocol opened as.
#[test]
fn a_saved_charts_edits_are_saved_to_its_own_file_and_not_the_page() {
    let mut win = three_readers("savedsave");
    open_chart_a(&mut win);
    let dir = win
        .app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("a folder");
    let page = dir.join("dashboards").join("prices.yaml");
    let chart = dir.join("charts").join("a.yaml");
    let before = std::fs::read_to_string(&page).ok();
    assert!(scenes::keep_a_column(&mut win), "no column was kept on a");
    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "{saved:?}: {}", win.said());
    assert!(
        !win.app.chart_doc().has_unsaved_work(),
        "the saved chart's edits are still unsaved: {}",
        win.said()
    );
    let text = std::fs::read_to_string(&chart).expect("the chart reads");
    assert_ne!(text, PLOT_OVER_PRICES, "the chart's file was not written");
    assert!(!text.contains("file:"), "the chart names a file:\n{text}");
    assert!(text.contains("from: prices"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&page).ok(),
        before,
        "the table's page was written"
    );
    assert!(!dir.join("panels").exists(), "a Save wrote under panels/");
}

#[test]
fn an_outside_edit_to_an_open_saved_chart_reads_it_again_over_its_rows() {
    let mut win = three_readers("outside");
    open_chart_a(&mut win);
    let file = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the chart names its file");
    std::fs::write(
        &file,
        "vconcat:\n  - plot:\n      - mark: dot\n        data: { from: prices }\n        x: price\n        y: beds\n  \
         - plot:\n      - mark: dot\n        data: { from: prices }\n        x: beds\n        y: price\n",
    )
    .expect("the outside edit");
    let touched = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(touched))
        .expect("the edit's time");
    let read_again = |win: &scenes::Window| win.app.chart_doc().composed.plots.len() == 2;
    for _ in 0..40 {
        if read_again(&win) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        win.settle();
    }
    assert!(read_again(&win), "the edit was not read: {}", win.said());
    for step in 0..2 {
        let rows = win
            .app
            .chart_doc_mut()
            .live_coordinator()
            .expect("a live session")
            .session()
            .step_rows_count(step, RowsAudience::Reader)
            .expect("the mark counts its rows");
        assert_eq!(rows, 3, "the chart read again draws its table's rows");
    }
}

/// A Protocol whose agent-written panels open as tiles: a folder with a
/// manifest, a database its run left, and two panels reading its table.
fn panel_tiles() -> scenes::Window {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("tiles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("a folder");
    std::fs::create_dir_all(dir.join("panels")).expect("a folder");
    std::fs::write(dir.join("tiny.csv"), "country,value\nA,1\nB,3\n").expect("the file");
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: tiny\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: load\n    \
         sql: models/load.sql\n    depends_on:\n      - tiny.csv\n    produces:\n      - tiny\n",
    )
    .expect("the manifest");
    std::fs::write(
        dir.join("models/load.sql"),
        "CREATE OR REPLACE TABLE tiny AS SELECT * FROM read_csv('tiny.csv');\n",
    )
    .expect("the model");
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch(
        "CREATE TABLE tiny AS SELECT * FROM (VALUES ('A', 1), ('B', 3)) t(country, value);",
    )
    .expect("the run's table");
    drop(conn);
    for (file, mark) in [("bars.yaml", "barX"), ("dots.yaml", "dot")] {
        std::fs::write(
            dir.join("panels").join(file),
            format!(
                "plot:\n  - mark: {mark}\n    data: {{ from: tiny }}\n    x: value\n    y: country\n"
            ),
        )
        .expect("the panel");
    }
    let manifest = dir.join("arcform.yaml");
    let boot = brightfield_shell::window::Boot::open(
        &manifest.to_string_lossy(),
        brightfield_protocol::layout::Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("the tiles did not open: {e}"));
    assert!(boot.panels.is_some(), "the Protocol did not open as tiles");
    scenes::Window::open(boot)
}

/// Over a Protocol's panel tiles, Chart and New chart open nothing: each is
/// greyed and its key says why rather than counting as answered.
#[test]
fn chart_over_panel_tiles_is_greyed_and_its_key_says_why() {
    use brightfield_keys::Availability;
    let mut win = panel_tiles();
    for verb in [SHOW_CHART, NEW_CHART] {
        assert!(
            matches!(
                win.app.availability_of(verb),
                Some(Availability::Missing(_))
            ),
            "{verb} reads {:?} over the tiles",
            win.app.availability_of(verb)
        );
    }
    let toasts = win.app.toasts().len();
    win.press("cmd-alt-c");
    assert!(!win.answered.contains(&SHOW_CHART), "{:?}", win.answered);
    assert!(win.app.toasts().len() > toasts, "nothing said why");
}

fn click_spine_asset(win: &mut scenes::Window, label: &str) {
    use brightfield_shell::protocol::SpineRole;
    win.expand_spine();
    let rect = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == label)
        .unwrap_or_else(|| {
            panic!(
                "no spine asset row named {label:?}: {:?}",
                win.app
                    .spine_rows()
                    .iter()
                    .map(|r| (&r.label, r.role))
                    .collect::<Vec<_>>()
            )
        })
        .rect;
    win.click(rect.center());
}

fn click_place_starting_with(win: &mut scenes::Window, prefix: &str) {
    let rect = win
        .app
        .places_drawn()
        .iter()
        .find(|p| p.label.starts_with(prefix))
        .unwrap_or_else(|| {
            panic!(
                "no open place starting with {prefix:?}: {:?}",
                win.app.places_drawn()
            )
        })
        .rect;
    win.click(rect.left_center() + egui::vec2(24.0, 0.0));
}

#[test]
fn clicking_a_saved_charts_spine_row_opens_it_over_the_held_table() {
    use brightfield_shell::protocol::SpineRole;
    let mut win = three_readers("spinerow");
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");
    let dash_d = format!("dashboard.{proto}.d");

    // Clicking the saved chart's spine row opens charts/a.yaml over prices.
    click_spine_asset(&mut win, "a");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_a.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/a.yaml")),
        "expected charts/a.yaml, got {:?}",
        win.app.chart_doc().spec_path
    );
    assert!(
        win.app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == "a")
            .is_some_and(|r| r.on_canvas.is_some()),
        "the saved chart's spine row does not carry the on-canvas bar"
    );

    // Clicking a saved dashboard that arranges `a` (no direct table edge) opens
    // dashboards/d.yaml over prices too.
    click_spine_asset(&mut win, "d");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: dash_d.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&dash_d));
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("dashboards/d.yaml")),
        "expected dashboards/d.yaml, got {:?}",
        win.app.chart_doc().spec_path
    );

    // Clicking the table's own dashboard row brings its page back.
    click_spine_asset(&mut win, "dashboard");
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
            .is_some_and(|p| p.ends_with("dashboards/d.yaml")),
        "the chart document still holds dashboards/d.yaml"
    );
}

#[test]
fn clicking_an_open_place_and_walking_places_reopens_each_saved_chart() {
    use brightfield_keys::places::{NEXT_PLACE, PREV_PLACE};
    let mut win = three_readers("chartplaces");
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");

    // Open `a` via its spine row so open places hold dashboard, grid and `a`.
    click_spine_asset(&mut win, "a");
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert_eq!(win.app.open_places().places().len(), 3);

    // Clicking the generated dashboard's open place reopens its page.
    click_place_starting_with(&mut win, "dashboard");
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

    // Clicking `a`'s open place reopens charts/a.yaml.
    click_place_starting_with(&mut win, "a");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_a.clone(),
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/a.yaml")),
        "expected charts/a.yaml, got {:?}",
        win.app.chart_doc().spec_path
    );

    // Walking places with Next/Previous Place also switches the loaded chart.
    win.press("cmd-shift-]");
    assert_eq!(win.answered, [NEXT_PLACE]);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated(),
            table: opened(),
        }
    );
    win.press("cmd-shift-[");
    assert_eq!(win.answered, [PREV_PLACE]);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert!(win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .is_some_and(|p| p.ends_with("charts/a.yaml")));
}

#[test]
fn clicking_a_saved_chart_over_another_table_moves_to_that_table_and_opens_it() {
    let mut win = scenes::two_tables(
        "otherchart",
        &[
            ("charts/a.yaml", PLOT_OVER_PRICES),
            ("charts/b.yaml", PLOT_OVER_BANDS),
        ],
    );
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");
    let chart_b = format!("chart.{proto}.b");
    let bands = format!("asset.{proto}.price_bands");

    // Starting on `prices`'s generated dashboard, click `b` (over `price_bands`).
    click_spine_asset(&mut win, "b");
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_b));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_b.clone(),
            table: bands.clone(),
        },
        "{}",
        win.said()
    );
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/b.yaml")),
        "expected charts/b.yaml, got {:?}",
        win.app.chart_doc().spec_path
    );

    // From `price_bands`, clicking `a`'s spine row moves back to `prices` and
    // opens `charts/a.yaml` rather than stopping on the generated dashboard.
    click_spine_asset(&mut win, "a");
    assert_eq!(win.app.protocol_model().table(), Some(&opened()));
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_a,
            table: opened(),
        },
        "{}",
        win.said()
    );
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/a.yaml")),
        "expected charts/a.yaml, got {:?}",
        win.app.chart_doc().spec_path
    );

    // Clicking `b`'s open place moves back to `price_bands` and opens `b`.
    click_place_starting_with(&mut win, "b");
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_b));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_b,
            table: bands,
        },
        "{}",
        win.said()
    );
    assert!(win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .is_some_and(|p| p.ends_with("charts/b.yaml")));
}

#[test]
fn clicking_a_saved_chart_with_unsaved_edits_switches_without_blocking() {
    let mut win = scenes::two_tables("unsavedclick", &[("charts/a.yaml", PLOT_OVER_PRICES)]);
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");

    click_spine_asset(&mut win, "a");
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert!(scenes::keep_a_column(&mut win), "no column was kept on a");
    assert!(win.app.has_unsaved_work());

    // Clicking the table's dashboard row over unsaved edits switches directly
    // without raising a blocking Save modal.
    click_spine_asset(&mut win, "dashboard");
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated(),
            table: opened(),
        }
    );

    // Switching back to `a`, editing it again, and clicking `dashboard`'s open
    // place also switches directly without blocking.
    click_spine_asset(&mut win, "a");
    assert!(scenes::keep_a_column(&mut win), "no column was kept on a");
    click_place_starting_with(&mut win, "dashboard");
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated(),
            table: opened(),
        }
    );
}

#[test]
fn closing_an_unsaved_chart_place_onto_another_chart_closes_without_blocking() {
    let mut win = scenes::two_tables("unsavedclose", &[("charts/a.yaml", PLOT_OVER_PRICES)]);

    click_spine_asset(&mut win, "a");
    assert_eq!(win.app.open_places().places().len(), 2);
    assert!(scenes::keep_a_column(&mut win), "no column was kept on a");

    // ⌘W closes `a`'s place directly without raising a blocking modal and
    // reopens the generated dashboard.
    win.press("cmd-w");
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.open_places().places().len(), 1);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated(),
            table: opened(),
        }
    );
}

#[test]
fn clicking_a_broken_saved_chart_says_why_once_and_stays_on_the_held_view() {
    let broken = "plot:\n  - mark: nonexistentMark\n    data: { from: prices }\n    x: price\n";
    let mut win = scenes::two_tables("brokenchart", &[("charts/broken.yaml", broken)]);
    let before = win.app.canvas_holds().clone();
    let toasts_before = win.app.toasts().len();

    click_spine_asset(&mut win, "broken");
    let toasts_after = win.app.toasts().len();
    assert!(
        toasts_after > toasts_before,
        "clicking a broken chart pushed no error toast"
    );
    assert!(
        win.drawn
            .iter()
            .any(|(_, text)| text.contains("Could not display broken")),
        "expected error toast text, drew: {:?}",
        win.drawn.iter().map(|(_, t)| t).collect::<Vec<_>>()
    );
    assert_eq!(win.app.canvas_holds(), &before);
    assert_eq!(win.app.protocol_model().held_chart(), Some(&generated()));

    // Subsequent frames do not retry the broken chart or spam error toasts.
    win.settle();
    win.settle();
    assert_eq!(
        win.app.toasts().len(),
        toasts_after,
        "broken chart retried on later frames"
    );
}

#[test]
fn clicking_a_saved_chart_over_another_table_from_an_edited_draft_opens_without_blocking() {
    let mut win = scenes::two_tables("drafttoother", &[("charts/b.yaml", PLOT_OVER_BANDS)]);
    let proto = win.app.protocol_model().protocol.clone();
    let chart_b = format!("chart.{proto}.b");
    let bands = format!("asset.{proto}.price_bands");

    // Start a draft over `prices` and pick a suggestion so the draft holds work.
    win.press("cmd-alt-n");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft { table: opened() }
    );
    key(&mut win, egui::Key::Enter);
    assert!(win.app.has_unsaved_work());

    // Clicking `b` (over `price_bands`) moves to `price_bands` and opens `b`
    // directly without raising a blocking Save modal.
    click_spine_asset(&mut win, "b");
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_b));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_b,
            table: bands,
        },
        "{}",
        win.said()
    );
    assert!(win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .is_some_and(|p| p.ends_with("charts/b.yaml")));
}

#[test]
fn clicking_a_multi_table_dashboard_keeps_the_held_table_when_it_reads_it() {
    let mut win = scenes::two_tables(
        "multitable",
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
    let bands = format!("asset.{proto}.price_bands");

    // Move to `price_bands` first via its saved chart `b`.
    click_spine_asset(&mut win, "b");
    assert_eq!(win.app.protocol_model().table(), Some(&bands));

    // Clicking `both` (which reads both `prices` and `price_bands`) opens it
    // over the already-held `price_bands` without moving back to `prices`.
    click_spine_asset(&mut win, "both");
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(win.app.protocol_model().held_chart(), Some(&both));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: both,
            table: bands,
        },
        "{}",
        win.said()
    );
    assert!(win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .is_some_and(|p| p.ends_with("dashboards/both.yaml")));
    assert_eq!(win.app.chart_doc().composed.plots.len(), 2);
}

#[test]
fn clicking_a_saved_chart_row_without_a_source_selects_it_without_mismatching_canvas() {
    use brightfield_protocol::chart_file::{ChartFile, ChartFileKind};
    let dir = scenes::scratch()
        .join("input")
        .join(format!("nosource-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n30,3\n").expect("the table");
    let mut boot =
        brightfield_shell::window::Boot::data_file(&dir.join("prices.csv").to_string_lossy())
            .expect("the file opens");
    boot.protocol.add_chart_files(&[ChartFile {
        kind: ChartFileKind::Chart,
        name: "a".to_string(),
        reads: vec!["prices".to_string()],
        names: Vec::new(),
    }]);
    // Without a source folder, the window cannot open saved chart files.
    boot.protocol.source = None;
    let mut win = scenes::Window::open(boot);
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");
    let before_holds = win.app.canvas_holds().clone();
    let before_held = win.app.protocol_model().held_chart().cloned();

    assert!(
        !win.app
            .protocol_model()
            .row_pages()
            .iter()
            .any(|(page, _)| page == &chart_a),
        "unopenable saved chart must not be offered as a page row"
    );

    click_spine_asset(&mut win, "a");
    assert_eq!(win.app.canvas_holds(), &before_holds);
    assert_eq!(win.app.protocol_model().held_chart(), before_held.as_ref());
    assert_eq!(win.app.protocol_model().selected(), Some(&chart_a));
}
