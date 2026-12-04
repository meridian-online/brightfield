//! **A new chart opens on the suggestion four-square under a live shelf.**
//!
//! A draft chart over the table in focus starts with no column on any
//! channel: its shelf reads *add a column* three times, and the chart pane
//! under it draws the four-square, three suggested charts and a suggested
//! dashboard, with nothing typed. Picking a cell, by a click or by Enter on
//! the cell the arrow keys moved to, puts that cell's plot on the shelf and
//! marks the draft edited; a column put on the shelf does the same with the
//! chart it makes. A draft nothing was picked or put on is not unsaved.
//!
//! Every assertion reads what a frame drew or what the window says it holds:
//! the band's cells, the text on the screen, the window title.

#[path = "support/scenes.rs"]
mod scenes;

use std::path::Path;

use brightfield_shell::draft::{draft_name, DraftKind};
use brightfield_shell::four_square::{self, Cell};
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::shelf::{ShelfChannels, ADD_A_COLUMN};
use brightfield_shell::window::{CanvasHolds, UNSAVED_MARK};
use brightfield_workbench::channel::ShelfChannel;

/// The table the scene's data file opened as.
fn held(win: &scenes::Window) -> String {
    win.app
        .protocol_model()
        .table()
        .cloned()
        .expect("the data file holds a table")
}

/// A window over the housing sample with a draft chart open over its table.
fn drafted() -> (scenes::Window, String) {
    let mut win = scenes::data_file();
    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &table),
        "no draft opened over {table}: {}",
        win.said()
    );
    win.settle();
    (win, table)
}

/// How many times the last frame drew `text`.
fn times_drawn(win: &scenes::Window, text: &str) -> usize {
    win.drawn.iter().filter(|(_, t)| t == text).count()
}

/// The four cells the window suggests for the table, as the module chooses
/// them from its columns.
fn suggested(win: &scenes::Window) -> [Cell; 4] {
    let model = win.app.protocol_model();
    let source = model.source().expect("the data file has a Protocol");
    let label = model
        .table_label()
        .expect("the held table has a label")
        .to_string();
    four_square::suggestions(&source.profiles, &label, &source.data, Some(&source.dir))
}

/// Move the pointer to `at` and let the frames after it settle.
fn point(win: &mut scenes::Window, at: egui::Pos2) {
    win.run(vec![vec![egui::Event::PointerMoved(at)]]);
    win.settle();
}

/// Put `column` on `channel`, by the chip on its row in the Outline.
///
/// The window is made taller first: the Outline lists the housing sample's
/// columns below the spine, and in the scene's 820-point window the later
/// rows are drawn under the bottom console and the status band, where the
/// pointer reaches no row and the row draws no chips.
fn put(win: &mut scenes::Window, column: &str, channel: ShelfChannel) {
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1200.0));
    win.settle();
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Column && r.depth == 1 && r.label == column)
        .unwrap_or_else(|| panic!("the Outline drew no row for {column}"))
        .clone();
    point(win, row.name_rect.center());
    let chip = win
        .app
        .outline_chips()
        .iter()
        .find(|c| c.column == column && c.channel == channel)
        .unwrap_or_else(|| panic!("{column}'s row drew no {channel:?} chip"))
        .clone();
    win.click(chip.rect.center());
    point(win, egui::pos2(1.0, 1.0));
}

#[test]
fn a_draft_shows_the_shelf_and_the_four_square_with_no_typing() {
    let (win, table) = drafted();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft {
            table: table.clone()
        },
        "the canvas does not hold the draft"
    );
    assert!(
        win.app.shelf_drawn().is_some(),
        "no shelf band was drawn over the draft"
    );
    assert_eq!(
        times_drawn(&win, ADD_A_COLUMN),
        3,
        "the band's three channels do not each read {ADD_A_COLUMN:?}"
    );
    let cells = win
        .app
        .four_square_cells()
        .expect("the draft shows no four-square");
    for line in &cells {
        assert!(
            win.drawn.iter().any(|(_, t)| t == line),
            "the cell {line:?} was not drawn"
        );
    }
    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "a draft nothing was picked on reads unsaved"
    );
    assert!(
        !win.said().contains("drew nothing"),
        "the empty draft's mark is raised as a fault: {}",
        win.said()
    );
}

#[test]
fn putting_a_column_on_the_shelf_replaces_the_four_square_with_the_chart() {
    let (mut win, _) = drafted();
    put(&mut win, "median_income", ShelfChannel::X);
    assert!(
        win.app.four_square_cells().is_none(),
        "the four-square still shows over a chart with a column: {}",
        win.said()
    );
    let band = win.app.shelf_band().expect("the band is drawn");
    assert_eq!(
        band.channels().says(ShelfChannel::X).0,
        "median_income",
        "the column did not land on x"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "a draft with a column put reads saved: {}",
        win.app.title()
    );
    assert!(
        win.app.draft().is_some_and(|d| d.picked),
        "the draft is not marked edited"
    );
}

