//! **The window moves to the node in focus**: Grid over a table or view the
//! window does not hold makes that node the held one, its rows read from the
//! Protocol's last run, while the spine, the selection, the open places and
//! the split stay as the analyst left them.

use crate::support::scenes;

use std::path::{Path, PathBuf};

use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::spine::Place;
use brightfield_shell::window::{Boot, CanvasHolds};

/// The table the file opens as, and the second table the Protocol's last run
/// made, each as the graph spells it.
const OPENED: &str = "asset.prices.prices";
const BANDS: &str = "asset.prices.price_bands";
/// The cell only the second table holds.
const BANDS_CELL: &str = "7001";

/// A folder holding the data file, a manifest naming the database a run left,
/// and that database, with both tables in it. Each of `files` is written too,
/// with `{dir}` in its text spelling the folder.
fn ran_folder(stem: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("move-{stem}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    // `beds` skips a number: 1, 2, 3 would number the rows and be omitted,
    // leaving the table with one tile and no stacked generated dashboard.
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n30,4\n").expect("the table");
    std::fs::write(dir.join("arcform.yaml"), "name: prices\ndb: local.duckdb\n")
        .expect("the manifest");
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch(
        "CREATE TABLE prices AS SELECT * FROM (VALUES (10, 1), (20, 2), (30, 4)) t(price, beds);
         CREATE TABLE price_bands AS SELECT * FROM (VALUES ('low', 7001), ('high', 7002)) t(band, total);",
    )
    .expect("the run's tables");
    drop(conn);
    for (rel, text) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        let text = text.replace("{dir}", &dir.to_string_lossy());
        std::fs::write(path, text).expect("the file writes");
    }
    dir
}

/// A boot over `dir`'s data file whose Protocol has a second table, `bands`
/// making `price_bands`, with the chart and dashboard files of the folder hung
/// on its graph after the held table's own dashboard.
fn boot_over(dir: &Path) -> Boot {
    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let manifest = "name: prices\n\
                    engine: duckdb\n\
                    steps:\n  \
                    - name: load\n    \
                    sql: models/load.sql\n    \
                    depends_on:\n      \
                    - './prices.csv'\n    \
                    produces:\n      \
                    - prices\n  \
                    - name: bands\n    \
                    sql: models/bands.sql\n    \
                    produces:\n      \
                    - price_bands\n";
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
        ),
        (
            "models/bands.sql",
            "CREATE OR REPLACE TABLE price_bands AS SELECT 'low' AS band, 7001 AS total;\n",
        ),
    ];
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the two-table manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    assert_eq!(table, OPENED);
    inputs.hold_table(table);
    inputs.add_chart_files(&brightfield_shell::chart_files::chart_files_in(
        dir,
        Some("prices"),
    ));
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    boot
}

fn open(stem: &str, files: &[(&str, &str)]) -> scenes::Window {
    let dir = ran_folder(stem, files);
    let mut win = scenes::Window::open(boot_over(&dir));
    win.expand_spine();
    win
}

/// Click the asset row labelled `node` to open its grid.
fn click_grid_under(win: &mut scenes::Window, node: &str) {
    win.expand_spine();
    let rows = win.app.spine_rows().to_vec();
    let asset = rows
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == node)
        .unwrap_or_else(|| panic!("the rail drew no asset row labelled {node:?}"));
    win.click(asset.rect.center());
}

fn drawn(win: &scenes::Window) -> Vec<String> {
    win.drawn.iter().map(|(_, text)| text.clone()).collect()
}

fn generated_dashboard() -> String {
    brightfield_protocol::graph::generated_dashboard_id(&OPENED.to_string())
}

