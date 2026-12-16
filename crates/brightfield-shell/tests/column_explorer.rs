//! The right rail's Columns tab: the column explorer drawn in the window.
//!
//! Which tab the rail shows for what the canvas holds, what moves it and what
//! puts it back, what the explorer describes as the grid's rows change under
//! it, and the reader's hand on it: the wheel, a click and Enter.

use crate::support::operations::OpWindow;
use crate::support::scenes::{self, Window};

use brightfield_shell::window::{
    RightRailTab, FILTER_READING, NO_TABLE_TITLE, UNRUN_NOTICE, WHOLE_TABLE_NOTICE,
};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

/// The housing sample's columns, in the file's order.
const HOUSING_COLUMNS: usize = 9;

/// The columns the explorer drew rows for on the last frame, top to bottom.
fn rows(win: &Window) -> Vec<String> {
    win.app
        .column_explorer_drawn()
        .map(|drawn| drawn.rows.iter().map(|row| row.column.clone()).collect())
        .unwrap_or_default()
}

/// The texts drawn inside `column`'s closed row on the last frame.
fn row_texts(win: &Window, column: &str) -> Vec<String> {
    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let row = drawn
        .rows
        .iter()
        .find(|row| row.column == column)
        .unwrap_or_else(|| panic!("the explorer drew no row for {column}"));
    win.drawn
        .iter()
        .filter(|(rect, _)| row.rect.contains(rect.center()))
        .map(|(_, text)| text.clone())
        .collect()
}

/// The centre of the rail strip's tab named `name`.
fn tab_at(win: &Window, name: &str) -> egui::Pos2 {
    win.app
        .named_controls()
        .iter()
        .find(|control| control.name == name)
        .unwrap_or_else(|| panic!("the window named no control {name:?}"))
        .rect
        .center()
}

/// Frames until the grid's `where` has been measured, or refused.
fn await_rows(win: &mut Window) {
    win.settle();
    let started = std::time::Instant::now();
    while win.app.grid_rows_profile_under_way()
        || win.app.column_explorer_said() == Some(FILTER_READING)
    {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the rows the filter keeps were never read"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(vec![Vec::new()]);
    }
    win.settle();
}

/// **A grid on the canvas puts the rail on Columns, and its strip counts the
/// table's columns**: `Columns (9)` over the housing sample's nine, with a
/// row drawn for each.
#[test]
fn a_grid_puts_the_rail_on_columns_and_counts_the_tables_columns() {
    let mut win = scenes::data_file();
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "{}",
        win.said()
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_eq!(
        win.app.right_rail_labels().first().map(String::as_str),
        Some(format!("Columns ({HOUSING_COLUMNS})").as_str())
    );
    let held = win.app.protocol_model().columns().len();
    assert_eq!(held, HOUSING_COLUMNS);
    assert_eq!(rows(&win).len(), held, "a row for each column");
}

/// **The graph on the canvas puts the rail on Inspector, and the grid puts
/// it back on Columns**; a tab the reader picks stands while the canvas
/// stays where it is.
#[test]
fn the_tab_follows_the_canvas_and_a_picked_tab_stands() {
    let mut win = scenes::two_tables("explorer-tabs", &[]);
    scenes::click_grid_under(&mut win, "prices");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);

    // The reader's pick, by a click on the strip, holds across frames.
    win.click(tab_at(&win, "Inspector"));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    assert!(win.app.column_explorer_drawn().is_none());
    win.settle();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    win.click(tab_at(&win, "Columns (2)"));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert!(win.app.column_explorer_drawn().is_some());

    assert!(win.graph_to_canvas(), "the graph took the canvas");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);

    scenes::click_grid_under(&mut win, "prices");
    assert!(!win.app.graph_on_canvas());
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