#[test]
fn picking_a_chart_cell_puts_its_plot_on_the_shelf_and_marks_the_draft_edited() {
    let (mut win, _) = drafted();
    let cells = suggested(&win);
    let Cell::Chart { kind, spec, .. } = &cells[0] else {
        panic!("the housing sample's first cell is not a chart: {cells:?}");
    };
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0), "the pick was refused");
    win.settle();
    let parsed = brightfield_spec::parse_spec(spec, brightfield_spec::Format::Yaml)
        .expect("the cell's spec parses")
        .spec;
    let path = &win.app.chart_doc().composed.plots[0].path;
    let plot = brightfield_spec::edit::plot_at_path(&parsed, path)
        .expect("the cell's spec has the plot the page drew first");
    let want = ShelfChannels::of_plot(plot).expect("the cell's plot has a mark");
    assert_eq!(
        win.app.shelf_band().expect("the band is drawn").channels(),
        &want,
        "the shelf does not read the {kind} plot's channels"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "a picked draft reads saved: {}",
        win.app.title()
    );
    assert!(
        win.app.four_square_cells().is_none(),
        "the four-square still shows after a pick"
    );
    let draft = win.app.draft().expect("the draft is held");
    assert_eq!(draft.kind, DraftKind::Chart);
    assert!(
        draft.name.ends_with(&format!("_{kind}")),
        "the draft is not named for its kind: {}",
        draft.name
    );
}

#[test]
fn picking_the_dashboard_cell_makes_a_draft_dashboard_drawn_as_the_page() {
    let (mut win, _) = drafted();
    let cells = suggested(&win);
    assert!(
        matches!(cells[3], Cell::Dashboard { .. }),
        "the fourth cell is not the dashboard: {cells:?}"
    );
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 3), "the pick was refused");
    win.settle();
    let draft = win.app.draft().expect("the draft is held");
    assert_eq!(draft.kind, DraftKind::Dashboard);
    assert!(
        draft.name.ends_with("_dashboard"),
        "the dashboard draft is not named as one: {}",
        draft.name
    );
    let doc = win.app.chart_doc();
    assert!(
        doc.stacked_tiles().is_some_and(|tiles| tiles > 0),
        "the dashboard is not drawn as a hero beside its tiles"
    );
    assert!(
        doc.composed.plots.len() > 1,
        "the page holds {} plots, not the dashboard's",
        doc.composed.plots.len()
    );
    assert!(win.app.title().contains(UNSAVED_MARK));
}

#[test]
fn an_untouched_draft_is_not_unsaved() {
    let (mut win, _) = drafted();
    assert!(!win.app.chart_doc().has_unsaved_work());
    assert!(!win.app.title().contains(UNSAVED_MARK));
    assert!(
        !win.app.ask_before_closing(),
        "closing over an untouched draft asks"
    );
}

#[test]
fn a_dashboard_draft_never_takes_a_tables_name() {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("draft-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    let tables = ["widgets", "Widgets_Dashboard"];
    assert_eq!(
        draft_name(&dir, &tables, "widgets", "dashboard", DraftKind::Dashboard),
        "widgets_dashboard_2",
        "a dashboard draft took a table's name"
    );
    // A chart draft is no table, so a table's name is not in its way.
    assert_eq!(
        draft_name(&dir, &tables, "widgets", "dashboard", DraftKind::Chart),
        "widgets_dashboard"
    );
    // A file of the name in the folder is in the way of either.
    write(&dir.join("charts/widgets_scatter.yaml"));
    write(&dir.join("charts/widgets_scatter_2.yaml"));
    assert_eq!(
        draft_name(&dir, &tables, "widgets", "scatter", DraftKind::Chart),
        "widgets_scatter_3"
    );
    write(&dir.join("dashboards/widgets_dashboard_2.yaml"));
    assert_eq!(
        draft_name(&dir, &tables, "widgets", "dashboard", DraftKind::Dashboard),
        "widgets_dashboard_3"
    );
    // The name is slugged as a file name is.
    assert_eq!(
        draft_name(&dir, &tables, "price bands", "scatter", DraftKind::Chart),
        "price_bands_scatter"
    );
}

fn write(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
    std::fs::write(path, "plot: []\n").expect("the file writes");
}

#[test]
fn enter_picks_the_cell_the_arrows_moved_to() {
    let (mut win, _) = drafted();
    let cells = suggested(&win);
    let Cell::Chart { kind, .. } = &cells[2] else {
        panic!("the housing sample's third cell is not a chart: {cells:?}");
    };
    win.key(egui::Key::ArrowRight);
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::ArrowLeft);
    assert!(
        win.app.four_square_cells().is_some(),
        "an arrow key picked a cell"
    );
    win.key(egui::Key::Enter);
    win.settle();
    assert!(
        win.app.four_square_cells().is_none(),
        "Enter picked no cell: {}",
        win.said()
    );
    let draft = win.app.draft().expect("the draft is held");
    assert!(
        draft.name.ends_with(&format!("_{kind}")),
        "Enter did not pick the cell the arrows moved to: {}",
        draft.name
    );
}