#[test]
fn grid_over_a_run_view_lists_its_rows() {
    let mut win = open("rows", &[]);
    assert!(
        !drawn(&win).iter().any(|t| t == BANDS_CELL),
        "the second table's rows were drawn before any move"
    );
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS),
        "the window did not move to the second table: {}",
        win.said()
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::View {
            node: BANDS.to_string(),
            view: NodeView::Grid,
        }
    );
    let texts = drawn(&win);
    assert!(
        texts.iter().any(|t| t == BANDS_CELL),
        "the second table's grid drew none of its rows: {texts:?}"
    );
    assert!(
        !texts.contains(&brightfield_shell::window::unheld_grid_headline(
            "price_bands"
        )),
        "the second table's grid still says it has no rows"
    );
    assert!(
        !texts.iter().any(|t| t == "30"),
        "the second table's grid drew the opened table's rows"
    );
}

/// The folder of [`ran_folder`], with the second table made again in the shape
/// of a failed-rows table: lineage columns, and two columns that hold one value
/// each, so that no column of it gets a chart.
fn open_with_nothing_to_chart(stem: &str) -> scenes::Window {
    let dir = ran_folder(stem, &[]);
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch(
        "CREATE OR REPLACE TABLE price_bands AS
         SELECT 'prices.csv' AS __source_file, range + 7001 AS __source_row,
                'beds' AS \"column\", 'NA' AS value
         FROM range(6);",
    )
    .expect("the failed-rows table");
    drop(conn);
    let mut win = scenes::Window::open(boot_over(&dir));
    win.expand_spine();
    win
}

/// A run's table keeps its stored order in the grid when no column of it can be
/// charted: `kind` holds one value and `id` numbers the rows, highest first.
#[test]
fn a_table_with_no_column_to_chart_lists_its_rows_in_stored_order() {
    let dir = ran_folder("no-chart-order", &[]);
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch(
        "CREATE OR REPLACE TABLE price_bands AS
         SELECT 'beds' AS kind, range + 7001 AS id FROM range(6) ORDER BY id DESC;",
    )
    .expect("the sorted table");
    drop(conn);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(
        win.app.chart_doc().has_no_charts(),
        "a column of the table got a chart"
    );
    let mut ids: Vec<(f32, String)> = win
        .drawn
        .iter()
        .map(|(at, text)| (at.top(), text.replace(',', "")))
        .filter(|(_, text)| text.len() == 4 && text.starts_with("700"))
        .collect();
    ids.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ids: Vec<&str> = ids.iter().map(|(_, text)| text.as_str()).collect();
    assert!(
        ids.ends_with(&["7006", "7005", "7004", "7003", "7002", "7001"]),
        "{ids:?}"
    );
}

#[test]
fn a_table_with_no_column_to_chart_still_lists_its_rows() {
    let mut win = open_with_nothing_to_chart("no-chart");
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS),
        "the window did not move to the table: {}",
        win.said()
    );
    let seen = drawn(&win);
    // The grid shows lineage columns only of a table named `*__failed`, so
    // each row reads as its two other cells.
    for cell in ["beds", "NA"] {
        let rows = seen.iter().filter(|t| *t == cell).count();
        assert_eq!(rows, 6, "not every row shows {cell}: {seen:?}");
    }
    assert!(
        !seen.iter().any(|t| t.contains("No rows for")),
        "the grid still refuses the rows: {seen:?}"
    );
    assert_eq!(
        win.said(),
        "",
        "a banner was raised over a table that opened"
    );

    // And back: the opened table's dashboard is drawn as it was.
    click_grid_under(&mut win, "prices");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(OPENED)
    );
    assert_eq!(win.app.chart_doc().stacked_tiles(), Some(1));
}

#[test]
fn moving_to_another_node_adds_no_dashboard_to_it() {
    let mut win = open("nodash", &[]);
    let dashboards = |win: &scenes::Window| {
        win.app
            .protocol_model()
            .spine()
            .iter()
            .filter(|r| r.kind == "dashboard")
            .count()
    };
    let before = dashboards(&win);
    click_grid_under(&mut win, "price_bands");
    let model = win.app.protocol_model();
    assert_eq!(model.table().map(String::as_str), Some(BANDS));
    assert!(
        model.charts_reading(&BANDS.to_string()).is_empty(),
        "a move gave the node a dashboard: {:?}",
        model.charts_reading(&BANDS.to_string())
    );
    assert_eq!(
        model.held_chart(),
        None,
        "the window holds no chart of the node"
    );
    assert_eq!(model.dashboard(), None);
    assert_eq!(dashboards(&win), before, "the spine's dashboards changed");
}

