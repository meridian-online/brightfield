//! **A click on a SQL step, in the spine or in the Steps sheet, picks the step
//! and opens `StepPane` on the canvas.**
//!
//! Clicking a step row in the List spine or a row in the Steps sheet picks that
//! step exclusively (`Pick::Step`) and opens `CanvasHolds::Step`. Clicking a
//! table row in the spine opens that table's Grid, with the Console Editor
//! showing its producing step's SQL.
//!
//! The Protocol is [`scenes::two_tables`]: `load` makes `prices` from the data
//! file and `bands` makes `price_bands`, each from a `sql:` file in `models/`
//! that the folder holds, as a Protocol written by hand keeps them.

use crate::support::scenes;

use brightfield_shell::protocol::{NodeView, SpineRole};
use brightfield_shell::window::CanvasHolds;

/// What `models/bands.sql` holds.
const BANDS_SQL: &str =
    "CREATE OR REPLACE TABLE price_bands AS SELECT 'low' AS band, 7001 AS total;\n";

/// The manifest the folder holds, naming each step's `sql:` file.
const MANIFEST: &str = "name: prices\n\
                        engine: duckdb\n\
                        db: local.duckdb\n\
                        steps:\n  \
                        - name: load\n    \
                        sql: models/load.sql\n    \
                        produces:\n      \
                        - prices\n  \
                        - name: bands\n    \
                        sql: models/bands.sql\n    \
                        produces:\n      \
                        - price_bands\n";

/// The two-table Protocol, with its manifest and its steps' files in its folder.
fn protocol(stem: &str) -> scenes::Window {
    scenes::two_tables(
        stem,
        &[
            ("arcform.yaml", MANIFEST),
            (
                "models/load.sql",
                "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
            ),
            ("models/bands.sql", BANDS_SQL),
        ],
    )
}

/// Whether the canvas holds `price_bands`'s grid.
fn holds_the_bands_grid(win: &scenes::Window) -> bool {
    matches!(
        win.app.canvas_holds(),
        CanvasHolds::View { node, view: NodeView::Grid } if node == scenes::TWO_TABLES_BANDS
    )
}

/// Assert the Editor is told `bands`'s SQL.
fn assert_the_editor_shows_the_bands_sql(win: &scenes::Window) {
    assert_eq!(
        win.app.chart_doc().step_sql(),
        Some(&("bands".to_string(), BANDS_SQL.to_string())),
        "the Editor is not given the step's SQL: {}",
        win.said()
    );
}

#[test]
fn a_click_on_a_sql_steps_row_in_the_spine_opens_its_grid_and_its_sql() {
    let mut win = protocol("step-row-click");
    win.expand_spine();
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("bands"))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "the spine drew no step row for bands: {:?}",
                win.app
                    .spine_rows()
                    .iter()
                    .map(|r| (r.role, r.label.clone(), r.step.clone()))
                    .collect::<Vec<_>>()
            )
        });
    assert!(row.control, "the step row does not answer a click");
    let step_target = row
        .step_rect
        .expect("merged 1:1 row must expose a clickable step open target");
    win.click(step_target.center());
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "bands".to_string()
        },
        "the click on the List step row did not open CanvasHolds::Step"
    );
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands"),
        "the click on the List step row did not pick the step exclusively"
    );
    assert!(win.app.protocol_model().selected().is_none());
    assert_eq!(
        win.app.chart_doc().step_sql(),
        None,
        "Console Editor must not duplicate step SQL while CanvasHolds::Step holds the canvas"
    );

    // Clicking the table's Asset row opens its Grid and puts the step's SQL in
    // the Editor.
    let asset = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "price_bands")
        .cloned()
        .expect("the spine drew no asset row for price_bands");
    assert!(
        !holds_the_bands_grid(&win),
        "the canvas held the table's grid before the click"
    );
    win.click(asset.rect.center());
    win.settle();
    assert!(
        holds_the_bands_grid(&win),
        "the click on the table row did not put its grid on the canvas: {:?} {}",
        win.app.canvas_holds(),
        win.said()
    );
    assert_the_editor_shows_the_bands_sql(&win);
}

#[test]
fn a_click_on_a_row_of_the_steps_sheet_moves_its_cursor_and_opens_the_steps_sql() {
    let mut win = protocol("steps-sheet-click");
    assert!(
        win.graph_to_canvas(),
        "the graph did not come to the canvas"
    );
    win.app.open_queue().ask_verb("open-steps-sheet");
    win.settle();
    assert!(
        win.app.protocol_model().show_sheet(),
        "the Steps sheet did not open"
    );
    assert_eq!(win.app.protocol_model().sheet().cursor(), 0);
    let at = win
        .drawn
        .iter()
        .find(|(_, t)| t == "models/bands.sql")
        .map(|(r, _)| r.center())
        .unwrap_or_else(|| panic!("the Steps sheet drew no row for bands: {}", win.said()));
    win.click(at);
    win.settle();
    let sheet = win.app.protocol_model().sheet();
    assert_eq!(
        sheet.selected().map(|r| r.name.as_str()),
        Some("bands"),
        "the click did not move the sheet's cursor onto the row"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "bands".to_string()
        },
        "the click on the sheet's row did not open CanvasHolds::Step: {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("bands"),
        "the click on the sheet's row did not pick the step exclusively"
    );
    assert!(win.app.protocol_model().selected().is_none());
    assert_eq!(
        win.app.chart_doc().step_sql(),
        None,
        "Console Editor must not duplicate step SQL while CanvasHolds::Step holds the canvas"
    );

    // A click on a row that is not the last lands on that row and picks its step.
    assert!(
        win.graph_to_canvas(),
        "the graph did not come back to the canvas"
    );
    if !win.app.protocol_model().show_sheet() {
        win.app.open_queue().ask_verb("open-steps-sheet");
        win.settle();
    }
    let at = win
        .drawn
        .iter()
        .find(|(_, t)| t == "models/load.sql")
        .map(|(r, _)| r.center())
        .unwrap_or_else(|| panic!("the Steps sheet drew no row for load: {}", win.said()));
    win.click(at);
    win.settle();
    assert_eq!(
        win.app
            .protocol_model()
            .sheet()
            .selected()
            .map(|r| r.name.as_str()),
        Some("load"),
        "a click on the first row did not move the sheet's cursor onto it"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Step {
            step: "load".to_string()
        },
        "the click on the first row did not open CanvasHolds::Step: {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("load"),
        "the click on the first row did not pick the step exclusively"
    );
    assert!(win.app.protocol_model().selected().is_none());
}