/// **The explorer's rows scroll under the wheel**: over a table of more
/// columns than the rail holds, a turn of the wheel brings later rows on.
#[test]
fn the_wheel_scrolls_the_explorer() {
    let mut win = scenes::data_file_of("wide", "epoch-ai-models-synthetic.csv");
    win.press("cmd-alt-g");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    let before = rows(&win);
    assert!(!before.is_empty());
    let list = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .list_rect;
    win.run(vec![vec![egui::Event::PointerMoved(list.center())]]);
    for _ in 0..4 {
        win.run(vec![vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
        }]]);
    }
    for _ in 0..10 {
        win.run(vec![Vec::new()]);
    }
    assert!(win.app.column_explorer_state().scroll > 0.0, "no scroll");
    let after = rows(&win);
    assert_ne!(after.first(), before.first(), "the first row stayed on top");
}

/// **A click on a row opens its card and selects its column**, and the rail
/// stays on Columns.
#[test]
fn a_click_on_a_row_opens_it_and_selects_its_column() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let at = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "house_age"))
        .expect("a house_age row")
        .name_rect
        .center();
    win.click(at);
    assert!(win.app.column_explorer_state().open.contains("house_age"));
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some("house_age")
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let card = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .cards
        .iter()
        .any(|card| card.column == "house_age");
    assert!(card, "the open row drew no card");
}

/// **Enter on a focused row opens it**, as a click does.
#[test]
fn enter_on_a_focused_row_opens_it() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let id = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "population"))
        .expect("a population row")
        .id;
    win.ctx.memory_mut(|m| m.request_focus(id));
    win.settle();
    win.key(egui::Key::Enter);
    assert!(win.app.column_explorer_state().open.contains("population"));
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some("population")
    );
}

/// **Every control the explorer draws has a name**, and the window's list of
/// named controls carries each.
#[test]
fn every_control_the_explorer_draws_is_named() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    assert!(!drawn.controls.is_empty());
    let named = win.app.named_controls();
    for control in &drawn.controls {
        assert!(!control.name.trim().is_empty(), "a control has no name");
        assert!(
            named.contains(control),
            "the window does not name {:?}",
            control.name
        );
    }
    for name in ["Columns (9)", "Inspector"] {
        assert!(
            named.iter().any(|control| control.name == name),
            "the strip's {name:?} is not named"
        );
    }
}

/// **The explorer follows the grid's `where`**: once the rows it keeps are
/// read, a row's figures are theirs, and with the condition gone they are
/// the whole table's again.
#[test]
fn the_explorer_follows_a_where() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let whole = row_texts(&win, "median_income");
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("median_income > 6".to_string()),
            order: None,
        });
    await_rows(&mut win);
    assert_eq!(win.app.column_explorer_said(), None, "{}", win.said());
    let kept = row_texts(&win, "median_income");
    assert_ne!(kept, whole, "the row still describes the whole table");

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    assert_eq!(row_texts(&win, "median_income"), whole);
}

/// **A `where` whose rows cannot be profiled says the explorer shows the
/// whole table**, rather than reading forever.
#[test]
fn a_where_that_cannot_be_profiled_says_whole_table() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("no_such_column > 1".to_string()),
            order: None,
        });
    await_rows(&mut win);
    assert_eq!(
        win.app.column_explorer_said(),
        Some(WHOLE_TABLE_NOTICE),
        "{}",
        win.said()
    );
    assert_eq!(rows(&win).len(), HOUSING_COLUMNS);
}

/// **After a move to another node the explorer describes that node's
/// table**, and the move forgets the first table's open cards.
#[test]
fn the_explorer_follows_a_node_move() {
    let mut win = scenes::two_tables("explorer-move", &[]);
    scenes::click_grid_under(&mut win, "prices");
    assert_eq!(rows(&win), vec!["price".to_string(), "beds".to_string()]);
    let at = win.app.column_explorer_drawn().expect("drawn").rows[0]
        .name_rect
        .center();
    win.click(at);
    assert!(!win.app.column_explorer_state().open.is_empty());

    scenes::click_grid_under(&mut win, "price_bands");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_eq!(rows(&win), vec!["band".to_string(), "total".to_string()]);
    assert!(win.app.column_explorer_state().open.is_empty());
    assert_eq!(
        win.app.right_rail_labels().first().map(String::as_str),
        Some("Columns (2)")
    );
}