#[test]
fn moving_back_to_the_opened_table_brings_back_its_generated_dashboard() {
    // A dashboard saved in the folder that reads the opened table, beside the
    // one Brightfield generates for it.
    let overview = "plot:\n  - mark: rectY\n    data: { from: prices }\n    x: price\n";
    let mut win = open("back", &[("dashboards/overview.yaml", overview)]);
    let opened = OPENED.to_string();
    let proto = win.app.protocol_model().protocol.clone();
    let saved = format!("dashboard.{proto}.overview");
    assert_eq!(
        win.app.protocol_model().charts_reading(&opened),
        [generated_dashboard(), saved.clone()],
        "the folder's dashboard kept the generated one from being added"
    );

    click_grid_under(&mut win, "price_bands");
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    assert_eq!(win.app.opened_as().map(String::as_str), Some(OPENED));

    click_grid_under(&mut win, "prices");
    let model = win.app.protocol_model();
    assert_eq!(model.table().map(String::as_str), Some(OPENED));
    assert_eq!(model.dashboard(), Some(&generated_dashboard()));
    assert_eq!(model.held_chart(), Some(&generated_dashboard()));
    assert_eq!(
        model.charts_reading(&opened),
        [generated_dashboard(), saved],
        "the round trip changed what reads the opened table"
    );
    assert_eq!(win.app.chart_reading(&opened), Some(generated_dashboard()));
    assert!(
        win.app.chart_doc().stacked_tiles().is_some(),
        "the chart document does not hold the generated dashboard again"
    );
    assert!(
        drawn(&win).iter().any(|t| t == "30"),
        "the opened table's grid drew none of its rows"
    );

    // Chart is offered over it again. Two charts read it, so Chart asks
    // which, the generated dashboard first, and Enter puts it on the canvas.
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    win.frame(egui::Modifiers::NONE, vec![scenes::press(egui::Key::Enter)]);
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated_dashboard(),
            table: opened,
        }
    );
}

#[test]
fn moving_back_reads_the_saved_chart_of_the_opened_table() {
    // As Save writes it: the table read as `opened`, from the data file.
    let saved = "data:\n  opened:\n    file: '{dir}/prices.csv'\n\
                 plot:\n  - mark: rectY\n    data: { from: opened }\n    x: beds\n";
    let mut win = open("savedback", &[("dashboards/prices.yaml", saved)]);
    click_grid_under(&mut win, "price_bands");
    click_grid_under(&mut win, "prices");
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the chart document names its file");
    assert!(
        spec.ends_with("dashboards/prices.yaml"),
        "moving back did not read the saved chart: {}; {}",
        spec.display(),
        win.said()
    );
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&generated_dashboard())
    );
}

#[test]
fn the_spine_and_the_selection_survive_a_move() {
    let mut win = open("spine", &[]);
    let labels = |win: &scenes::Window| {
        win.app
            .protocol_model()
            .spine()
            .into_iter()
            .map(|row| (row.label, row.kind))
            .collect::<Vec<_>>()
    };
    let before = labels(&win);
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .expect("the second table's row")
        .rect;
    win.click(row.center());
    let selected = win.app.protocol_model().selected().cloned();
    assert!(selected.is_some(), "the click selected nothing");

    click_grid_under(&mut win, "price_bands");
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    assert_eq!(labels(&win), before, "the spine changed with the move");
    assert_eq!(
        win.app.protocol_model().selected().cloned(),
        selected,
        "the move lost the selection"
    );
}