/// The paths of the plots the chart document's page holds, in order.
fn plot_paths(win: &scenes::Window) -> Vec<String> {
    win.app
        .chart_doc()
        .composed
        .plots
        .iter()
        .map(|p| p.path.clone())
        .collect()
}

/// Where the open place shown as `label` was drawn.
fn place_at(win: &scenes::Window, label: &str) -> egui::Pos2 {
    win.app
        .places_drawn()
        .iter()
        .find(|p| p.label.starts_with(label))
        .unwrap_or_else(|| panic!("no place {label:?} is drawn"))
        .rect
        .left_center()
        + egui::vec2(24.0, 0.0)
}

#[test]
fn closing_an_untouched_drafts_place_puts_the_dashboard_back() {
    let mut win = scenes::data_file();
    let before = win.app.canvas_holds().clone();
    assert!(matches!(before, CanvasHolds::Dashboard { .. }));
    let plots = plot_paths(&win);
    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table));
    win.settle();
    win.press("cmd-w");
    assert_eq!(win.app.canvas_holds(), &before, "the dashboard is not back");
    assert!(win.app.draft().is_none(), "the draft stayed");
    assert_eq!(plot_paths(&win), plots, "the dashboard's page is not back");
}

#[test]
fn going_back_to_the_charts_place_puts_the_dashboard_back() {
    let mut win = scenes::data_file();
    let before = win.app.canvas_holds().clone();
    let plots = plot_paths(&win);
    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table));
    win.settle();
    let dashboard = place_at(&win, "dashboard");
    win.click(dashboard);
    assert_eq!(win.app.canvas_holds(), &before, "the dashboard is not back");
    assert!(win.app.draft().is_none(), "the draft stayed");
    assert_eq!(plot_paths(&win), plots, "the dashboard's page is not back");
}

#[test]
fn a_picked_draft_asks_before_it_is_left() {
    use brightfield_shell::overlays::{AskedBefore, CloseAnswer};
    let (mut win, table) = drafted();
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    let dashboard = place_at(&win, "dashboard");
    win.click(dashboard);
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    assert_eq!(
        win.app.close_question().map(|q| q.before),
        Some(AskedBefore::MovingNode)
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Draft {
            table: table.clone()
        },
        "the canvas left an edited draft while the question asks"
    );
    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.settle();
    assert!(win.app.draft().is_some_and(|d| d.picked), "the draft went");
    assert_eq!(win.app.open_overlay(), None, "the question asked again");

    win.press("cmd-w");
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "closing the edited draft's place did not ask"
    );
    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "keeping editing left the draft"
    );
    assert!(
        win.app.draft().is_some(),
        "keeping editing dropped the draft"
    );
}

#[test]
fn an_untouched_draft_over_other_unsaved_work_asks_before_it_is_left() {
    let (mut win, _) = drafted();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("median_income".into()),
        });
    assert!(win.app.chart_doc().grid_view_unrecorded());
    win.settle();
    win.press("cmd-w");
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    assert!(
        win.app.chart_doc().grid_view_unrecorded(),
        "closing the draft dropped the grid's order"
    );
    assert!(
        win.app.draft().is_some(),
        "the draft went before the answer"
    );
}

#[test]
fn a_landed_run_keeps_the_four_square_over_its_draft() {
    let (mut win, _) = drafted();
    win.app
        .set_grid_layout(brightfield_shell::app::GridLayout::Charts);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "the run did not start");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while win.app.run_in_progress() {
        assert!(std::time::Instant::now() < deadline, "the run did not land");
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.settle();
    }
    win.settle();
    assert!(
        win.app.chart_doc().tile_columns().is_empty(),
        "the landed run gave the chart draft the table's tiles"
    );
    assert_eq!(
        win.app.drawn_grid_layout(),
        brightfield_shell::app::GridLayout::Rows,
        "the draft's grid is drawn as transposed rows"
    );
    assert!(
        win.app.four_square_cells().is_some(),
        "the four-square is gone after the run: {}",
        win.said()
    );
}
