//! **A hand-written chart opens with its table's columns on its shelf.**
//!
//! A chart or a dashboard an agent or a person wrote in a Protocol names a table
//! Brightfield did not profile as it opened. A cell of the shelf still
//! lists that table's columns, and colours the file gives a column of names are
//! drawn, so the colour cell carries no warning for them. Each test opens the
//! chart in a window, since the settings rows' own tests build the rows with no
//! window around them.

use brightfield_protocol::layout::Flow;
use brightfield_shell::app::CHART;
use brightfield_shell::shelf::SCHEME_ROW;
use brightfield_shell::starts;
use brightfield_shell::window::Boot;
use brightfield_workbench::channel::ShelfChannel;
use brightfield_workbench::PaneKey;

use crate::support::{scenes, shipped_protocol};

/// The window the bundled start `id` opens, run over its offline copy.
fn start(id: &str) -> scenes::Window {
    scenes::scratch();
    let start = starts::find(id).expect("a bundled start");
    scenes::Window::open(shipped_protocol::boot_offline(start).expect("the start opens"))
}

/// Open the list of the cell `key` opens on the hero's shelf, from the pane.
fn open_cell(win: &mut scenes::Window, key: &'static str, channel: ShelfChannel) {
    assert!(
        win.app.shelf_drawn().is_some(),
        "the chart drew no shelf: {}",
        win.said()
    );
    assert!(win.app.focus_pane(PaneKey::new(CHART)));
    win.settle();
    win.press("e");
    win.press(key);
    win.settle();
    assert_eq!(
        win.app.protocol_model().column_list().map(|l| l.channel()),
        Some(channel),
        "`{key}` opened its cell's list"
    );
}

/// The columns the open list offers, in the order it lists them.
fn listed(win: &scenes::Window) -> Vec<String> {
    win.app
        .protocol_model()
        .column_list()
        .expect("a list is open")
        .display()
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[track_caller]
fn lists(win: &scenes::Window, columns: &[&str]) {
    let listed = listed(win);
    for column in columns {
        assert!(
            listed.iter().any(|c| c == column),
            "the shelf does not list {column:?}: {listed:?}"
        );
    }
}

/// The colour cell shows no warning, and its scheme row reads the file's own
/// colours: custom, set, and muted with the reason it takes no scheme.
#[track_caller]
fn colours_of_names_do_not_warn(win: &mut scenes::Window) {
    let drawn = win.app.shelf_drawn().expect("the shelf is drawn");
    assert_eq!(
        drawn.warnings,
        vec![None; drawn.cells.len()],
        "a cell warns of a chart that is drawn as its file asks"
    );
    open_cell(win, "c", ShelfChannel::Colour);
    let list = win.app.protocol_model().column_list().expect("open");
    let scheme = list
        .settings()
        .iter()
        .find(|row| row.name == SCHEME_ROW)
        .expect("colour has a scheme row");
    assert_eq!((scheme.value.as_str(), scheme.set), ("custom", true));
    assert_eq!(
        scheme.reason.as_deref(),
        Some(
            "The chart's file sets the colours of these names, and the chart shelf leaves \
             them as written"
        )
    );
    assert!(!scheme.warns());
}

/// Palmer Penguins' dashboard, as it opens and again after its table's grid
/// has been on the canvas, when the window holds the table the chart reads.
#[test]
fn a_bundled_dashboard_lists_its_columns_as_it_opens_and_after_its_grid() {
    const COLUMNS: [&str; 3] = ["bill_length_mm", "bill_depth_mm", "species"];
    let mut win = start(starts::PALMER_PENGUINS);
    colours_of_names_do_not_warn(&mut win);
    lists(&win, &COLUMNS);
    // Out of the list, then out of the band: a third would leave the dashboard.
    win.key(egui::Key::Escape);
    win.key(egui::Key::Escape);
    let selected = |win: &scenes::Window| win.app.panel_tiles().and_then(|t| t.selected());
    assert_eq!(selected(&win), Some(0), "the dashboard is still open");

    scenes::click_grid_under(&mut win, "penguins");
    assert!(
        win.app.protocol_model().table().is_some(),
        "the window holds the table: {}",
        win.said()
    );
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert_eq!(selected(&win), Some(0), "the dashboard comes back");
    open_cell(&mut win, "x", ShelfChannel::X);
    lists(&win, &COLUMNS);
}

#[test]
fn the_retail_dashboard_opens_with_its_columns_and_no_warning() {
    let mut win = start(starts::ONLINE_RETAIL);
    colours_of_names_do_not_warn(&mut win);
    lists(&win, &["month_number", "customer", "country"]);
}

/// A chart someone wrote in `charts/` of a Protocol that has run, opened from its
/// row in the spine: the window holds the table it reads.
#[test]
fn a_hand_written_protocols_saved_chart_lists_its_columns() {
    let dir = scenes::scratch().join("input").join("hand-written-shelf");
    std::fs::create_dir_all(dir.join("models")).expect("a folder");
    std::fs::create_dir_all(dir.join("charts")).expect("a folder");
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
    duckdb::Connection::open(dir.join("local.duckdb"))
        .expect("the database")
        .execute_batch(
            "CREATE TABLE tiny AS SELECT * FROM (VALUES ('A', 1), ('B', 3)) t(country, value);",
        )
        .expect("the run's table");
    std::fs::write(
        dir.join("charts/dots.yaml"),
        "plot:\n  - mark: dot\n    data: { from: tiny }\n    x: value\n    y: value\n    \
         fill: country\ncolorDomain: [A, B]\ncolorRange: [\"#0083c4\", \"#cca124\"]\n",
    )
    .expect("the chart");
    let boot = Boot::open(
        &dir.join("arcform.yaml").to_string_lossy(),
        Flow::Vertical,
        None,
    )
    .unwrap_or_else(|e| panic!("the Protocol opens: {e}"));
    let mut win = scenes::Window::open(boot);
    scenes::click_grid_under(&mut win, "dots");
    assert!(
        win.app.protocol_model().held_chart().is_some(),
        "the chart is on the canvas: {}",
        win.said()
    );
    colours_of_names_do_not_warn(&mut win);
    assert_eq!(listed(&win), ["country", "value"]);
}