#[test]
fn the_places_and_the_split_survive_a_move() {
    let mut win = open("places", &[]);
    let chart = Place::Chart {
        node: generated_dashboard(),
        table: OPENED.to_string(),
    };
    assert_eq!(win.app.open_places().places(), std::slice::from_ref(&chart));
    // The split closed, which a document arriving would open again.
    win.press("cmd-\\");
    assert!(!win.app.split_is_open(), "the split did not close");

    click_grid_under(&mut win, "price_bands");
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    assert_eq!(
        win.app.open_places().places(),
        [chart, Place::Grid(BANDS.to_string())],
        "the move closed a place"
    );
    assert!(
        !win.app.places_drawn().is_empty(),
        "the places are no longer drawn"
    );
    assert!(!win.app.split_is_open(), "the move opened the split again");

    // The chart's place leads back to the opened table, on its dashboard.
    let tab = win
        .app
        .places_drawn()
        .iter()
        .find(|p| p.label.starts_with("dashboard"))
        .unwrap_or_else(|| panic!("no dashboard tab: {:?}", win.app.places_drawn()))
        .rect;
    win.click(tab.center());
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(OPENED)
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated_dashboard(),
            table: OPENED.to_string(),
        }
    );
}

#[test]
fn a_move_with_unsaved_work_switches_without_blocking() {
    let mut win = open("unsaved", &[]);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("price".into()),
        });
    assert!(win.app.has_unsaved_work(), "the order is unsaved");
    win.settle();

    click_grid_under(&mut win, "price_bands");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS),
        "internal navigation did not move directly to price_bands"
    );
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
}

#[test]
fn the_opened_tables_dashboard_row_moves_back_after_a_move() {
    let mut win = open("dashrow", &[]);
    click_grid_under(&mut win, "price_bands");
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "dashboard")
        .expect("the opened table's dashboard row")
        .rect;
    win.click(row.center());
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(OPENED),
        "the dashboard row did not move the window back: {}",
        win.said()
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: generated_dashboard(),
            table: OPENED.to_string(),
        }
    );
    assert!(win.app.chart_doc().stacked_tiles().is_some());
}

#[test]
fn save_while_moved_writes_no_chart_for_the_opened_table() {
    let dir = ran_folder("savemoved", &[]);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    assert!(!win.app.has_unsaved_work());
    // Called directly: with nothing unsaved the window's own Save is greyed and would not run.
    let ctx = win.ctx.clone();
    let saved = win.app.save_protocol(&ctx);
    assert!(matches!(saved, Some(Ok(_))), "the save ran: {saved:?}");
    assert!(
        !dir.join("dashboards/prices.yaml").exists(),
        "Save wrote the moved node's chart as the opened table's"
    );
}

#[test]
fn rows_read_again_after_a_run_show_what_it_made() {
    let dir = ran_folder("reread", &[]);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    assert!(drawn(&win).iter().any(|t| t == BANDS_CELL));
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch("UPDATE price_bands SET total = 8001 WHERE band = 'low';")
        .expect("the run's new rows");
    drop(conn);
    win.app.read_moved_rows_again();
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    let texts = drawn(&win);
    assert!(
        texts.iter().any(|t| t == "8001"),
        "the grid did not draw the run's new value: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t == BANDS_CELL),
        "the old rows stayed"
    );
}