/// **The graph on the canvas leaves the Columns tab an empty state** when
/// the reader puts the rail on it.
#[test]
fn no_table_on_the_canvas_says_so() {
    let mut win = scenes::data_file();
    assert!(win.graph_to_canvas());
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    assert_eq!(win.app.column_explorer_said(), Some(NO_TABLE_TITLE));
    assert!(win.app.column_explorer_drawn().is_none());
    assert_eq!(
        win.app.right_rail_labels().first().map(String::as_str),
        Some("Columns")
    );
}

/// **Another document forgets the last one's open cards and filter**.
#[test]
fn a_document_swap_clears_the_explorer() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let at = win.app.column_explorer_drawn().expect("drawn").rows[0]
        .name_rect
        .center();
    win.click(at);
    assert!(!win.app.column_explorer_state().open.is_empty());

    let other = scenes::scratch()
        .join("input")
        .join(format!("explorer-swap-{}.csv", std::process::id()));
    std::fs::write(&other, "alpha,beta,gamma\n1,2,x\n3,4,y\n").expect("the file writes");
    win.open_path(&other);
    win.settle();
    assert!(win.app.column_explorer_state().open.is_empty());
    assert!(win.app.column_explorer_state().filter.is_empty());
}

/// **An ask puts the rail on Inspector, open, and Esc puts it back** on
/// Columns and collapsed, as it stood.
#[test]
fn an_ask_moves_the_rail_to_inspector_and_esc_puts_it_back() {
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.app.open_queue().ask_verb("toggle-inspector-rail");
    win.settle();
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);

    win.palette("filter-rows-at-cursor");
    assert!(win.app.chart_doc().foot_asking().is_some());
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);

    win.key(egui::Key::Escape);
    assert!(win.app.chart_doc().foot_asking().is_none());
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

/// Save the housing sample's Protocol into `dir`, then record through arc a
/// step on its table that keeps the older houses, and run nothing.
fn an_unrun_filter(dir: &std::path::Path) {
    const SAMPLE: &str = "california_housing_sample.csv";
    let opened = brightfield_shell::data_file::open(&dir.join(SAMPLE).to_string_lossy())
        .expect("the sample opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    brightfield_shell::operation::record(
        &crate::support::operations::runner(),
        dir,
        "filter-rows",
        "california_housing_sample",
        "old",
        &[("where", "house_age > 40")],
    )
    .expect("arc records old");
}

/// **An unrun step's grid shows its preview's columns, and the explorer says
/// they come from a preview.**
#[test]
fn an_unrun_steps_explorer_says_it_shows_a_preview() {
    let mut win = OpWindow::on_copy_prepared("california_housing_sample.csv", an_unrun_filter);
    win.show_grid_of("old");
    let started = std::time::Instant::now();
    while win.app.column_explorer_said() != Some(UNRUN_NOTICE) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the explorer never said it shows a preview: {:?}",
            win.app.column_explorer_said()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(Vec::new());
    }
    assert!(win.app.chart_doc().grid_preview().is_some());
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    assert_eq!(drawn.rows.len(), HOUSING_COLUMNS);
}

/// **The collapsed rail's stub names the tab it holds**: `Columns` over a
/// grid, and not once the reader has put the rail on Inspector.
#[test]
fn the_collapsed_stub_names_the_live_tab() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let stub = win.app.region_rect(INSPECTOR_RAIL).expect("the stub drew");
    let in_stub = |win: &Window| -> Vec<String> {
        win.drawn
            .iter()
            .filter(|(rect, _)| stub.contains(rect.min))
            .map(|(_, text)| text.clone())
            .collect()
    };
    assert!(
        in_stub(&win).iter().any(|t| t == "Columns"),
        "{:?}",
        in_stub(&win)
    );
    win.app.set_right_rail_tab(RightRailTab::Inspector);
    win.settle();
    assert!(
        !in_stub(&win).iter().any(|t| t == "Columns"),
        "{:?}",
        in_stub(&win)
    );
}