/// The YAML editor holds the opened table's generated file. Over another table no chart in the
/// window is drawn from that file, so text saved into it would be lost: the editor lets it go, with
/// a new chart over that table and without.
#[test]
fn the_editor_lets_go_of_the_opened_tables_generated_file_after_a_move() {
    use brightfield_workbench::{arrangement::LEDGER_RAIL, PaneKey};
    let show_the_editor = |win: &mut scenes::Window| {
        assert!(win
            .app
            .focus_pane(PaneKey::new(brightfield_shell::editor::EDITOR)));
        win.settle();
    };
    let mut win = open("editor-lets-go", &[]);
    let tab = win
        .app
        .rail_name_rect(LEDGER_RAIL, 3)
        .expect("the ledger rail drew its editor tab")
        .center();
    win.click(tab);
    show_the_editor(&mut win);
    assert!(
        win.app.chart_doc().editor_drawn().is_some(),
        "the editor shows the opened table's generated chart"
    );

    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    show_the_editor(&mut win);
    assert_eq!(win.app.chart_doc().editor_drawn(), None, "over the table");
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains("No chart file open")),
        "the empty editor says why it is empty: {:?}",
        win.drawn
    );

    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &BANDS.to_string()),
        "{}",
        win.said()
    );
    show_the_editor(&mut win);
    assert_eq!(win.app.chart_doc().editor_drawn(), None, "under a draft");
}

#[test]
fn a_draft_over_a_moved_node_takes_the_nodes_own_columns() {
    use brightfield_workbench::channel::ShelfChannel;
    let mut win = open("draft", &[]);
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &BANDS.to_string()),
        "no draft over the moved node: {}",
        win.said()
    );
    win.settle();
    // `total` is a column of the moved-to table that the opened one lacks:
    // put on x through the band's list.
    let cell = win.app.shelf_drawn().expect("the band drew").cells[ShelfChannel::X.index()];
    win.click(cell.center());
    let row = win
        .app
        .shelf_card_drawn()
        .expect("the open cell hung its list as a card")
        .list
        .rows
        .iter()
        .find(|r| r.column == "total")
        .unwrap_or_else(|| panic!("the card drew no row for total"))
        .rect;
    win.click(row.center());
    assert_eq!(
        win.app
            .shelf_band()
            .expect("the band is drawn")
            .channels()
            .says(ShelfChannel::X)
            .0,
        "total",
        "the shelf refused the moved node's own column: {}",
        win.said()
    );
    assert!(win.app.draft().is_some_and(|d| d.picked));
}

/// A saved chart that reads the second table only.
const PLOT_OVER_BANDS: &str =
    "plot:\n  - mark: dot\n    data: { from: price_bands }\n    x: total\n    y: band\n";

#[test]
fn a_saved_chart_over_a_moved_node_stays_when_its_rows_are_read_again() {
    let dir = ran_folder("rereadchart", &[("charts/bands.yaml", PLOT_OVER_BANDS)]);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
    let proto = win.app.protocol_model().protocol.clone();
    let chart = format!("chart.{proto}.bands");
    // The one chart that reads the node opens on Chart, with no sheet.
    win.press("cmd-alt-c");
    win.settle();
    let shown = CanvasHolds::Dashboard {
        node: chart.clone(),
        table: BANDS.to_string(),
    };
    assert_eq!(win.app.canvas_holds(), &shown, "{}", win.said());
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart));
    win.app.read_moved_rows_again();
    win.settle();
    assert_eq!(win.app.canvas_holds(), &shown, "{}", win.said());
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&chart),
        "the saved chart was let go"
    );
    assert!(
        win.app
            .chart_doc()
            .spec_path
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/bands.yaml")),
        "the chart document no longer holds the saved chart"
    );
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
}

/// Make `price_bands` in `dir`'s database with `rows` rows, as a run would: enough of them to have
/// a chart of their own.
fn make_bands(dir: &Path, rows: usize) {
    let conn = duckdb::Connection::open(dir.join("local.duckdb")).expect("the database");
    conn.execute_batch(&format!(
        "CREATE OR REPLACE TABLE price_bands AS
         SELECT CASE WHEN i % 2 = 0 THEN 'low' ELSE 'high' END AS band, 7001 + i * i AS total
         FROM range({rows}) t(i);"
    ))
    .expect("the run's table");
}

/// How many rows the held table's `total` was measured over.
fn total_rows(win: &scenes::Window) -> u64 {
    let columns = win.app.protocol_model().columns();
    let total = columns.iter().find(|c| c.column == "total");
    total.expect("the column").rows
}

/// A run's rows go under a saved chart over a table the window moved to, and under a filter on
/// that table.
#[test]
fn a_moved_nodes_chart_and_filter_go_over_the_rows_a_run_made() {
    let dir = ran_folder("rereadnew", &[("charts/bands.yaml", PLOT_OVER_BANDS)]);
    make_bands(&dir, 20);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(total_rows(&win), 20);
    let toggled = (win.app.chart_doc_mut()).toggle_explorer_value("band", Some("low".to_string()));
    assert!(toggled, "{}", win.said());
    win.settle();
    let filter = win.app.chart_doc().explorer_filter().clone();
    make_bands(&dir, 30);
    win.app.read_moved_rows_again();
    win.settle();
    assert_eq!(total_rows(&win), 30, "{}", win.said());
    assert_eq!(win.app.chart_doc().explorer_filter(), &filter);

    let dir = ran_folder("rereadnewchart", &[("charts/bands.yaml", PLOT_OVER_BANDS)]);
    make_bands(&dir, 20);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    let held = win.app.protocol_model().held_chart().cloned();
    make_bands(&dir, 30);
    win.app.read_moved_rows_again();
    win.settle();
    assert_eq!(total_rows(&win), 30, "{}", win.said());
    assert_eq!(win.app.protocol_model().held_chart().cloned(), held);
    let shown = win.app.chart_doc().spec_path.clone();
    assert!(
        shown.is_some_and(|p| p.ends_with("charts/bands.yaml")),
        "the saved chart was let go"
    );
}

/// Rows selected on a chart of a table the window moved to keep the earlier rows, and a banner
/// says so.
#[test]
fn rows_selected_over_a_moved_node_keep_the_earlier_rows() {
    use brightfield_engine::{coordinator::Interaction, SqlPredicate};
    let dir = ran_folder("rereadselected", &[]);
    make_bands(&dir, 20);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    let name = live.rows_selection().expect("the rows' selection");
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name,
            contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
            predicate: SqlPredicate::Expr("total = 7001".to_string()),
        }));
    win.settle();
    make_bands(&dir, 30);
    win.app.read_moved_rows_again();
    win.settle();
    let said = win.said();
    assert!(
        said.contains("price_bands shows rows from before"),
        "{said}"
    );
    assert_eq!(total_rows(&win), 20, "{said}");
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    assert!(live.rows_selected_on_a_chart(), "the selection went");
}

#[test]
fn a_mark_on_a_moved_nodes_row_is_that_tables_beside_its_chart_too() {
    use brightfield_shell::row_marks::{Mark, MARKS_FILE};
    let dir = ran_folder("movedmarks", &[("charts/bands.yaml", PLOT_OVER_BANDS)]);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    win.press("2");
    win.settle();
    let folder = win.app.held_protocol_dir().expect("a Protocol's folder");
    let saved = std::fs::read_to_string(folder.join(MARKS_FILE))
        .unwrap_or_else(|e| panic!("the mark is not saved: {e}: {}", win.said()));
    assert!(saved.contains("price_bands,flagged,"), "{saved}");

    win.press("cmd-alt-c");
    win.settle();
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::Dashboard { .. }
    ));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !win.app.chart_doc().row_marks().counted() {
        assert!(std::time::Instant::now() < until, "the count never landed");
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let marks = win.app.chart_doc().row_marks();
    assert_eq!(marks.counts().of(Some(Mark::Flagged)), 1);
}

/// A chart over two tables, whose first mark reads the opened one.
const PLOT_OVER_BOTH: &str = "plot:\n  \
    - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n  \
    - mark: dot\n    data: { from: price_bands }\n    x: total\n    y: total\n";

#[test]
fn a_mark_beside_a_chart_of_two_tables_is_the_one_its_rows_are_from() {
    use brightfield_shell::row_marks::{Mark, MARKS_FILE};
    let dir = ran_folder("twotablemarks", &[("charts/both.yaml", PLOT_OVER_BOTH)]);
    let mut win = scenes::Window::open(boot_over(&dir));
    click_grid_under(&mut win, "price_bands");
    win.settle();
    let chart = format!("chart.{}.both", win.app.protocol_model().protocol);
    win.press("cmd-alt-c");
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart,
            table: BANDS.to_string()
        },
        "{}",
        win.said()
    );
    if win.app.split_partner().is_none() {
        win.choose("split-canvas");
        win.settle();
    }
    assert!(scenes::click_a_grid_cell(&mut win), "no cell took a click");
    let doc = win.app.chart_doc_mut();
    doc.mark_cursor_row(Mark::Flagged)
        .expect("the row is marked");
    let folder = win.app.held_protocol_dir().expect("a Protocol's folder");
    let saved = std::fs::read_to_string(folder.join(MARKS_FILE)).expect("the marks file");
    assert!(saved.contains("\nprices,flagged,"), "{saved}");
}

#[test]
fn an_untouched_draft_over_a_moved_node_stays_when_its_rows_are_read_again() {
    let mut win = open("rereaddraft", &[]);
    click_grid_under(&mut win, "price_bands");
    win.settle();
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &BANDS.to_string()),
        "no draft over the moved node: {}",
        win.said()
    );
    win.settle();
    let shown = win.app.canvas_holds().clone();
    assert_eq!(
        shown,
        CanvasHolds::Draft {
            table: BANDS.to_string()
        }
    );
    let held = win.app.protocol_model().held_chart().cloned();
    assert!(win.app.draft().is_some_and(|d| !d.picked));
    win.app.read_moved_rows_again();
    win.settle();
    assert_eq!(win.app.canvas_holds(), &shown, "{}", win.said());
    assert!(win.app.draft().is_some(), "the draft was dropped");
    assert_eq!(win.app.protocol_model().held_chart().cloned(), held);
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS)
    );
}

/// What the grid's header band says of `column`: its rows and minimum.
fn band(win: &scenes::Window, column: &str) -> (u64, String) {
    let facts = win.app.chart_doc().grid_band_facts();
    let column = facts.get(column).expect("the band describes the column");
    (column.rows, column.min.clone().expect("a minimum"))
}

/// Frames until the grid's band has measured the rows its `where` keeps.
fn await_band(win: &mut scenes::Window) {
    let started = std::time::Instant::now();
    while win.app.grid_rows_profile_under_way()
        || (win.app.chart_doc().grid_view().condition.is_some()
            && win.app.chart_doc().grid_band_condition().is_none())
    {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the band's read of the filtered rows did not finish: {}",
            win.said()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(vec![Vec::new()]);
    }
    win.settle();
}

/// **After a move, the header band follows the grid's `where` over the
/// moved-to node's rows**: the condition is measured over the copy of that
/// node's rows the grid reads, not the file the Protocol opened, and with the
/// condition gone the band describes the node's whole table again.
#[test]
fn the_header_band_follows_a_where_after_a_move() {
    let mut win = open("band", &[]);
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some(BANDS),
        "the window did not move to the second table: {}",
        win.said()
    );
    assert_eq!(band(&win, "total"), (2, "7001".to_string()));

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("total > 7001".to_string()),
            order: None,
        });
    await_band(&mut win);
    assert_eq!(
        win.app.chart_doc().grid_band_condition(),
        Some("total > 7001"),
        "the band was not measured under the condition after the move: {}",
        win.said()
    );
    assert_eq!(
        band(&win, "total"),
        (1, "7002".to_string()),
        "the band counts the moved-to node's rows the condition keeps"
    );
    assert_eq!(
        win.app
            .chart_doc()
            .grid_band_facts()
            .get("band")
            .expect("the band column")
            .rows,
        1,
        "a column the condition does not name is measured over the same rows"
    );

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    assert_eq!(win.app.chart_doc().grid_band_condition(), None);
    assert_eq!(band(&win, "total"), (2, "7001".to_string()));
}
