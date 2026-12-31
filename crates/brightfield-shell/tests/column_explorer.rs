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
    win.click(tab_at(&win, "Details"));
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
    for name in ["Columns (9)", "Details"] {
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

/// **A grid whose preview waits for Run says so in the Columns tab too**: a
/// node standing on a step that reads a secret is not previewed, and the tab
/// says what the grid's pane says rather than that no table is on the canvas.
#[test]
fn a_preview_held_for_secrets_says_so_in_the_columns_tab() {
    use brightfield_shell::secret_check::{NEEDS_SECRETS_PREVIEW, NEEDS_SECRETS_PREVIEW_BODY};
    let dir = scenes::scratch()
        .join("input")
        .join(format!("explorer-secrets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n").unwrap();
    let manifest = "name: prices\nengine: duckdb\ndb: local.duckdb\nsecrets:\n  api:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: BF_EXPLORER_PREVIEW_TOKEN\nsteps:\n  - name: load\n    sql: models/load.sql\n    depends_on:\n      - './prices.csv'\n    produces:\n      - prices\n  - name: bands\n    sql: models/bands.sql\n    secrets: [api]\n    produces:\n      - price_bands\n";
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
    std::fs::write(dir.join("arcform.yaml"), manifest).unwrap();
    for (rel, text) in models {
        std::fs::write(dir.join(rel), text).unwrap();
    }
    let data = dir.join("prices.csv");
    let mut boot =
        brightfield_shell::window::Boot::data_file(&data.to_string_lossy()).expect("it opens");
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, &models)
        .unwrap_or_else(|e| panic!("the manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    let mut win = scenes::Window::open(boot);
    scenes::click_grid_under(&mut win, "price_bands");
    let started = std::time::Instant::now();
    while !win
        .drawn
        .iter()
        .any(|(_, t)| t.contains(NEEDS_SECRETS_PREVIEW))
    {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(180),
            "the pane never said it needs secrets"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.settle();
    }
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    assert_eq!(win.app.column_explorer_said(), Some(NEEDS_SECRETS_PREVIEW));
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains(NEEDS_SECRETS_PREVIEW_BODY)),
        "the tab gives the pane's reason"
    );
    assert!(win.app.column_explorer_drawn().is_none());
}

/// Open `column`'s card, give it a scale other than its default, and type a
/// filter that keeps it: everything a change of table must forget.
fn dirty_the_explorer(win: &mut Window, column: &str) {
    use brightfield_shell::column_explorer::CardParts;
    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let at = drawn
        .rows
        .iter()
        .find(|row| row.column == column)
        .unwrap_or_else(|| panic!("no row for {column}"))
        .name_rect
        .center();
    win.click(at);
    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let card = drawn
        .cards
        .iter()
        .find(|card| card.column == column)
        .expect("the card opened");
    let CardParts::Numeric(numeric) = &card.parts else {
        panic!("{column} is numeric: {:?}", card.parts);
    };
    let other = numeric
        .switch
        .iter()
        .find(|(scale, _)| *scale != numeric.chosen)
        .expect("a scale other than the one shown")
        .1
        .center();
    win.click(other);
    let filter = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.filter_rect)
        .expect("the filter box drew");
    win.click(filter.center());
    win.type_text(&column[..2]);
    let state = win.app.column_explorer_state();
    assert!(state.open.contains(column), "the card is open");
    assert!(state.scale.contains_key(column), "a scale was chosen");
    assert_eq!(state.filter, &column[..2], "the filter was typed");
}

/// Whether the explorer holds nothing a table change must forget.
fn assert_forgotten(win: &Window) {
    let state = win.app.column_explorer_state();
    assert!(state.open.is_empty(), "cards stayed open: {:?}", state.open);
    assert!(state.scale.is_empty(), "scales stayed: {:?}", state.scale);
    assert!(
        state.filter.is_empty(),
        "the filter stayed: {:?}",
        state.filter
    );
}

/// **Another document forgets the last one's open cards, scales and
/// filter.**
#[test]
fn a_document_swap_clears_the_explorer() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    dirty_the_explorer(&mut win, "median_income");

    let other = scenes::scratch()
        .join("input")
        .join(format!("explorer-swap-{}.csv", std::process::id()));
    std::fs::write(&other, "alpha,beta,gamma\n1,2,x\n3,4,y\n").expect("the file writes");
    win.open_path(&other);
    win.settle();
    assert_forgotten(&win);
    let _ = std::fs::remove_file(&other);
}

/// **Another table on the canvas, within one document, forgets the last
/// table's open cards, scales and filter.**
#[test]
fn a_change_of_table_clears_the_explorer() {
    let mut win = scenes::two_tables("explorer-table-change", &[]);
    scenes::click_grid_under(&mut win, "prices");
    dirty_the_explorer(&mut win, "price");
    scenes::click_grid_under(&mut win, "price_bands");
    assert_eq!(rows(&win), vec!["band".to_string(), "total".to_string()]);
    assert_forgotten(&win);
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

/// Put an operations window's rail on Columns and shut it, as a reader who
/// had the explorer open and then put the rail away left it.
fn shut_on_columns(win: &mut OpWindow) {
    win.app.set_right_rail_tab(RightRailTab::Columns);
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
    }
    win.settle();
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

/// That an ask has the rail open on Inspector with `section` open.
fn assert_asking_on(win: &OpWindow, section: brightfield_shell::inspector::Section) {
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the rail opened"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    assert_eq!(win.app.inspector_section_set(section), Some(true));
}

/// That the rail stands as [`shut_on_columns`] left it, `section` at its
/// default.
fn assert_put_back(win: &OpWindow, section: brightfield_shell::inspector::Section) {
    assert!(
        win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the rail stayed open: {:?}",
        win.said()
    );
    assert_on_columns(win);
    assert_eq!(
        win.app.inspector_section_set(section),
        None,
        "{section:?} was left as the ask set it"
    );
}

/// That the rail is on Columns once an ask has ended. After an ask that
/// keeps no step, this is the restore's doing. Keeping a step grows the
/// Protocol, and a Protocol that grows takes its rails' defaults
/// (`apply_rail_defaults_for_growth`) and follows the canvas again, which
/// over a grid is Columns too, so after a kept step this says only that the
/// window ends on the grid's tab, not that the restore put it there; the
/// asks that keep no step check the restore through [`assert_put_back`].
fn assert_on_columns(win: &OpWindow) {
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

/// **A foot field applied with Enter puts the rail back** as Esc does: shut,
/// on Columns, with the Operation section at the reader's setting.
#[test]
fn enter_applying_a_foot_field_puts_the_rail_back() {
    use brightfield_shell::inspector::Section;
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    shut_on_columns(&mut win);
    win.palette("filter-rows-at-cursor");
    assert_asking_on(&win, Section::Operation);
    win.type_text(">");
    win.key(egui::Key::Enter);
    win.settle();
    assert!(
        win.app.chart_doc().foot_asking().is_none(),
        "the field closed"
    );
    assert!(
        win.app
            .chart_doc()
            .grid_view()
            .condition
            .as_deref()
            .is_some_and(|c| c.starts_with("house_age >")),
        "Enter applied the field: {:?}",
        win.app.chart_doc().grid_view().condition
    );
    assert_put_back(&win, Section::Operation);
}

/// **An ask begun during another puts the rail back as the reader left it**,
/// not as the first ask had it.
#[test]
fn a_second_ask_puts_the_readers_rail_back() {
    use brightfield_shell::grid_foot::FootField;
    use brightfield_shell::inspector::Section;
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    shut_on_columns(&mut win);
    win.palette("filter-rows-at-cursor");
    assert_asking_on(&win, Section::Operation);
    // The palette's chord, since the field takes a bare Space as typing.
    win.key_with(
        egui::Key::P,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    );
    assert_eq!(
        win.app.open_overlay(),
        Some("palette"),
        "the chord opened it"
    );
    win.settle();
    win.type_text("sort-rows-at-cursor");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(
        win.app.chart_doc().foot_asking().map(|(field, _)| field),
        Some(FootField::OrderBy),
        "the second ask took over"
    );
    win.key(egui::Key::Escape);
    assert!(win.app.chart_doc().foot_asking().is_none());
    assert_put_back(&win, Section::Operation);
}

/// **A chart keeps the rail on Columns**, over its rows or beside them: the
/// columns' own charts are part of the chart's screen.
#[test]
fn a_chart_keeps_the_rail_on_columns_with_its_rows_beneath_or_beside() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    win.press("cmd-alt-c");
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Columns,
        "the chart opens over its rows"
    );
    assert!(win.app.split_partner().is_none(), "it opened split");
    win.press("cmd-\\");
    assert!(win.app.split_partner().is_some(), "the rows' pane opened");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    win.press("cmd-\\");
    assert!(
        matches!(
            win.app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::Dashboard { .. }
        ),
        "{:?}",
        win.app.canvas_holds()
    );
    assert!(win.app.split_partner().is_none(), "the rows' pane closed");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

/// **A chart alone on the canvas puts the rail on Inspector.**
#[test]
fn a_chart_alone_puts_the_rail_on_inspector() {
    let win = scenes::live_chart("crossfilter.yaml");
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
}

/// **An operation's form opens the rail on Inspector; keeping it and
/// dropping it each put the rail back.**
#[test]
fn an_operation_form_moves_the_rail_and_keep_and_cancel_put_it_back() {
    use brightfield_shell::inspector::Section;
    for keep in [true, false] {
        let mut win = OpWindow::on_copy_prepared("with_nulls.csv", |dir| {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(dir.join("with_nulls.csv"))
                .expect("the fixture's copy opens");
            writeln!(file, "Alameda,28,1,1.5").expect("the row is written");
        });
        win.cursor_on("house_age");
        shut_on_columns(&mut win);
        for _ in 0..600 {
            win.press("shift-u");
            let pending = win
                .app
                .operation_said()
                .is_some_and(|said| said.starts_with("Reading arc's description"));
            if !pending {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            win.run(Vec::new());
        }
        win.settle_reads();
        assert!(
            win.app.making().is_some_and(|m| m.form().is_some()),
            "the kept step opened in its form: {:?}",
            win.said()
        );
        assert_asking_on(&win, Section::Operation);
        if keep {
            win.app
                .chart_doc_mut()
                .making_mut()
                .expect("a draft")
                .draft
                .set("key", "city".to_string());
            win.settle_reads();
            win.app
                .chart_doc_mut()
                .making_mut()
                .expect("a draft")
                .draft
                .set("order_by", "house_age desc".to_string());
            win.settle_reads();
            win.key(egui::Key::Enter);
        } else {
            win.key(egui::Key::Escape);
        }
        win.settle();
        assert!(win.app.making().is_none(), "keep {keep}: the form closed");
        // Dedupe keeps its step before its form opens, so the Protocol has
        // grown however the form ends: the window ends on the grid's tab.
        assert_on_columns(&win);
    }
}

/// **`add-check`'s form opens the rail on Inspector; keeping the check and
/// dropping it each put the rail back.**
#[test]
fn the_check_form_moves_the_rail_and_keep_and_cancel_put_it_back() {
    use brightfield_shell::inspector::Section;
    for keep in [true, false] {
        let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
        let table = win.table();
        win.cursor_on("house_age");
        shut_on_columns(&mut win);
        win.press("shift-c");
        assert!(
            win.app
                .finish_check_reads(std::time::Duration::from_secs(60)),
            "the check's preview was read"
        );
        win.settle();
        assert!(win.app.making_check().is_some(), "shift-c opened the form");
        assert_asking_on(&win, Section::Operation);
        if keep {
            {
                let draft = &mut win.app.making_check_mut().expect("the form").draft;
                draft.sql = format!("SELECT * FROM {table} WHERE house_age < 0");
                draft.risk = "a negative age breaks the cohorts".to_string();
            }
            win.settle();
            assert!(win
                .app
                .finish_check_reads(std::time::Duration::from_secs(60)));
            win.settle();
            win.key_with(egui::Key::Enter, egui::Modifiers::COMMAND);
        } else {
            win.key(egui::Key::Escape);
        }
        win.settle();
        assert!(
            win.app.making_check().is_none(),
            "keep {keep}: the form closed: {:?}",
            win.said()
        );
        if keep {
            assert_eq!(win.kept().len(), 1, "the check was kept");
            assert_on_columns(&win);
        } else {
            assert_put_back(&win, Section::Operation);
        }
    }
}

/// **The by-example form opens the rail on Inspector; keeping its column and
/// dropping it each put the rail back.**
#[test]
fn the_by_example_form_moves_the_rail_and_keep_and_cancel_put_it_back() {
    use brightfield_shell::inspector::Section;
    for keep in [true, false] {
        let mut win = OpWindow::on_copy_of("with_nulls.csv");
        win.cursor_on("house_age");
        shut_on_columns(&mut win);
        win.press("shift-b");
        assert!(win.app.making_by_example().is_some(), "shift-b opened it");
        assert_asking_on(&win, Section::Operation);
        if keep {
            {
                let making = win.app.making_by_example_mut().expect("the form");
                making.rows[0].target = "56".to_string();
                making.resynthesize();
            }
            win.settle();
            assert!(win
                .app
                .finish_by_example_reads(std::time::Duration::from_secs(30)));
            win.settle();
            win.click_text("Keep column");
        } else {
            win.key(egui::Key::Escape);
        }
        win.settle();
        assert!(
            win.app.making_by_example().is_none(),
            "keep {keep}: the form closed: {:?}",
            win.said()
        );
        if keep {
            assert_eq!(win.kept().len(), 1, "the column was kept");
        }
        assert_put_back(&win, Section::Operation);
    }
}

/// Click the spine row of `role` labelled `label`.
fn click_spine_row(win: &mut Window, role: brightfield_shell::protocol::SpineRole, label: &str) {
    let at = win
        .app
        .spine_rows()
        .iter()
        .find(|row| row.role == role && row.label == label)
        .unwrap_or_else(|| panic!("no {role:?} row labelled {label:?}"))
        .rect
        .center();
    win.click(at);
}

/// **Landing on a grid leaves the rail on Columns over the frames after**,
/// as the spine's selection settles on the node the grid shows, and so does a
/// pick of that node's own row; **a pick on the
/// spine of a node the canvas does not show, with the grid still up, shows
/// that node's details** on Inspector.
///
/// The spine's `j`/`k` and fold are fed only while the graph holds the
/// canvas, so over a grid the pick is a click; the source file's row is a
/// node with no grid of its own, so its click leaves the canvas where it is.
#[test]
fn a_spine_pick_that_leaves_the_grid_shows_the_picked_nodes_details() {
    use brightfield_shell::protocol::SpineRole;
    let mut win = scenes::two_tables("explorer-pick", &[]);
    scenes::click_grid_under(&mut win, "prices");
    for _ in 0..10 {
        win.run(vec![Vec::new()]);
    }
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let canvas = win.app.canvas_holds().clone();

    click_spine_row(&mut win, SpineRole::Asset, "prices");
    assert_eq!(win.app.canvas_holds(), &canvas);
    assert_eq!(
        win.app.protocol_model().selected().map(String::as_str),
        Some("asset.prices.prices")
    );
    for _ in 0..10 {
        win.run(vec![Vec::new()]);
    }
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Columns,
        "a pick of what the grid shows left Columns"
    );

    click_spine_row(&mut win, SpineRole::Asset, "./prices.csv");
    assert_eq!(win.app.canvas_holds(), &canvas, "the pick moved the canvas");
    assert_eq!(
        win.app.protocol_model().selected().map(String::as_str),
        Some("file.prices../prices.csv")
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
}

/// **A hidden Columns tab starts no read.** Over an unrun step's grid, only
/// the Columns tab reads the step's preview profile: with the rail shut it
/// reads nothing, and open on Columns it counts the preview's columns.
///
/// The tab behind Inspector is not checked here: the Inspector reads the same
/// preview profile for the table it describes, and the profiles keep one
/// read per key, so a read the explorer asked for there would be the
/// Inspector's and no count could tell them apart.
#[test]
fn a_hidden_columns_tab_starts_no_read() {
    let mut win = OpWindow::on_copy_prepared("california_housing_sample.csv", an_unrun_filter)
        .with_width(1000.0);
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    let started = win.app.column_profiles_started();
    win.show_grid_of("old");
    for _ in 0..20 {
        win.run(Vec::new());
    }
    assert_eq!(
        win.app.column_profiles_started(),
        started,
        "the shut rail read a profile"
    );

    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.app.open_queue().ask_verb("toggle-inspector-rail");
    win.settle();
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    let mut label = String::new();
    for _ in 0..600 {
        win.run(Vec::new());
        label = win
            .app
            .right_rail_labels()
            .first()
            .cloned()
            .unwrap_or_default();
        if label != "Columns" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        label.starts_with("Columns (") && label != "Columns (0)",
        "the Columns tab did not count the preview's columns: {label}"
    );
}

/// **A typed statement's columns keep the loaded table's types in the
/// Columns tab, as they do in the band**: a column's FineType label and its
/// count of values not valid are the ones the loaded table gives it, since a
/// statement's own profile carries no type check.
///
/// The engine here types no column, so the loaded table's facts are given a
/// label and failures for `house_age`, as a typed table would carry.
#[test]
fn a_typed_statement_keeps_the_loaded_types_in_the_column_explorer() {
    const LABEL: &str = "representation.numeric.integer_number";
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let table = win.table.clone().expect("the data file's table");
    let mut facts: Vec<_> = win
        .app
        .chart_doc()
        .column_facts()
        .columns()
        .cloned()
        .collect();
    let age = facts
        .iter_mut()
        .find(|f| f.column == "house_age")
        .expect("house_age has facts");
    age.label = Some(LABEL.to_owned());
    age.leaf = "integer_number".to_owned();
    age.invalid = 3;
    win.app.chart_doc_mut().set_column_facts(&facts);
    win.settle();
    let age_row = |win: &Window| {
        win.app
            .column_explorer_drawn()
            .expect("the explorer drew")
            .rows
            .iter()
            .find(|row| row.column == "house_age")
            .map(|row| (row.label.clone(), row.share.clone()))
            .expect("a row for house_age")
    };
    let (label, share) = age_row(&win);
    assert_eq!(label.as_deref(), Some(LABEL), "the table's label is drawn");
    assert_ne!(share, "-", "the table's failures are drawn");

    win.key(egui::Key::Space);
    win.type_text(&format!("select * from {table} where house_age > 28"));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    assert!(
        win.app.typed_statement().is_some(),
        "the statement form is open"
    );
    let (label, share) = age_row(&win);
    assert_eq!(
        label.as_deref(),
        Some(LABEL),
        "the statement's house_age lost the table's label"
    );
    assert_ne!(
        share, "-",
        "the statement's house_age lost the table's failures"
    );
}

/// **Another statement's answer is another table**: it forgets the open
/// cards, while typing that has brought no new answer yet leaves them.
#[test]
fn a_new_statement_answer_forgets_the_open_cards() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let table = win.table.clone().expect("the data file's table");
    win.key(egui::Key::Space);
    win.type_text(&format!("select * from {table} where house_age > 28"));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    let at = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew the statement's rows")
        .rows
        .iter()
        .find(|row| row.column == "house_age")
        .expect("a row for house_age")
        .name_rect
        .center();
    win.click(at);
    assert!(
        win.app.typed_statement().is_some(),
        "the click closed the statement form"
    );
    assert!(win.app.column_explorer_state().open.contains("house_age"));

    win.type_text(" and house_age < 40");
    assert!(
        win.app
            .typed_statement()
            .is_some_and(|text| text.ends_with("house_age < 40")),
        "the typing did not reach the statement: {:?}",
        win.app.typed_statement()
    );
    assert!(
        win.app.column_explorer_state().open.contains("house_age"),
        "typing forgot the card before an answer came"
    );
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    assert!(
        win.app.column_explorer_state().open.is_empty(),
        "the new answer kept the last one's cards: {:?}",
        win.app.column_explorer_state().open
    );
}

/// **Another document opened during an ask takes its own rail**: the record
/// of how the rail stood before the ask belongs to the document it was made
/// on, so when the ask ends over the new one the rail stays at the new
/// document's defaults, open on its grid's Columns, and not shut as the last
/// document's reader had it.
#[test]
fn a_document_opened_mid_ask_takes_its_own_rail() {
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    shut_on_columns(&mut win);
    win.palette("filter-rows-at-cursor");
    assert!(win.app.chart_doc().foot_asking().is_some());
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));

    let other = scenes::scratch()
        .join("input")
        .join(format!("explorer-mid-ask-{}.csv", std::process::id()));
    std::fs::write(&other, "alpha,beta\n1,2\n3,4\n").expect("the file writes");
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            other.clone(),
        ));
    win.settle();
    win.settle();
    let _ = std::fs::remove_file(&other);
    // The field's asking survives the swap, so it is ended here: its end
    // must find no record to put back.
    win.key(egui::Key::Escape);
    win.settle();
    assert!(win.app.chart_doc().foot_asking().is_none());
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the last document's record shut the new document's rail"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
}

// -- Log and symlog pictures, read on a worker --------------------------------

/// A data file of 100 rows: `skewed`, positive with one far value (skew over
/// 3, so `auto` draws it on `log`); `pos`, 1 to 100; `signed`, -1266 to
/// 14472; and `zeroed`, as skewed as `skewed` but starting at 0.
fn rebin_file(stem: &str, rows: u64) -> std::path::PathBuf {
    rebin_file_in(&scenes::scratch().join("input"), stem, rows)
}

/// [`rebin_file`] written in `dir`.
fn rebin_file_in(dir: &std::path::Path, stem: &str, rows: u64) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("the folder makes");
    let path = dir.join(format!("explorer-rebin-{stem}-{}.csv", std::process::id()));
    let mut text = String::from("skewed,pos,signed,zeroed\n");
    for i in 0..rows {
        let skewed = if i == rows - 1 { 1_000_000 } else { i + 1 };
        let signed = match i {
            0 => -1266,
            _ if i == rows - 1 => 14472,
            _ => -1000 + 150 * i as i64,
        };
        text.push_str(&format!("{skewed},{},{signed},{}\n", i + 1, skewed - 1));
    }
    std::fs::write(&path, text).expect("the file writes");
    path
}

/// A window on `path`'s grid, with the rail on Columns.
fn rebin_window(path: &std::path::Path) -> Window {
    let boot =
        brightfield_shell::window::Boot::data_file(&path.to_string_lossy()).expect("it opens");
    let mut win = Window::open(boot);
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    win
}

/// A window the re-binning tests drive: the suite's own, or one on a copy
/// of a fixture.
trait Drives {
    fn app(&self) -> &brightfield_shell::window::MeridianApp;
    fn click_at(&mut self, at: egui::Pos2);
    fn frame(&mut self);
}

impl Drives for Window {
    fn app(&self) -> &brightfield_shell::window::MeridianApp {
        &self.app
    }
    fn click_at(&mut self, at: egui::Pos2) {
        self.click(at);
    }
    fn frame(&mut self) {
        self.run(vec![Vec::new()]);
    }
}

impl Drives for OpWindow {
    fn app(&self) -> &brightfield_shell::window::MeridianApp {
        &self.app
    }
    fn click_at(&mut self, at: egui::Pos2) {
        self.click(at);
    }
    fn frame(&mut self) {
        self.run(Vec::new());
    }
}

/// Click `column`'s row, opening or closing its card.
fn toggle_card(win: &mut impl Drives, column: &str) {
    let at = win
        .app()
        .column_explorer_drawn()
        .expect("the explorer drew")
        .rows
        .iter()
        .find(|row| row.column == column)
        .unwrap_or_else(|| panic!("no row for {column}"))
        .name_rect
        .center();
    win.click_at(at);
}

/// What `column`'s open numeric card drew on the last frame.
fn numeric_card(
    win: &impl Drives,
    column: &str,
) -> brightfield_shell::column_explorer::NumericCardDrawn {
    use brightfield_shell::column_explorer::CardParts;
    let drawn = win
        .app()
        .column_explorer_drawn()
        .expect("the explorer drew");
    let card = drawn
        .cards
        .iter()
        .find(|card| card.column == column)
        .unwrap_or_else(|| {
            panic!(
                "no card for {column}: open {:?}, said {:?}",
                win.app().column_explorer_state().open,
                win.app().column_explorer_said()
            )
        });
    let CardParts::Numeric(numeric) = &card.parts else {
        panic!("{column} is numeric: {:?}", card.parts);
    };
    numeric.clone()
}

/// Click `scale` on `column`'s card's switch.
fn pick_scale(
    win: &mut impl Drives,
    column: &str,
    scale: brightfield_shell::grid_scale::GridScale,
) {
    let at = numeric_card(win, column)
        .switch
        .iter()
        .find(|(s, _)| *s == scale)
        .expect("the switch offers the scale")
        .1
        .center();
    win.click_at(at);
}

/// Frames until `column`'s card draws a picture binned again, or says why
/// it cannot.
fn await_picture(
    win: &mut impl Drives,
    column: &str,
) -> brightfield_shell::column_explorer::NumericCardDrawn {
    use brightfield_shell::column_explorer::Picture;
    let started = std::time::Instant::now();
    loop {
        win.frame();
        let card = numeric_card(win, column);
        let said = card.note.as_deref().unwrap_or_default();
        if matches!(card.picture, Picture::Rebinned(_)) || said.starts_with("Could not") {
            return card;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "{column}'s picture never landed: {:?}",
            card.note
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The answer kept for `column` on `scale`: the rows it was read from, and
/// how many rows it binned or why it could not.
fn kept_answer(
    win: &Window,
    column: &str,
    scale: brightfield_engine::RebinScale,
) -> (
    brightfield_shell::explorer_rebin::SessionRows,
    Result<u64, String>,
) {
    win.app
        .explorer_rebins()
        .kept()
        .find(|(key, _)| key.column == column && key.scale == scale)
        .map(|(key, answer)| {
            (
                key.rows.clone(),
                answer.as_ref().map(|r| r.included).map_err(Clone::clone),
            )
        })
        .unwrap_or_else(|| panic!("no answer kept for {column}"))
}

/// The rows of `path` `condition` keeps, counted by DuckDB.
fn count_where(path: &std::path::Path, condition: &str) -> u64 {
    let conn = duckdb::Connection::open_in_memory().expect("a connection");
    let sql = format!(
        "SELECT count(*) FROM '{}' WHERE {condition}",
        path.display()
    );
    conn.query_row(&sql, [], |row| row.get::<_, i64>(0))
        .expect("the count reads") as u64
}

/// **`log` on a positive column bins its values again in log space**, on a
/// worker, over every row; the card draws them, and a frame after that asks
/// nothing more.
#[test]
fn a_log_card_draws_its_column_binned_again_once() {
    use brightfield_shell::column_explorer::Picture;
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("log", 100);
    let mut win = rebin_window(&path);
    toggle_card(&mut win, "pos");
    assert_eq!(numeric_card(&win, "pos").picture, Picture::Linear);
    pick_scale(&mut win, "pos", GridScale::Log);
    let card = await_picture(&mut win, "pos");
    assert_eq!(
        card.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Log)
    );
    let (rows, included) = kept_answer(&win, "pos", brightfield_engine::RebinScale::Log);
    assert_eq!(included, Ok(100));
    assert_eq!(rows.condition, None);
    assert_eq!(rows.data, path);
    for _ in 0..10 {
        win.run(vec![Vec::new()]);
    }
    assert_eq!(win.app.explorer_rebins().started(), 1, "one ask per key");
}

/// **`symlog` bins a column that crosses zero**, -1266 to 14472, keeping
/// every row.
#[test]
fn a_symlog_card_keeps_the_rows_on_both_sides_of_zero() {
    use brightfield_shell::column_explorer::Picture;
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("symlog", 100);
    let mut win = rebin_window(&path);
    toggle_card(&mut win, "signed");
    pick_scale(&mut win, "signed", GridScale::Symlog);
    let card = await_picture(&mut win, "signed");
    assert_eq!(
        card.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Symlog)
    );
    let (_, included) = kept_answer(&win, "signed", brightfield_engine::RebinScale::Symlog);
    assert_eq!(included, Ok(100));
}

/// **`auto` draws a skewed positive column on `log`**, by the grid's one
/// rule, and two open cards are each answered rather than stopping each
/// other.
#[test]
fn auto_reads_a_skewed_column_on_log_and_two_cards_are_both_answered() {
    use brightfield_shell::column_explorer::Picture;
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("auto", 100);
    let mut win = rebin_window(&path);
    toggle_card(&mut win, "skewed");
    toggle_card(&mut win, "signed");
    pick_scale(&mut win, "signed", GridScale::Symlog);
    let skewed = numeric_card(&win, "skewed");
    assert_eq!(skewed.chosen, GridScale::Auto);
    assert_eq!(skewed.resolved, brightfield_spec::layout::ScaleType::Log);
    let skewed = await_picture(&mut win, "skewed");
    let signed = await_picture(&mut win, "signed");
    assert_eq!(
        skewed.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Log)
    );
    assert_eq!(
        signed.picture,
        Picture::Rebinned(brightfield_engine::RebinScale::Symlog)
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        2,
        "neither read restarted"
    );
}

/// **The picture covers the rows the grid's `where` keeps**, and with a
/// `where` that cannot be measured, the whole table the card describes.
#[test]
fn a_log_card_reads_the_rows_the_where_keeps() {
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("where", 100);
    let mut win = rebin_window(&path);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("pos <= 40".to_string()),
            order: None,
        });
    await_rows(&mut win);
    toggle_card(&mut win, "pos");
    pick_scale(&mut win, "pos", GridScale::Log);
    await_picture(&mut win, "pos");
    let (rows, included) = kept_answer(&win, "pos", brightfield_engine::RebinScale::Log);
    assert_eq!(rows.condition.as_deref(), Some("pos <= 40"));
    assert_eq!(included, Ok(count_where(&path, "pos <= 40")));

    // A where whose rows cannot be read shows the whole table's profiles,
    // and a card opened then is read over the whole table: the banner
    // saying the engine refused the where leaves the rail's rows to click.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("no_such_column > 1".to_string()),
            order: None,
        });
    await_rows(&mut win);
    assert_eq!(win.app.column_explorer_said(), Some(WHOLE_TABLE_NOTICE));
    toggle_card(&mut win, "skewed");
    assert!(
        win.app.column_explorer_state().open.contains("skewed"),
        "the click on the rail's row opened no card"
    );
    await_picture(&mut win, "skewed");
    let (rows, included) = kept_answer(&win, "skewed", brightfield_engine::RebinScale::Log);
    assert_eq!(rows.condition, None);
    assert_eq!(included, Ok(100));
}

/// **The banner over a `where` the engine refused stays a banner**: it says
/// the error's first line, short enough to stay inside the window and end
/// above most of the rail, whose rows it would otherwise cover and take
/// the clicks of.
#[test]
fn the_banner_over_a_refused_where_leaves_the_rail_uncovered() {
    use brightfield_workbench::arrangement::INSPECTOR_RAIL;
    let path = rebin_file("refused-banner", 100);
    let mut win = rebin_window(&path);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("no_such_column > 1".to_string()),
            order: None,
        });
    await_rows(&mut win);
    let body = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title.contains("Could not load data"))
        .map(|n| n.body.clone().unwrap_or_default())
        .unwrap_or_else(|| panic!("no refused banner: {}", win.said()));
    assert!(body.contains("no_such_column"), "{body}");
    assert!(!body.contains('\n'), "the body is more than a line: {body}");
    assert!(
        body.chars().count() <= 260,
        "{} characters",
        body.chars().count()
    );
    // Every mark over the where failed: the banner says the first, and how
    // many more did not run when more than one did.
    let failed = win.app.chart_doc().composed.mark_faults.len();
    assert!(failed >= 1, "fixture check: {failed} marks failed");
    if failed > 1 {
        assert!(
            body.ends_with(&format!("({} more marks did not run)", failed - 1)),
            "{body}"
        );
    } else {
        assert!(!body.contains("more marks did not run"), "{body}");
    }
    let rail = win.app.region_rect(INSPECTOR_RAIL).expect("the rail drew");
    let bottom = win
        .drawn
        .iter()
        .filter(|(_, text)| text.contains("Could not load data") || body.contains(text.as_str()))
        .filter(|(_, text)| !text.trim().is_empty())
        .map(|(rect, _)| rect.bottom())
        .fold(f32::MIN, f32::max);
    assert!(bottom > f32::MIN, "the banner drew no text");
    assert!(
        bottom <= win.screen.bottom() && bottom < rail.top() + rail.height() / 2.0,
        "the banner ends at {bottom}, over the rail {rail:?}"
    );
}

/// **An answer to the last document's card is dropped**: what was kept is
/// forgotten and a read under way is stopped as another document opens, even
/// one whose table has the same name, and the new document's card is
/// answered from its own rows.
#[test]
fn a_read_under_way_across_a_document_swap_is_dropped() {
    use brightfield_shell::grid_scale::GridScale;
    let first = rebin_file("swap", 100);
    let mut win = rebin_window(&first);
    toggle_card(&mut win, "pos");
    pick_scale(&mut win, "pos", GridScale::Log);
    await_picture(&mut win, "pos");
    assert_eq!(win.app.explorer_rebins().kept().count(), 1);
    win.app.explorer_rebins().hold(true);
    toggle_card(&mut win, "signed");
    pick_scale(&mut win, "signed", GridScale::Symlog);
    win.run(vec![Vec::new()]);
    assert!(
        win.app.explorer_rebins().is_reading(),
        "the second read is under way"
    );

    // The same file name in another folder: a table of the same name.
    let second = rebin_file_in(
        &scenes::scratch().join("input").join("swap-other"),
        "swap",
        30,
    );
    win.open_path(&second);
    assert!(
        !win.app.explorer_rebins().is_reading(),
        "the swap stopped it"
    );
    assert_eq!(
        win.app.explorer_rebins().kept().count(),
        0,
        "the swap forgot the last document's answers"
    );
    win.settle();
    let second = win
        .app
        .protocol_model()
        .source()
        .expect("the second file is the source")
        .data
        .clone();
    win.app.explorer_rebins().hold(false);
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    if !win.app.column_explorer_state().open.contains("pos") {
        toggle_card(&mut win, "pos");
    }
    if numeric_card(&win, "pos").chosen != GridScale::Log {
        pick_scale(&mut win, "pos", GridScale::Log);
    }
    await_picture(&mut win, "pos");
    let (rows, included) = kept_answer(&win, "pos", brightfield_engine::RebinScale::Log);
    assert_eq!(rows.data, second);
    assert_eq!(included, Ok(30));
    assert!(
        win.app
            .explorer_rebins()
            .kept()
            .all(|(key, _)| key.rows.data == second),
        "an answer for the first document was kept"
    );
}

/// **Nothing is read for a card no one can see**: the Columns tab hidden
/// stops the read under way and starts none, and a closed card asks
/// nothing.
#[test]
fn a_hidden_tab_or_a_closed_card_reads_nothing() {
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("hidden", 100);
    let mut win = rebin_window(&path);
    win.app.explorer_rebins().hold(true);
    toggle_card(&mut win, "pos");
    pick_scale(&mut win, "pos", GridScale::Log);
    win.run(vec![Vec::new()]);
    assert!(win.app.explorer_rebins().is_reading());
    assert_eq!(win.app.explorer_rebins().started(), 1);

    win.app.set_right_rail_tab(RightRailTab::Inspector);
    for _ in 0..5 {
        win.run(vec![Vec::new()]);
    }
    assert!(
        !win.app.explorer_rebins().is_reading(),
        "the hidden tab's read stopped"
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        1,
        "a hidden tab started a read"
    );

    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.run(vec![Vec::new()]);
    win.run(vec![Vec::new()]);
    assert_eq!(
        win.app.explorer_rebins().started(),
        2,
        "the shown card asked again"
    );
    assert!(win.app.explorer_rebins().is_reading());

    toggle_card(&mut win, "pos");
    assert!(!win.app.column_explorer_state().open.contains("pos"));
    for _ in 0..5 {
        win.run(vec![Vec::new()]);
    }
    assert!(
        !win.app.explorer_rebins().is_reading(),
        "the closed card's read stopped"
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        2,
        "a closed card started a read"
    );
    win.app.explorer_rebins().hold(false);
}

/// **After a move to another node the picture reads that node's rows**, the
/// copy the window's session holds.
#[test]
fn a_log_card_after_a_node_move_reads_that_nodes_rows() {
    use brightfield_shell::grid_scale::GridScale;
    let mut win = scenes::two_tables("explorer-rebin-move", &[]);
    scenes::click_grid_under(&mut win, "price_bands");
    toggle_card(&mut win, "total");
    pick_scale(&mut win, "total", GridScale::Log);
    let card = await_picture(&mut win, "total");
    assert_eq!(
        card.picture,
        brightfield_shell::column_explorer::Picture::Rebinned(brightfield_engine::RebinScale::Log),
        "{:?}",
        card.note
    );
    let (rows, included) = kept_answer(&win, "total", brightfield_engine::RebinScale::Log);
    assert_eq!(included, Ok(2));
    assert_ne!(
        rows.data.file_name(),
        Some(std::ffi::OsStr::new("prices.csv")),
        "the picture read the file the window opened, not the node's rows"
    );
    // The rows binned are the ones the card's linear picture describes:
    // `price_bands`' two totals, 7001 and 7002, not `prices`' three.
    let (key, answer) = kept_rebin(&win, "total", brightfield_engine::RebinScale::Log);
    let answer = answer.expect("the totals were read");
    assert_eq!(
        key.profile.1,
        answer.included + answer.excluded_non_positive,
        "the linear and the log picture cover different rows"
    );
    assert_eq!(
        (key.profile.3.as_deref(), key.profile.4.as_deref()),
        (Some("7001"), Some("7002"))
    );
    let (low, high) = (answer.edges[0], answer.edges[answer.edges.len() - 1]);
    assert!(
        (low - 7001.0).abs() < 1e-6 && (high - 7002.0).abs() < 1e-6,
        "the log bins span another table's values: {low} to {high}"
    );
}

/// The key and the whole answer kept for `column` on `scale`.
fn kept_rebin(
    win: &Window,
    column: &str,
    scale: brightfield_engine::RebinScale,
) -> (
    brightfield_shell::explorer_rebin::RebinKey,
    Result<brightfield_engine::NumericRebin, String>,
) {
    win.app
        .explorer_rebins()
        .kept()
        .find(|(key, _)| key.column == column && key.scale == scale)
        .map(|(key, answer)| (key.clone(), answer.clone()))
        .unwrap_or_else(|| panic!("no answer kept for {column}"))
}

/// The committed fixture whose `revenue` holds sterling amounts as text,
/// accounting negatives among them.
const TYPED_FORMATS: &str = include_str!("data/typed_formats.csv");

/// A window on a copy of [`TYPED_FORMATS`] whose column record names
/// `revenue` a currency amount and `downloads` a count, so the open casts
/// `revenue`'s text to a decimal, with the rail on Columns.
fn cast_window() -> Window {
    use brightfield_shell::{column_record, data_file};
    let dir = scenes::scratch()
        .join("input")
        .join(format!("explorer-rebin-cast-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the folder makes");
    let path = dir.join("typed_formats.csv");
    std::fs::write(&path, TYPED_FORMATS).expect("the file writes");
    let mut record = column_record::SourceRecord::default();
    for (column, label) in [
        ("revenue", "finance.currency.amount"),
        ("downloads", "representation.numeric.integer_number"),
    ] {
        record.fields.insert(
            column.to_owned(),
            column_record::FieldRecord {
                label: Some(label.to_owned()),
                nominated: true,
                ..column_record::FieldRecord::default()
            },
        );
    }
    let package = column_record::flat_record_path(&path).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("the record writes");
    let options = data_file::OpenOptions {
        type_source: None,
        ..data_file::OpenOptions::default()
    };
    let boot = brightfield_shell::window::Boot::data_file_with(&path.to_string_lossy(), &options)
        .expect("it opens");
    let mut win = Window::open(boot);
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    win
}

/// **A column cast as the file opens is binned again as cast**: `revenue`,
/// held as text and cast to a decimal, accounting negatives among it, puts
/// in its symlog bins the rows its linear picture covers, over the whole
/// table and under a `where`, whose profile is read through the open's
/// casts.
#[test]
fn a_cast_columns_symlog_picture_covers_the_rows_its_linear_picture_does() {
    use brightfield_engine::RebinScale;
    use brightfield_shell::grid_scale::GridScale;
    let mut win = cast_window();
    toggle_card(&mut win, "revenue");
    pick_scale(&mut win, "revenue", GridScale::Symlog);
    await_picture(&mut win, "revenue");
    let (key, answer) = kept_rebin(&win, "revenue", RebinScale::Symlog);
    assert!(key.profile.0.starts_with("DECIMAL"), "{key:?}");
    let answer = answer.expect("the cast column was read");
    assert_eq!(key.profile.1, 200, "{key:?}");
    assert_eq!(answer.bins.iter().sum::<u64>(), answer.included);
    assert_eq!(answer.included, key.profile.1);
    assert!(
        (answer.edges[0] + 12.0).abs() < 1e-6,
        "the accounting negatives were not read as numbers: {}",
        answer.edges[0]
    );

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("\"downloads\" > 100000".to_string()),
            order: None,
        });
    await_rows(&mut win);
    let started = std::time::Instant::now();
    let (key, answer) = loop {
        win.run(vec![Vec::new()]);
        if let Some((key, answer)) = win
            .app
            .explorer_rebins()
            .kept()
            .find(|(key, _)| key.column == "revenue" && key.rows.condition.is_some())
        {
            break (key.clone(), answer.clone());
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the filtered rows' picture was never read"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let answer = answer.expect("the cast column was read under the where");
    assert!(key.profile.1 > 0 && key.profile.1 < 200, "{key:?}");
    assert_eq!(
        answer.included, key.profile.1,
        "the symlog picture and the profile read under the where differ"
    );
    assert!((answer.edges[0] + 12.0).abs() < 1e-6, "{}", answer.edges[0]);
}

/// **`auto` stays linear and asks for nothing** on a column whose skew is
/// at most 3 (`pos`), or whose least value is not above zero (`zeroed`).
#[test]
fn auto_stays_linear_and_reads_nothing_below_the_skew_or_at_zero() {
    use brightfield_shell::column_explorer::Picture;
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("auto-linear", 100);
    let mut win = rebin_window(&path);
    toggle_card(&mut win, "pos");
    toggle_card(&mut win, "zeroed");
    for _ in 0..5 {
        win.run(vec![Vec::new()]);
    }
    for column in ["pos", "zeroed"] {
        let card = numeric_card(&win, column);
        assert_eq!(card.chosen, GridScale::Auto);
        assert_eq!(
            card.resolved,
            brightfield_spec::layout::ScaleType::Linear,
            "{column}"
        );
        assert_eq!(card.picture, Picture::Linear, "{column}");
    }
    assert!(win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .rebins_wanted
        .is_empty());
    assert_eq!(win.app.explorer_rebins().started(), 0);
    // `zeroed` is skewed enough: its least value alone keeps it linear.
    toggle_card(&mut win, "skewed");
    assert_eq!(
        numeric_card(&win, "skewed").resolved,
        brightfield_spec::layout::ScaleType::Log
    );
}

/// **Cards waiting on a read ask for no frame**: with the first of two log
/// cards' reads held, the second waits, and frame after frame asks nothing
/// more; once the first lands, the second is read and answered.
#[test]
fn two_waiting_log_cards_ask_for_no_frame_until_the_first_lands() {
    use brightfield_shell::column_explorer::Picture;
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("waiting", 100);
    let mut win = rebin_window(&path);
    // `Context::repaint_causes` names what asked for the frame now running,
    // so a frame's own asks are read once the next frame has run. `step`
    // runs a frame and gives the asks of the frame before it.
    let mut asked_before = false;
    let mut step = |win: &mut Window| -> Vec<String> {
        let asked = asked_before;
        win.run(vec![Vec::new()]);
        asked_before = win.repaint_asked;
        if asked {
            win.ctx
                .repaint_causes()
                .iter()
                .map(ToString::to_string)
                .collect()
        } else {
            Vec::new()
        }
    };
    // Settle the opening first: then what asks for frames in a window with
    // no card open is the file watcher's poll, which a loaded machine can
    // see fall due.
    let mut quiet = 0;
    for frame in 0.. {
        quiet = if step(&mut win).is_empty() {
            quiet + 1
        } else {
            0
        };
        if quiet == 3 {
            break;
        }
        assert!(frame < 600, "the opened window never settled");
    }
    let mut idle: Vec<String> = Vec::new();
    for _ in 0..60 {
        idle.extend(step(&mut win));
    }
    win.app.explorer_rebins().hold(true);
    toggle_card(&mut win, "skewed");
    toggle_card(&mut win, "pos");
    pick_scale(&mut win, "pos", GridScale::Log);
    // The window settles once what moved has stopped moving: no frame asks
    // for another but for what an idle window asks. Require three consecutive
    // quiet frames (matching the opening settle loop above) because `step`
    // reports the prior frame's `asked_before` and egui's scrollbar fade-in
    // takes several frames once the second open card overflows the list.
    let mut quiet = 0;
    for frames in 0.. {
        let asked = step(&mut win);
        if asked.iter().all(|cause| idle.contains(cause)) {
            quiet += 1;
            if quiet == 3 {
                break;
            }
        } else {
            quiet = 0;
        }
        assert!(
            frames < 600,
            "the window never stopped asking for frames: {asked:?}"
        );
    }
    assert!(win.app.explorer_rebins().is_reading());
    assert_eq!(win.app.explorer_rebins().started(), 1);
    for frame in 0..10 {
        let asked: Vec<String> = step(&mut win)
            .into_iter()
            .filter(|cause| !idle.contains(cause))
            .collect();
        assert!(
            asked.is_empty(),
            "frame {frame} asked for another: {asked:?}"
        );
        for column in ["skewed", "pos"] {
            assert_eq!(
                numeric_card(&win, column).note.as_deref(),
                Some("Reading the column on a log scale\u{2026}"),
                "{column}"
            );
        }
    }
    win.app.explorer_rebins().hold(false);
    let skewed = await_picture(&mut win, "skewed");
    let pos = await_picture(&mut win, "pos");
    assert_eq!(
        (skewed.picture, pos.picture),
        (
            Picture::Rebinned(brightfield_engine::RebinScale::Log),
            Picture::Rebinned(brightfield_engine::RebinScale::Log)
        )
    );
    assert_eq!(win.app.explorer_rebins().started(), 2);
}

/// **A statement's rows say why they stay linear, and a filter of the
/// loaded table reads the rows it keeps.**
#[test]
fn a_statements_card_reads_a_filter_and_says_why_otherwise() {
    use brightfield_shell::explorer_rebin::NO_CONNECTION_STATEMENT;
    use brightfield_shell::grid_scale::GridScale;
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let table = win.table.clone().expect("the data file's table");
    win.key(egui::Key::Space);
    win.type_text(&format!("select * from {table} where house_age > 28"));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    toggle_card(&mut win, "house_age");
    assert!(win.app.typed_statement().is_some(), "the form stays open");
    pick_scale(&mut win, "house_age", GridScale::Log);
    await_picture(&mut win, "house_age");
    let (rows, included) = kept_answer(&win, "house_age", brightfield_engine::RebinScale::Log);
    assert_eq!(rows.condition.as_deref(), Some("house_age > 28"));
    let data = win
        .app
        .protocol_model()
        .source()
        .expect("a source")
        .data
        .clone();
    assert_eq!(included, Ok(count_where(&data, "house_age > 28")));

    // A statement that is not a filter of the loaded table makes rows no
    // connection keeps.
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.key(egui::Key::Space);
    win.type_text(&format!(
        "select house_age + 1 as older from {table} where house_age > 28"
    ));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.settle();
    toggle_card(&mut win, "older");
    pick_scale(&mut win, "older", GridScale::Log);
    let card = await_picture(&mut win, "older");
    assert_eq!(
        card.note.as_deref(),
        Some(format!("Could not read the log scale: {NO_CONNECTION_STATEMENT}").as_str())
    );
    assert_eq!(
        card.picture,
        brightfield_shell::column_explorer::Picture::Linear
    );
    assert_eq!(win.app.explorer_rebins().started(), 0);
}

/// **An unrun step's preview says why its card stays linear**, and reads
/// nothing.
#[test]
fn an_unrun_steps_card_says_why_it_stays_linear() {
    use brightfield_shell::explorer_rebin::NO_CONNECTION_PREVIEW;
    use brightfield_shell::grid_scale::GridScale;
    let mut win = OpWindow::on_copy_prepared("california_housing_sample.csv", an_unrun_filter);
    win.show_grid_of("old");
    let started = std::time::Instant::now();
    while win.app.column_explorer_said() != Some(UNRUN_NOTICE) {
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(Vec::new());
    }
    toggle_card(&mut win, "house_age");
    pick_scale(&mut win, "house_age", GridScale::Log);
    let card = await_picture(&mut win, "house_age");
    assert_eq!(
        card.note.as_deref(),
        Some(format!("Could not read the log scale: {NO_CONNECTION_PREVIEW}").as_str())
    );
    assert_eq!(win.app.explorer_rebins().started(), 0);
}

/// **A log card is not left waiting on a session a shelf preview took away.**
/// A shelf preview is put up between the frame a card asks for its picture
/// and the frame that would start its read. The Columns tab is drawn only
/// over the grid, where no hero pane holds the keys, so the next frame backs
/// out of the preview at its head, before the card's read is asked of the
/// session: the session asked of is the one drawn, nothing is refused, and
/// the read starts on that frame with no input.
#[test]
fn a_card_asked_for_under_a_shelf_preview_is_read_on_the_next_frame() {
    use brightfield_shell::grid_scale::GridScale;
    use brightfield_workbench::channel::ShelfChannel;
    let path = rebin_file("put-back", 100);
    let mut win = rebin_window(&path);
    let table = win
        .app
        .protocol_model()
        .source()
        .expect("a data file's protocol")
        .profiles
        .clone();
    toggle_card(&mut win, "pos");
    assert_eq!(win.app.explorer_rebins().started(), 0);
    let at = numeric_card(&win, "pos")
        .switch
        .iter()
        .find(|(s, _)| *s == GridScale::Log)
        .expect("the switch offers log")
        .1
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    win.run(vec![
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ]);
    assert_eq!(
        win.app.explorer_rebins().started(),
        0,
        "fixture check: the read started before the preview could be put up"
    );
    assert!(
        win.app
            .chart_doc_mut()
            .preview_shelf_column(0, ShelfChannel::X, "signed", &table),
        "fixture check: the shelf drew no preview"
    );
    win.run(vec![Vec::new()]);
    assert!(
        win.app.chart_doc().shelf_preview().is_none(),
        "the preview stood over the grid, where no hero pane holds the keys"
    );
    assert!(
        !win.app.explorer_rebins().refuses_any(),
        "the card's read was refused, so it waits on a session put back"
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        1,
        "the frame after the preview started no read"
    );
}

/// **`z c` puts the column picked in the Columns tab on colour once the
/// navigator holds the keys.** A click on a row selects the column and puts
/// the Outline's cursor on it; the chart is shown, the keys are given to the
/// navigator, where `z c` is bound, and it colours the hero by that column.
#[test]
fn z_c_puts_the_column_picked_in_the_columns_tab_on_colour_from_the_navigator() {
    use brightfield_render::channel::Channel;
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
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some("house_age")
    );
    let fill = |win: &Window| {
        win.app.chart_doc().composed.plots[0]
            .hover
            .as_ref()
            .and_then(|layer| layer.column(Channel::Fill).map(str::to_owned))
    };
    win.press("cmd-alt-c");
    assert_ne!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "fixture check: the chart is not on the canvas"
    );
    assert_ne!(
        fill(&win).as_deref(),
        Some("house_age"),
        "fixture check: the hero is already coloured by house_age"
    );
    // `z c` is the Outline's chord: the keys go to the navigator, where the
    // Outline's cursor followed the column the tab picked.
    assert_eq!(
        win.app.protocol_model().outline_column(),
        Some("house_age"),
        "the Outline's cursor did not follow the column the Columns tab picked"
    );
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::protocol::OUTLINE
    )));
    win.settle();
    win.press("z c");
    assert_eq!(
        fill(&win).as_deref(),
        Some("house_age"),
        "z c did not colour the hero by the column picked in the Columns tab"
    );
}

/// **The order picked in the Columns tab comes back with the document.** A
/// click on the tab's `name` sort word lists the columns by name; the
/// document is saved, another file is opened, and the saved one reopened:
/// the tab's own rows read in name order again.
#[test]
fn a_sort_picked_in_the_columns_tab_comes_back_when_the_document_is_reopened() {
    use brightfield_workbench::persist::SortField;
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    let source = rows(&win);
    let mut by_name = source.clone();
    by_name.sort_by_key(|c| c.to_lowercase());
    assert_ne!(
        source, by_name,
        "fixture check: the file is already in name order"
    );
    let at = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .sort_words
        .iter()
        .find(|(field, _)| *field == SortField::Name)
        .expect("the tab offers a name sort")
        .1
        .center();
    win.click(at);
    assert_eq!(
        rows(&win),
        by_name,
        "the name sort did not order the tab's rows"
    );

    let manifest = win
        .app
        .save_protocol(&win.ctx)
        .expect("a Protocol to save")
        .expect("the Save writes");
    let other = rebin_file("sort-other", 10);
    win.app.open_data_file(&win.ctx, &other.to_string_lossy());
    win.settle();
    assert_ne!(
        win.app.grid_sort().field,
        SortField::Name,
        "fixture check: the other file took the first one's order"
    );
    win.app
        .open_protocol_path(&win.ctx, &manifest.to_string_lossy());
    win.settle();
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    if win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
    }
    await_rows(&mut win);
    assert_eq!(
        rows(&win),
        by_name,
        "the reopened document's Columns tab lists its columns out of the order picked"
    );
}

/// **A log card refused under a shelf preview in the split is read once the
/// preview is backed out of.** The hero and the grid pane share the canvas,
/// the Columns tab describes the grid, and the hero holds the keys with its
/// x list open. One frame brings the click on the card's log switch and the
/// `j` that previews the next column, so the preview stands when the next
/// frame's head builds the card's read, which is refused against the
/// preview's session. That frame backs out of the preview (the click landed
/// off the band), puts the drawn session back and asks for one more frame;
/// with no further input, the read starts on it.
#[test]
fn a_card_refused_under_a_shelf_preview_in_the_split_is_read_once_backed_out() {
    use brightfield_shell::grid_scale::GridScale;
    let path = rebin_file("put-back-split", 100);
    let mut win = rebin_window(&path);
    win.app.open_queue().ask_verb("show-chart");
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(
        win.app.canvas_panes().pane("grid").is_some(),
        "fixture check: the grid pane is not beside the hero"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    toggle_card(&mut win, "pos");
    let at = numeric_card(&win, "pos")
        .switch
        .iter()
        .find(|(s, _)| *s == GridScale::Log)
        .expect("the switch offers log")
        .1
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    assert!(win.app.focus_pane(brightfield_workbench::PaneKey::new(
        brightfield_shell::app::CHART
    )));
    win.settle();
    win.press("e");
    win.press("x");
    assert!(
        win.app.protocol_model().column_list().is_some(),
        "fixture check: x's list is not open"
    );
    let mut release_and_j = vec![button(false)];
    release_and_j.extend(scenes::events_for("j").pop().expect("j").1);
    win.run(vec![
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        release_and_j,
    ]);
    assert!(
        win.app.chart_doc().shelf_preview().is_some(),
        "fixture check: `j` previewed no column"
    );
    assert_eq!(win.app.explorer_rebins().started(), 0);

    win.run(vec![Vec::new()]);
    assert!(
        win.app.explorer_rebins().refuses_any(),
        "fixture check: the card's read was not refused under the preview"
    );
    assert!(
        win.app.chart_doc().shelf_preview().is_none(),
        "fixture check: the preview was not backed out of"
    );
    assert!(
        win.repaint_asked,
        "the frame that put the session back asked for no other, so the refused card waits for input"
    );
    win.run(vec![Vec::new()]);
    assert_eq!(
        win.app.explorer_rebins().started(),
        1,
        "the frame after the session was put back started no read"
    );
    assert!(!win.app.explorer_rebins().refuses_any());
}

/// **With the right rail shut, the greyed sentence still points at a tab
/// the reader can open**: the shut rail's stub is named Columns, and its key
/// opens the rail on the Columns tab with the explorer drawn, so "open
/// Columns in the right rail and pick one" stays true where it is shown.
#[test]
fn with_the_rail_shut_the_rails_key_opens_the_columns_tab_the_sentence_names() {
    const VERB: &str = "put-column-on-colour";
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    let sentence = match win.app.availability_of(VERB) {
        Some(brightfield_keys::Availability::Missing(sentence)) => sentence,
        other => panic!("with no column picked the command reads {other:?}"),
    };
    assert!(
        sentence.contains("Open Columns in the inspector on the right"),
        "the greyed sentence reads {sentence:?}"
    );
    assert!(
        win.app.column_explorer_drawn().is_none(),
        "fixture check: the shut rail drew the explorer"
    );
    assert_eq!(
        win.app.rail_pane_title(INSPECTOR_RAIL).as_deref(),
        Some("Columns"),
        "the shut rail's stub does not name the tab the sentence points at"
    );

    win.press("cmd-alt-b");
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the rail's key did not open the rail"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert!(
        win.app
            .column_explorer_drawn()
            .is_some_and(|drawn| !drawn.rows.is_empty()),
        "the rail opened without the Columns tab's rows"
    );
}

/// **Over a chart with the rail shut on Inspector, the greyed sentence says
/// how to reach the Columns tab, and following it makes the command
/// available.** The sentence names the rail and the tab rather than a tab on
/// show: open the right rail, click Columns, click a row.
#[test]
fn over_a_chart_the_greyed_sentence_says_how_to_reach_columns() {
    const VERB: &str = "put-column-on-colour";
    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    win.app.set_right_rail_tab(RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app.split_partner().is_none(),
        "fixture check: the chart opened split"
    );
    if !win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    let sentence = match win.app.availability_of(VERB) {
        Some(brightfield_keys::Availability::Missing(sentence)) => sentence,
        other => panic!("with no column picked the command reads {other:?}"),
    };
    assert!(
        sentence.contains("Open Columns in the inspector on the right"),
        "the greyed sentence does not say how to reach the Columns tab: {sentence:?}"
    );

    // Follow it with real input: the rail's key, the Columns tab, a row.
    win.press("cmd-alt-b");
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the rail did not open"
    );
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Inspector,
        "fixture check: the rail did not open on the tab the reader picked"
    );
    let columns = win
        .app
        .named_controls()
        .iter()
        .find(|control| control.name.starts_with("Columns"))
        .map(|control| control.rect.center())
        .expect("the open rail names a Columns tab");
    win.click(columns);
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let row = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "house_age"))
        .expect("the Columns tab drew a house_age row over the dashboard")
        .name_rect
        .center();
    win.click(row);
    assert_eq!(
        win.app.availability_of(VERB),
        Some(brightfield_keys::Availability::Available),
        "following the sentence left the command greyed"
    );
}

/// **A column picked in the Columns tab is put on colour from the ribbon**,
/// by pointer alone. Over a chart and its rows the right rail shows the Columns
/// tab, and the chart's tab greys `Put column on colour` with a sentence that
/// points at it; a click on a row there picks the column, the chart is
/// shown, and a click on the command colours the hero by it.
#[test]
fn a_column_picked_in_the_columns_tab_is_put_on_colour_from_the_ribbon() {
    use brightfield_render::channel::Channel;
    use brightfield_shell::ribbon::RibbonPick;
    const VERB: &str = "put-column-on-colour";
    let ribbon_tab = |win: &Window| {
        win.app
            .ribbon_tab_rects()
            .iter()
            .find(|(pick, _)| *pick == RibbonPick::Context)
            .map(|(_, rect)| rect.center())
            .expect("the title band drew the chart's tab")
    };
    // At this width the tab's last commands stand under `More (N)`.
    let command = |win: &mut Window| {
        let more = win.app.ribbon_overflow_rect().expect("the row has a More");
        win.click(more.center());
        win.settle();
        let menu = win.app.ribbon_overflow_menu_rect().expect("More opened");
        win.drawn
            .iter()
            .find(|(rect, text)| menu.contains(rect.center()) && text == "Put column on colour")
            .map(|(rect, _)| rect.center())
            .expect("the chart's tab lists Put column on colour")
    };
    let fill = |win: &Window| {
        win.app.chart_doc().composed.plots[0]
            .hover
            .as_ref()
            .and_then(|layer| layer.column(Channel::Fill).map(str::to_owned))
    };

    let mut win = scenes::data_file();
    win.press("cmd-alt-c");
    let at = ribbon_tab(&win);
    win.click(at);
    // Greyed, and the sentence is true where it is shown: the Columns tab is
    // open in the right rail, beside the hero.
    let sentence = match win.app.availability_of(VERB) {
        Some(brightfield_keys::Availability::Missing(sentence)) => sentence,
        other => panic!("with no column picked the command reads {other:?}"),
    };
    assert!(
        sentence.contains("Open Columns in the inspector on the right"),
        "the greyed sentence reads {sentence:?}"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let row = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "house_age"))
        .expect("the Columns tab the sentence names is drawn, with a house_age row")
        .name_rect
        .center();
    win.click(row);
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some("house_age")
    );
    assert_ne!(fill(&win).as_deref(), Some("house_age"));
    let at = ribbon_tab(&win);
    win.click(at);
    win.applied.clear();
    let at = command(&mut win);
    win.click(at);
    assert!(
        win.applied.contains(&VERB),
        "the click applied {:?}",
        win.applied
    );
    assert_eq!(
        fill(&win).as_deref(),
        Some("house_age"),
        "the ribbon did not colour the hero by the column picked in the Columns tab"
    );
}

/// **A tab the reader picks during an ask stands when the ask ends.** With the
/// rail shut on Columns, a foot field opens it on Inspector; a click on
/// `Columns` in the strip is the reader's own pick, so Esc ends the ask with
/// the rail open on Columns, and a row's click there opens its card.
#[test]
fn a_tab_picked_during_a_foot_field_stands_after_esc() {
    let mut win = OpWindow::on_copy_of("california_housing_sample.csv");
    win.cursor_on("house_age");
    shut_on_columns(&mut win);
    win.palette("filter-rows-at-cursor");
    assert!(win.app.chart_doc().foot_asking().is_some());
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);

    let columns = win
        .app
        .named_controls()
        .iter()
        .find(|control| control.name.starts_with("Columns"))
        .expect("the strip names Columns")
        .rect
        .center();
    win.click(columns);
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    win.key(egui::Key::Escape);
    assert!(
        win.app.chart_doc().foot_asking().is_none(),
        "Esc ended the ask"
    );
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the ask's end shut the rail the reader had picked a tab in"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);

    let row = win
        .app
        .column_explorer_drawn()
        .and_then(|drawn| drawn.rows.iter().find(|row| row.column == "median_income"))
        .expect("the tab lists median_income")
        .name_rect
        .center();
    win.click(row);
    assert!(
        win.app.column_explorer_drawn().is_some_and(|drawn| drawn
            .cards
            .iter()
            .any(|card| card.column == "median_income")),
        "the card opened"
    );
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);

    // With the ask over, the tab follows the canvas again.
    win.graph_to_canvas();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
}

/// **Column profile summaries clamp approximate distinct counts to the table's
/// row count and mark estimates with `~` while leaving exact counts unmarked.**
///
/// Driven end to end through `egui_kittest::Harness` over a 5,000-row CSV whose
/// raw DuckDB `approx_count_distinct(name)` genuinely overshoots 5,000 (held by
/// the vacuity guard before opening the window).
#[test]
fn kittest_column_explorer_clamps_and_qualifies_approximate_distinct_counts() {
    use std::fmt::Write as _;

    use brightfield_shell::column_explorer::{CardParts, CategoryValue, VisualKind};
    use brightfield_shell::design::Mode;
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};
    use egui_kittest::kittest::Queryable as _;

    const ROW_COUNT: u64 = 5_000;

    let dir = tempfile::tempdir().expect("tempdir for distinct-count fixture");
    let csv = dir.path().join("approx_distinct.csv");
    let mut body = String::from("id,name,region,bucket\n");
    for i in 0..ROW_COUNT {
        let _ = writeln!(body, "{i},row_{i},grp_{},b_{}", i % 5, i % 40);
    }
    std::fs::write(&csv, body).expect("write approx_distinct.csv");

    // Vacuity guard: confirm DuckDB's raw `approx_count_distinct(name)`
    // genuinely overshoots ROW_COUNT on this CSV so clamping is exercised.
    let raw_est: i64 = {
        let conn = duckdb::Connection::open_in_memory().expect("in-memory DuckDB");
        let quoted = csv.to_string_lossy().replace('\'', "''");
        conn.query_row(
            &format!(
                "SELECT CAST(approx_count_distinct(name) AS BIGINT) \
                 FROM read_csv_auto('{quoted}', header = true)"
            ),
            [],
            |r| r.get(0),
        )
        .expect("raw approx_count_distinct query")
    };
    assert!(
        raw_est > ROW_COUNT as i64,
        "vacuity guard: expected raw approx_count_distinct(name) to overshoot \
         {ROW_COUNT}, got {raw_est}"
    );

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open approx_distinct.csv");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.open_queue().ask_verb("show-grid");

    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);

    let started = std::time::Instant::now();
    loop {
        harness.step();
        let ready = !harness.state().grid_rows_profile_under_way()
            && harness
                .state()
                .column_explorer_drawn()
                .is_some_and(|d| d.rows.len() == 4);
        if ready {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "Columns tab never settled over approx_distinct.csv"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    harness.step();
    harness.step();

    assert_eq!(harness.state().right_rail_tab(), RightRailTab::Columns);
    assert!(
        harness.query_by_label("name").is_some(),
        "AccessKit exposes the Column Explorer row for name"
    );

    // Closed rows: high-cardinality approximate column carries `~` and never
    // exceeds row count; exact low-cardinality cardinality column carries no `~`.
    let closed = harness
        .state()
        .column_explorer_drawn()
        .expect("explorer drew")
        .clone();
    let closed_row = |col: &str| {
        closed
            .rows
            .iter()
            .find(|r| r.column == col)
            .unwrap_or_else(|| panic!("missing closed row for {col}"))
    };
    let name_row = closed_row("name");
    assert_eq!(name_row.visual, VisualKind::Cardinality);
    assert_eq!(
        name_row.summary, "~5K",
        "overshooting approx_count_distinct ({raw_est}) must clamp to 5,000 and carry ~"
    );
    let bucket_row = closed_row("bucket");
    assert_eq!(bucket_row.visual, VisualKind::Cardinality);
    assert_eq!(
        bucket_row.summary, "40",
        "exact 40-value column carries no ~"
    );

    let parse_distinct_header = |text: &str| -> (bool, u64) {
        let count_part = text
            .strip_suffix(" distinct")
            .unwrap_or_else(|| panic!("expected '<count> distinct', got {text:?}"));
        let (approx, digits) = match count_part.strip_prefix('~') {
            Some(rest) => (true, rest),
            None => (false, count_part),
        };
        let parsed: u64 = digits
            .replace(',', "")
            .parse()
            .unwrap_or_else(|e| panic!("unparseable distinct count in {text:?}: {e}"));
        (approx, parsed)
    };

    let click_row = |harness: &mut egui_kittest::Harness<'_, MeridianApp>, col: &str| {
        let pos = harness
            .state()
            .column_explorer_drawn()
            .and_then(|d| d.rows.iter().find(|r| r.column == col))
            .unwrap_or_else(|| panic!("no row drawn for {col}"))
            .name_rect
            .center();
        harness.input_mut().events.extend([
            egui::Event::PointerMoved(pos),
            crate::support::harness::button(pos, true),
            crate::support::harness::button(pos, false),
        ]);
        harness.step();
        harness.step();
    };

    // Open each card in turn and assert distinct <= ROW_COUNT and approximate
    // qualification matches exactness.
    for (col, expect_approx, expect_count, expect_text, expect_other) in [
        (
            "name",
            true,
            ROW_COUNT,
            "~5,000 distinct",
            Some("Other (~4,990 values)"),
        ),
        ("region", false, 5, "5 distinct", None),
        (
            "bucket",
            false,
            40,
            "40 distinct",
            Some("Other (30 values)"),
        ),
        ("id", false, ROW_COUNT, "5,000 distinct", None),
    ] {
        click_row(&mut harness, col);
        let drawn = harness
            .state()
            .column_explorer_drawn()
            .expect("explorer drew")
            .clone();
        let card = drawn
            .cards
            .iter()
            .find(|c| c.column == col)
            .unwrap_or_else(|| panic!("clicking {col} opened no card"));
        assert_eq!(card.header.distinct, expect_text);
        let (approx, count) = parse_distinct_header(&card.header.distinct);
        assert_eq!(
            approx, expect_approx,
            "{col}: approximate qualifier mismatch"
        );
        assert_eq!(count, expect_count, "{col}: distinct count mismatch");
        assert!(
            count <= ROW_COUNT,
            "{col}: displayed distinct count {count} exceeds row count {ROW_COUNT}"
        );

        if let Some(expected_other) = expect_other {
            let CardParts::Categorical(rows) = &card.parts else {
                panic!("{col} expected categorical card");
            };
            let other = rows
                .iter()
                .find(|r| matches!(r.value, CategoryValue::Other { .. }))
                .unwrap_or_else(|| panic!("{col} expected Other row"));
            assert_eq!(other.label, expected_other);
            if let CategoryValue::Other { values } = other.value {
                assert!(
                    values <= ROW_COUNT,
                    "{col}: Other value count {values} exceeds row count {ROW_COUNT}"
                );
            }
        }

        // Close the card before opening the next so every row stays on screen.
        click_row(&mut harness, col);
    }

    // Grid header band: every displayed distinct count stays at or below ROW_COUNT.
    let grid = harness
        .state()
        .chart_doc()
        .grid_drawn()
        .expect("grid drew its header band");
    for cell in &grid.band {
        if let Some(d) = cell.distinct {
            assert!(
                d <= ROW_COUNT,
                "band distinct count for {} ({d}) exceeds {ROW_COUNT}",
                cell.name
            );
        }
        if let Some(stats) = &cell.stats {
            assert!(
                stats.distinct <= ROW_COUNT,
                "full band distinct count for {} ({}) exceeds {ROW_COUNT}",
                cell.name,
                stats.distinct
            );
        }
    }
    let id_band = grid.band_named("id").expect("grid band drew id");
    assert!(
        id_band.hover_text.contains("5,000 distinct"),
        "compact header hover carries clamped distinct count, got {:?}",
        id_band.hover_text
    );
}

/// Write a 14-column global airports CSV with coordinates for mini-map tests.
fn write_airports_14_col_csv(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bf-column-explorer-minimap-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("airports.csv");
    let mut csv = String::from(
        "airport_id,name,city,country,iata,icao,latitude,longitude,altitude,utc_offset,dst,tz,airport_type,source\n",
    );
    let rows = [
        (
            1,
            "Sydney Kingsford Smith",
            "Sydney",
            "Australia",
            "SYD",
            "YSSY",
            -33.9461,
            151.1772,
            21,
            10.0,
            "O",
            "Australia/Sydney",
        ),
        (
            2,
            "Melbourne Tullamarine",
            "Melbourne",
            "Australia",
            "MEL",
            "YMML",
            -37.6733,
            144.8433,
            434,
            10.0,
            "O",
            "Australia/Melbourne",
        ),
        (
            3,
            "London Heathrow",
            "London",
            "United Kingdom",
            "LHR",
            "EGLL",
            51.4775,
            -0.4614,
            83,
            0.0,
            "E",
            "Europe/London",
        ),
        (
            4,
            "John F Kennedy",
            "New York",
            "United States",
            "JFK",
            "KJFK",
            40.6398,
            -73.7789,
            13,
            -5.0,
            "A",
            "America/New_York",
        ),
        (
            5,
            "Los Angeles Intl",
            "Los Angeles",
            "United States",
            "LAX",
            "KLAX",
            33.9425,
            -118.4081,
            125,
            -8.0,
            "A",
            "America/Los_Angeles",
        ),
        (
            6,
            "Tokyo Haneda",
            "Tokyo",
            "Japan",
            "HND",
            "RJTT",
            35.5523,
            139.7797,
            35,
            9.0,
            "U",
            "Asia/Tokyo",
        ),
        (
            7,
            "Singapore Changi",
            "Singapore",
            "Singapore",
            "SIN",
            "WSSS",
            1.3502,
            103.9944,
            22,
            8.0,
            "N",
            "Asia/Singapore",
        ),
        (
            8,
            "Paris Charles de Gaulle",
            "Paris",
            "France",
            "CDG",
            "LFPG",
            49.0128,
            2.5500,
            392,
            1.0,
            "E",
            "Europe/Paris",
        ),
        (
            9,
            "Frankfurt Main",
            "Frankfurt",
            "Germany",
            "FRA",
            "EDDF",
            50.0333,
            8.5706,
            364,
            1.0,
            "E",
            "Europe/Berlin",
        ),
        (
            10,
            "Sao Paulo Guarulhos",
            "Sao Paulo",
            "Brazil",
            "GRU",
            "SBGR",
            -23.4356,
            -46.4731,
            2459,
            -3.0,
            "S",
            "America/Sao_Paulo",
        ),
        (
            11,
            "Johannesburg OR Tambo",
            "Johannesburg",
            "South Africa",
            "JNB",
            "FAOR",
            -26.1392,
            28.2460,
            5558,
            2.0,
            "U",
            "Africa/Johannesburg",
        ),
        (
            12,
            "Toronto Pearson",
            "Toronto",
            "Canada",
            "YYZ",
            "CYYZ",
            43.6772,
            -79.6306,
            569,
            -5.0,
            "A",
            "America/Toronto",
        ),
        (
            13,
            "Dubai Intl",
            "Dubai",
            "United Arab Emirates",
            "DXB",
            "OMDB",
            25.2528,
            55.3644,
            62,
            4.0,
            "U",
            "Asia/Dubai",
        ),
        (
            14,
            "Svalbard Longyear",
            "Longyearbyen",
            "Norway",
            "LYR",
            "ENSB",
            78.2461,
            15.4656,
            94,
            1.0,
            "E",
            "Arctic/Longyearbyen",
        ),
        (
            15,
            "Regional Strip",
            "Alice Springs",
            "Australia",
            "\\N",
            "YBAS",
            -23.8067,
            133.9022,
            1789,
            9.5,
            "N",
            "Australia/Darwin",
        ),
    ];
    for (id, name, city, country, iata, icao, lat, lon, alt, utc, dst, tz) in rows {
        csv.push_str(&format!(
            "{id},{name},{city},{country},{iata},{icao},{lat},{lon},{alt},{utc},{dst},{tz},airport,OurAirports\n"
        ));
    }
    std::fs::write(&path, csv).expect("write airports csv");
    path
}

/// **The auto-chart mini-map card renders pinned at the top of the Columns tab,
/// collapses to a 1-line bar exposing all 14 rows without scroll, and is
/// omitted when a table has no auto-chart.**
#[test]
fn mini_map_renders_pinned_at_top_of_columns_and_collapses_to_one_line() {
    let csv = write_airports_14_col_csv("pinned-collapse");
    let boot = brightfield_shell::window::Boot::data_file(csv.to_str().expect("utf-8 path"))
        .expect("open airports csv");
    let mut win = Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    let card = win
        .app
        .mini_map_card_drawn()
        .expect("coordinate CSV should draw the pinned mini-map card")
        .clone();
    let explorer = win
        .app
        .column_explorer_drawn()
        .expect("Column Explorer drew beneath the mini-map card")
        .clone();

    assert!(!card.collapsed, "mini-map card should start expanded");
    assert!(
        card.rect.bottom() <= explorer.rect.top() + 0.5,
        "mini-map card ({:?}) must sit pinned above Column Explorer ({:?})",
        card.rect,
        explorer.rect
    );
    let preview = card
        .preview_rect
        .expect("expanded mini-map card must draw a preview canvas");
    assert!(
        (preview.height() - brightfield_shell::mini_map_card::PREVIEW_HEIGHT).abs() <= 1.0,
        "mini-map preview height should be ~{} pt, got {}",
        brightfield_shell::mini_map_card::PREVIEW_HEIGHT,
        preview.height()
    );
    assert!(
        card.title.contains('\u{d7}') || card.title == "Map",
        "expected plain map title for coordinate table, got {:?}",
        card.title
    );

    // HERO_PLOT is composed once at mini dimensions with axes stripped and the
    // bundled geographic backdrop preserved.
    let doc = win.app.chart_doc();
    assert_eq!(doc.composed_plots(), 1, "only HERO_PLOT should be composed");
    let hero = &doc.composed.plots[0];
    assert!(
        hero.axes.x.is_none() && hero.axes.y.is_none(),
        "mini-map HERO_PLOT should strip axes, got {:?}",
        hero.axes
    );
    assert!(
        hero.marks.contains(&brightfield_spec::vocab::MarkKind::Geo)
            && hero.marks.contains(&brightfield_spec::vocab::MarkKind::Dot),
        "geo point map mini-map must preserve bundled country backdrop and point layer, got {:?}",
        hero.marks
    );
    assert!(
        (hero.rect.height as f32 - brightfield_shell::mini_map_card::PREVIEW_HEIGHT).abs() <= 2.0,
        "HERO_PLOT should compose at mini-card height, got {}",
        hero.rect.height
    );

    // Every click-sensing control on the mini-map card is registered in named_controls.
    let named = win.app.named_controls();
    assert!(!card.controls.is_empty());
    for control in &card.controls {
        assert!(
            named.contains(control),
            "mini-map control {:?} missing from named_controls",
            control.name
        );
    }

    // Clicking the collapse chevron shrinks the card to a ~26 pt 1-line bar and
    // exposes all 14 column rows without scrolling.
    let toggle = card
        .toggle_rect
        .expect("mini-map card must draw a collapse chevron");
    win.click(toggle.center());
    assert!(
        win.app.mini_map_card_state().collapsed,
        "clicking chevron should collapse mini-map card"
    );
    let collapsed = win
        .app
        .mini_map_card_drawn()
        .expect("collapsed mini-map card should remain visible as a 1-line bar")
        .clone();
    assert!(collapsed.collapsed);
    assert!(
        collapsed.preview_rect.is_none(),
        "collapsed mini-map card must not draw a preview"
    );
    assert!(
        (collapsed.rect.height() - brightfield_shell::mini_map_card::HEADER_HEIGHT).abs() <= 1.0,
        "collapsed mini-map bar should be ~26 pt, got {}",
        collapsed.rect.height()
    );
    let explorer_after = win
        .app
        .column_explorer_drawn()
        .expect("Column Explorer drew below collapsed bar");
    assert_eq!(
        explorer_after.rows.len(),
        14,
        "collapsing the mini-map card should expose all 14 rows without scroll"
    );
    assert_eq!(explorer_after.scroll, 0.0);

    // Clicking the chevron again restores the expanded preview.
    let toggle_again = collapsed
        .toggle_rect
        .expect("collapsed bar must keep its toggle chevron");
    win.click(toggle_again.center());
    assert!(!win.app.mini_map_card_state().collapsed);
    assert!(
        win.app
            .mini_map_card_drawn()
            .and_then(|c| c.preview_rect)
            .is_some(),
        "expanding chevron should restore the preview"
    );

    // Clearing tile_columns on the held table's live chart (mirroring a
    // non-tile-grid authored chart) while the table remains Held and the
    // Columns tab stays active must omit the mini-map card via `has_auto_hero()`.
    win.app.chart_doc_mut().set_tile_columns(Vec::new());
    win.settle();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert!(
        win.app.column_explorer_drawn().is_some(),
        "held table must still draw the Column Explorer"
    );
    assert!(
        !win.app.chart_doc().has_auto_hero(),
        "a ChartDoc without tile_columns has no auto-hero"
    );
    assert!(
        win.app.mini_map_card_drawn().is_none(),
        "a held table whose ChartDoc has no auto-hero must omit the mini-map card"
    );

    // An unrun step's preview table (which is not a held table) also omits the
    // mini-map card.
    let mut no_chart = OpWindow::on_copy_prepared("california_housing_sample.csv", an_unrun_filter);
    no_chart.show_grid_of("old");
    let started = std::time::Instant::now();
    while no_chart.app.column_explorer_said() != Some(UNRUN_NOTICE) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the explorer never settled on the unrun preview: {:?}",
            no_chart.app.column_explorer_said()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        no_chart.run(Vec::new());
    }
    assert_eq!(no_chart.app.right_rail_tab(), RightRailTab::Columns);
    assert!(
        no_chart.app.mini_map_card_drawn().is_none(),
        "an unrun step preview must omit the mini-map card"
    );
}

/// The mini-map opens the chart it pictures at full width where another chart
/// reads the table too, while the Chart command asks which one is meant.
#[test]
fn the_mini_map_opens_the_chart_it_pictures_among_several() {
    let saved = "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";
    let mut win = scenes::two_tables("minimap-several", &[("charts/a.yaml", saved)]);
    win.press("cmd-alt-g");
    win.settle();
    win.press("cmd-alt-c");
    assert_eq!(
        win.app.open_overlay(),
        Some("which-chart"),
        "one chart alone reads the table: {}",
        win.said()
    );
    win.key(egui::Key::Escape);
    win.settle();
    let held = win.app.protocol_model().held_chart().cloned();
    let preview = win
        .app
        .mini_map_card_drawn()
        .and_then(|c| c.preview_rect)
        .expect("no mini-map stands over the grid's columns");
    win.click(preview.center());
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    match win.app.canvas_holds() {
        brightfield_shell::window::CanvasHolds::Dashboard { node, .. } => {
            assert_eq!(Some(node), held.as_ref(), "another chart opened");
        }
        other => panic!("the canvas holds {other:?}"),
    }
    assert!(win.app.split_partner().is_none());
}

/// **Clicking the mini-map preview or `Expand ↗` opens the Chart view with the
/// hero chart at full width over its rows, and hides the card; returning to
/// Grid brings the card back as it was, open or collapsed.**
#[test]
fn clicking_the_mini_map_opens_the_chart_at_full_width_and_hides_the_card() {
    let csv = write_airports_14_col_csv("expand-autohide");
    let boot = brightfield_shell::window::Boot::data_file(csv.to_str().expect("utf-8 path"))
        .expect("open airports csv");
    let mut win = Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    // A click on the preview opens the Chart view, and the card goes.
    let preview = win
        .app
        .mini_map_card_drawn()
        .and_then(|c| c.preview_rect)
        .expect("mini-map preview should draw on Grid-only Screen 1");
    win.click(preview.center());

    assert!(
        matches!(
            win.app.canvas_holds(),
            brightfield_shell::window::CanvasHolds::Dashboard { .. }
        ),
        "clicking mini-map preview should open Chart view, got {:?}",
        win.app.canvas_holds()
    );
    assert!(
        win.app.split_partner().is_none() && win.app.rows_beneath(),
        "clicking mini-map preview should open the chart over its rows, not beside them"
    );
    assert!(
        win.app.mini_map_card_drawn().is_none(),
        "mini-map card must auto-hide while Chart view shows the full hero chart"
    );
    assert_eq!(
        win.app.chart_doc().composed_plots(),
        1,
        "Chart view should compose HERO_PLOT once at full canvas dimensions"
    );
    assert!(
        win.app.chart_doc().composed.plots[0].rect.height > 200.0,
        "Chart view should restore full canvas HERO_PLOT dimensions, got {}",
        win.app.chart_doc().composed.plots[0].rect.height
    );

    // Back on Grid the card returns, expanded as it was.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    assert_eq!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid)
    );
    let restored = win
        .app
        .mini_map_card_drawn()
        .expect("returning to Grid-only should restore the mini-map card")
        .clone();
    assert!(!restored.collapsed);
    assert!(restored.preview_rect.is_some());

    // Collapse the card, then click `Expand ↗` -> opens the chart and auto-hides.
    win.click(restored.toggle_rect.expect("toggle rect").center());
    let collapsed = win
        .app
        .mini_map_card_drawn()
        .expect("collapsed mini-map bar")
        .clone();
    assert!(collapsed.collapsed);
    win.click(collapsed.expand_rect.expect("expand button").center());
    assert!(
        win.app.rows_beneath(),
        "clicking Expand should open Chart view"
    );
    assert!(
        win.app.mini_map_card_drawn().is_none(),
        "mini-map card must auto-hide in Chart view"
    );

    // Returning to Grid-only preserves the collapsed state from before.
    win.app.open_queue().ask_verb("show-grid");
    win.settle();
    let restored_collapsed = win
        .app
        .mini_map_card_drawn()
        .expect("returning to Grid-only should restore the mini-map card");
    assert!(
        restored_collapsed.collapsed,
        "returning to Grid-only must preserve the previous collapse state"
    );
    assert!(restored_collapsed.preview_rect.is_none());

    // Opening full Chart view (⌥⌘C) also auto-hides the mini-map card.
    win.app.open_queue().ask_verb("show-chart");
    win.settle();
    assert!(
        win.app.mini_map_card_drawn().is_none(),
        "mini-map card must auto-hide when full Chart view is on canvas"
    );
}

/// **Active Coordinator filters propagate live into the mini-map composition.**
#[test]
fn mini_map_syncs_with_active_coordinator_filters() {
    let csv = write_airports_14_col_csv("coordinator-sync");
    let boot = brightfield_shell::window::Boot::data_file(csv.to_str().expect("utf-8 path"))
        .expect("open airports csv");
    let mut win = Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    assert!(win.app.mini_map_card_drawn().is_some());
    let whole_rows = win
        .app
        .chart_doc()
        .composed
        .rows
        .expect("generated point map counts rows");
    assert_eq!(whole_rows.selected, 15);
    assert_eq!(whole_rows.total, 15);

    // Applying a grid `where` publishes into Coordinator via GRID_CONTRIBUTOR
    // and narrows the live mini-map HERO_PLOT composition in place.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("country = 'Australia'".to_string()),
            order: None,
        });
    win.settle();

    assert!(win.app.mini_map_card_drawn().is_some());
    let narrowed = win
        .app
        .chart_doc()
        .composed
        .rows
        .expect("filtered mini-map counts rows");
    assert_eq!(
        narrowed.selected, 3,
        "Coordinator filter should narrow mini-map to 3 Australian airports"
    );
    assert_eq!(narrowed.total, 15);
    assert_eq!(win.app.chart_doc().composed_plots(), 1);
    assert!(
        (win.app.chart_doc().composed.plots[0].rect.height as f32
            - brightfield_shell::mini_map_card::PREVIEW_HEIGHT)
            .abs()
            <= 2.0,
        "filtered re-composition must stay at mini-map height"
    );

    // Clearing the filter restores all 15 rows in the mini-map.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView::default());
    win.settle();
    let cleared = win.app.chart_doc().composed.rows.expect("row count");
    assert_eq!(cleared.selected, 15);
    assert_eq!(cleared.total, 15);
}

/// Regression test at 1440x900 over a wide mixed-column CSV (numeric
/// identifier, numeric measures, constant text and numeric columns,
/// high-cardinality text, all-null, and enough columns to scroll):
///
/// - Numeric columns (including an untiled sequential `id` identifier) render
///   histogram rows (`VisualKind::NumericHistogram`) with non-zero bars and
///   open a numeric histogram card, with no `"no tile"` or internal taxonomy
///   exclusion string anywhere in the Columns tab.
/// - Non-chartable and constant columns render compact single-line summaries
///   at `ROW_HEIGHT` (`1 const`, cardinality count, `all null`) instead of
///   tall blank bordered boxes.
/// - The active table name in the pane header stays legible and unelided
///   rather than collapsing to `'...'`.
/// - Wheel-scrolling down and clicking the `Valid` sort header updates/flips
///   the sort and resets vertical scroll to `0.0`.
#[test]
fn kittest_column_explorer_mixed_columns_pane_title_and_sort_scroll_reset() {
    use std::fmt::Write as _;

    use brightfield_shell::column_explorer::{CardParts, VisualKind, ROW_HEIGHT};
    use brightfield_shell::design::Mode;
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::text_ink::{self, DrawnText};
    use brightfield_shell::window::{Boot, MeridianApp};
    use brightfield_workbench::persist::{GridSort, SortField};
    use egui_kittest::kittest::Queryable as _;

    const ROW_COUNT: usize = 120;
    const COLUMN_COUNT: usize = 34;

    let dir = tempfile::tempdir().expect("tempdir for airports_explorer fixture");
    let csv = dir.path().join("airports_explorer.csv");
    let mut body = String::from(
        "id,elevation_ft,latitude_deg,longitude_deg,const_region,const_flag,airport_name,\
         unused_notes,partial_code",
    );
    for m in 1..=15 {
        let _ = write!(body, ",metric_{m:02}");
    }
    for l in 1..=10 {
        let _ = write!(body, ",label_{l:02}");
    }
    body.push('\n');
    for i in 1..=ROW_COUNT {
        let elev = if i % 10 == 0 {
            String::new()
        } else {
            format!("{}", (i * 37) % 4500)
        };
        let lat = -38.0 + (i as f64) * 0.21;
        let lon = 115.0 + (i as f64) * 0.31;
        let partial = if i % 2 == 0 {
            String::new()
        } else {
            format!("P{:02}", i % 12)
        };
        let _ = write!(
            body,
            "{i},{elev},{lat:.4},{lon:.4},AU,1,Airport {i:03},,{partial}"
        );
        for m in 1..=15 {
            let v = (i * m) as f64 * 1.5;
            let _ = write!(body, ",{v:.1}");
        }
        for l in 1..=10 {
            let _ = write!(body, ",tag_{l:02}_{}", (i + l) % 7);
        }
        body.push('\n');
    }
    std::fs::write(&csv, body).expect("write airports_explorer.csv");

    struct HarnessState {
        app: MeridianApp,
        texts: Vec<DrawnText>,
    }

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open airports_explorer.csv");
    let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light);
    app.open_queue().ask_verb("show-grid");

    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(
            |ui, state: &mut HarnessState| {
                state.app.draw(ui);
                state.texts = text_ink::frame_text(ui.ctx());
            },
            HarnessState {
                app,
                texts: Vec::new(),
            },
        );

    let started = std::time::Instant::now();
    loop {
        harness.step();
        let ready = !harness.state().app.grid_rows_profile_under_way()
            && harness
                .state()
                .app
                .column_explorer_drawn()
                .is_some_and(|d| d.matched == COLUMN_COUNT && !d.rows.is_empty());
        if ready {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "Columns tab never settled over airports_explorer.csv"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    harness.step();
    harness.step();

    assert_eq!(harness.state().app.right_rail_tab(), RightRailTab::Columns);
    assert!(
        harness.query_by_label("id").is_some(),
        "AccessKit exposes the Column Explorer row for id"
    );

    // 1. Active table pane title stays legible and unelided at 1440x900.
    let header = harness
        .state()
        .app
        .pane_header()
        .expect("grid pane drew a header")
        .clone();
    let (table_crumb_label, table_crumb_rect) = header
        .crumbs
        .last()
        .expect("pane header drew the active table crumb")
        .clone();
    assert_eq!(table_crumb_label, "airports_explorer");
    if let Some(switcher) = header.switcher {
        assert!(
            table_crumb_rect.right() < switcher.left(),
            "table crumb {table_crumb_rect:?} ran into switcher {switcher:?}"
        );
    }
    let crumb_galley = harness
        .state()
        .texts
        .iter()
        .find(|t| t.is_visible() && table_crumb_rect.expand(2.0).contains(t.ink.center()))
        .expect("painted text inside the active table pane header crumb");
    assert_eq!(
        crumb_galley.text, "airports_explorer",
        "pane title must stay legible rather than collapsing to '...'"
    );
    assert!(
        !crumb_galley.elided,
        "pane title was elided at 1440x900: {:?}",
        crumb_galley.text
    );

    // 2. Numeric columns (including an untiled sequential `id` identifier)
    //    render histogram visuals, while constant and non-chartable columns
    //    render compact single-line rows at ROW_HEIGHT without blank boxes.
    let id_fact = harness
        .state()
        .app
        .chart_doc()
        .column_facts()
        .get("id")
        .cloned()
        .expect("id column facts");
    assert!(
        id_fact.tile.is_none(),
        "vacuity guard: Dashboard::of leaves sequential id untiled ({id_fact:?})"
    );

    let drawn = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .clone();
    assert!(
        drawn.content_height > drawn.list_rect.height(),
        "vacuity guard: 34 columns must overflow the list vertically ({} <= {})",
        drawn.content_height,
        drawn.list_rect.height()
    );

    let row_of = |name: &str| {
        drawn
            .rows
            .iter()
            .find(|r| r.column == name)
            .unwrap_or_else(|| panic!("missing visible row for {name}"))
    };
    for numeric_col in ["id", "elevation_ft", "latitude_deg", "longitude_deg"] {
        let r = row_of(numeric_col);
        assert_eq!(
            r.visual,
            VisualKind::NumericHistogram,
            "{numeric_col} must render a numeric histogram visual"
        );
        assert!(
            r.visual_marks > 0,
            "{numeric_col} histogram must draw non-empty bars"
        );
        assert!(
            (r.rect.height() - ROW_HEIGHT).abs() < 0.5,
            "{numeric_col} closed row must stay single-line ({} != {ROW_HEIGHT})",
            r.rect.height()
        );
    }
    for constant_col in ["const_region", "const_flag"] {
        let r = row_of(constant_col);
        assert_eq!(
            r.visual,
            VisualKind::Constant,
            "{constant_col} must render a compact constant visual"
        );
        assert_eq!(r.summary, "1 const");
        assert_eq!(r.visual_marks, 1);
        assert!(
            (r.rect.height() - ROW_HEIGHT).abs() < 0.5,
            "{constant_col} must render a compact single-line row"
        );
    }
    let name_row = row_of("airport_name");
    assert_eq!(name_row.visual, VisualKind::Cardinality);
    assert_eq!(name_row.visual_marks, 1);
    assert!((name_row.rect.height() - ROW_HEIGHT).abs() < 0.5);

    let null_row = row_of("unused_notes");
    assert_eq!(null_row.visual, VisualKind::Words);
    assert_eq!(null_row.summary, "all null");
    assert_eq!(null_row.share, "100%");
    assert!((null_row.rect.height() - ROW_HEIGHT).abs() < 0.5);

    // Hover `id`'s visual slot and confirm no internal taxonomy `no tile` string
    // appears anywhere in the Columns tab or tooltip.
    let id_visual = row_of("id").visual_rect.center();
    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(id_visual));
    harness.step();
    harness.step();
    let explorer_rect = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .rect;
    for t in harness.state().texts.iter().filter(|t| t.is_visible()) {
        let in_explorer = explorer_rect.expand(4.0).intersects(t.ink);
        let is_tooltip = t.layer.order == egui::Order::Tooltip;
        if in_explorer || is_tooltip {
            let lower = t.text.to_lowercase();
            assert!(
                !lower.contains("no tile") && !lower.contains("identifies rather than describes"),
                "Columns tab must not show internal tile-exclusion copy: {:?}",
                t.text
            );
        }
    }

    // Clicking `id` opens its numeric histogram card with drawn bars.
    let click = |harness: &mut egui_kittest::Harness<'_, HarnessState>, pos: egui::Pos2| {
        harness.input_mut().events.extend([
            egui::Event::PointerMoved(pos),
            crate::support::harness::button(pos, true),
            crate::support::harness::button(pos, false),
        ]);
        harness.step();
        harness.step();
    };
    let id_click = row_of("id").name_rect.center();
    click(&mut harness, id_click);
    let opened = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .clone();
    let id_card = opened
        .cards
        .iter()
        .find(|c| c.column == "id")
        .expect("clicking id opens its card");
    match &id_card.parts {
        CardParts::Numeric(n) => {
            assert!(
                n.bars.iter().any(|b| b.height() > 0.0),
                "id numeric card must draw non-empty histogram bars"
            );
        }
        other => panic!("id card expected CardParts::Numeric, got {other:?}"),
    }
    // Close the card again before testing scroll + sort reset.
    click(&mut harness, id_click);

    // 3. Wheel-scroll down, click `Valid`, and assert vertical scroll resets to 0.
    let scroll_down = |harness: &mut egui_kittest::Harness<'_, HarnessState>| {
        let list_center = harness
            .state()
            .app
            .column_explorer_drawn()
            .expect("explorer drew")
            .list_rect
            .center();
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(list_center));
        harness.step();
        for _ in 0..5 {
            harness.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -100.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            });
            harness.step();
        }
        for _ in 0..6 {
            harness.step();
        }
    };

    scroll_down(&mut harness);
    assert!(
        harness.state().app.column_explorer_state().scroll > 0.0,
        "wheel scroll did not move the Columns tab"
    );
    let scrolled_top = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .rows[0]
        .column
        .clone();
    assert_ne!(
        scrolled_top, "id",
        "scrolling down must advance past the first row"
    );

    let valid_word = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .sort_words
        .iter()
        .find(|(f, _)| *f == SortField::Valid)
        .expect("Valid sort header")
        .1
        .center();
    click(&mut harness, valid_word);
    assert_eq!(
        harness.state().app.column_explorer_state().sort,
        GridSort {
            field: SortField::Valid,
            descending: false,
        }
    );
    assert_eq!(
        harness.state().app.column_explorer_state().scroll,
        0.0,
        "clicking Valid must reset vertical scroll to the top"
    );
    let after_valid_asc = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .clone();
    assert_eq!(after_valid_asc.scroll, 0.0);
    assert_eq!(
        after_valid_asc.rows[0].column, "unused_notes",
        "lowest-validity column must appear at the top after ascending Valid sort"
    );

    // Scroll down a second time and flip `Valid` descending: scroll resets again.
    scroll_down(&mut harness);
    assert!(harness.state().app.column_explorer_state().scroll > 0.0);
    let valid_word_again = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .sort_words
        .iter()
        .find(|(f, _)| *f == SortField::Valid)
        .expect("Valid sort header")
        .1
        .center();
    click(&mut harness, valid_word_again);
    assert_eq!(
        harness.state().app.column_explorer_state().sort,
        GridSort {
            field: SortField::Valid,
            descending: true,
        }
    );
    assert_eq!(
        harness.state().app.column_explorer_state().scroll,
        0.0,
        "flipping Valid sort direction must also reset vertical scroll to the top"
    );
    let after_valid_desc = harness
        .state()
        .app
        .column_explorer_drawn()
        .expect("explorer drew")
        .clone();
    assert_eq!(after_valid_desc.scroll, 0.0);
    assert_ne!(after_valid_desc.rows[0].column, "unused_notes");
}

/// A twelve-column orders file whose fourth column, `order_date`, holds ISO
/// dates (`YYYY-MM-DD`): the shape of table the column list once dropped
/// its date column from.
fn orders_with_an_iso_date() -> String {
    let mut csv = String::from(
        "order_id,customer_id,product,order_date,quantity,unit_price,discount,\
         total,region,channel,status,notes\n",
    );
    for i in 0..40 {
        csv.push_str(&format!(
            "{},{},{},2025-{:02}-{:02},{},{}.50,0.{},{}.00,{},{},{},note {i}\n",
            1000 + i,
            200 + i % 7,
            ["widget", "gadget", "gizmo"][i % 3],
            1 + i % 12,
            1 + i % 28,
            1 + i % 5,
            10 + i,
            i % 3,
            50 + i * 3,
            ["north", "south", "east", "west"][i % 4],
            ["web", "store"][i % 2],
            ["shipped", "pending", "returned"][i % 3],
        ));
    }
    csv
}

/// The order of [`orders_with_an_iso_date`]'s columns.
const ORDER_COLUMNS: [&str; 12] = [
    "order_id",
    "customer_id",
    "product",
    "order_date",
    "quantity",
    "unit_price",
    "discount",
    "total",
    "region",
    "channel",
    "status",
    "notes",
];

/// Every column the explorer lists, in order, each with the FineType label
/// its row drew, reading on down the rail with the wheel when the rows
/// outrun it.
fn every_listed_column(win: &mut Window) -> Vec<(String, Option<String>)> {
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    for _ in 0..40 {
        let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
        for row in &drawn.rows {
            if !seen.iter().any(|(column, _)| *column == row.column) {
                seen.push((row.column.clone(), row.label.clone()));
            }
        }
        if seen.len() >= drawn.matched {
            break;
        }
        let list = drawn.list_rect;
        win.run(vec![vec![
            egui::Event::PointerMoved(list.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -60.0),
                modifiers: egui::Modifiers::default(),
                phase: egui::TouchPhase::Move,
            },
        ]]);
        win.settle();
    }
    seen
}

/// Asserts that Filter rows and Sort rows can act on the table in the grid.
fn assert_filter_and_sort_available(win: &Window, while_: &str) {
    for verb in ["filter-rows-at-cursor", "sort-rows-at-cursor"] {
        match win.app.availability_of(verb) {
            Some(brightfield_keys::Availability::Available) => {}
            other => panic!("{verb} is not available {while_}: {other:?}"),
        }
    }
}

/// The FineType label an ISO date (`YYYY-MM-DD`) column carries.
const ISO_DATE: &str = "datetime.date.iso";

/// **A table with an ISO date column lists its twelve columns, the date
/// among them, and Filter rows and Sort rows stay available on either of the
/// rail's tabs**: the twelve columns of an orders file, `order_date` typed an ISO
/// date by its column record, are listed in the file's order with
/// `order_date` fourth, and the grid's two row commands act with the rail on
/// Columns and on Inspector.
#[test]
fn an_iso_date_column_is_listed_and_the_row_commands_stay_available() {
    use brightfield_shell::{column_record, data_file};
    let dir = scenes::scratch()
        .join("input")
        .join(format!("explorer-iso-date-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the folder makes");
    let path = dir.join("ecommerce_orders.csv");
    std::fs::write(&path, orders_with_an_iso_date()).expect("the file writes");
    let mut record = column_record::SourceRecord::default();
    record.fields.insert(
        "order_date".to_owned(),
        column_record::FieldRecord {
            label: Some(ISO_DATE.to_owned()),
            nominated: true,
            ..column_record::FieldRecord::default()
        },
    );
    let package = column_record::flat_record_path(&path).expect("a record path");
    column_record::write_record(&package, data_file::SOURCE, &record).expect("the record writes");
    let options = data_file::OpenOptions {
        type_source: None,
        ..data_file::OpenOptions::default()
    };
    let boot = brightfield_shell::window::Boot::data_file_with(&path.to_string_lossy(), &options)
        .expect("it opens");
    let mut win = Window::open(boot);
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    win.settle();
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_eq!(
        win.app.right_rail_labels().first().map(String::as_str),
        Some("Columns (12)")
    );
    let matched = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .matched;
    assert_eq!(
        matched,
        ORDER_COLUMNS.len(),
        "the explorer kept every column"
    );
    assert_filter_and_sort_available(&win, "with the rail on Columns");

    let listed = every_listed_column(&mut win);
    let names: Vec<&str> = listed.iter().map(|(column, _)| column.as_str()).collect();
    assert_eq!(
        names, ORDER_COLUMNS,
        "every column is listed in the file's order, order_date fourth"
    );
    assert_eq!(
        listed[3].1.as_deref(),
        Some(ISO_DATE),
        "order_date's row is drawn as an ISO date"
    );

    win.click(tab_at(&win, "Details"));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    assert_filter_and_sort_available(&win, "with the rail on Inspector");
    win.click(tab_at(&win, "Columns (12)"));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert_filter_and_sort_available(&win, "back on Columns");
}

/// **Up and down arrows move focus across the Columns tab's list, scrolling
/// off-screen rows into view so a keyboard reader can open a lower column
/// with Enter.**
#[test]
fn arrow_keys_reach_off_screen_columns_and_enter_opens_them() {
    let mut win = scenes::data_file_of("wide", "epoch-ai-models-synthetic.csv");
    win.press("cmd-alt-g");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();

    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let initial_visible = drawn.rows.len();
    assert!(
        drawn.matched > initial_visible + 3,
        "fixture must have off-screen columns ({initial_visible} of {} drawn)",
        drawn.matched
    );
    let first_col = drawn.rows[0].column.clone();
    let first_id = drawn.rows[0].id;
    let steps = initial_visible + 3;
    let target_col = win.app.protocol_model().columns()[steps].column.clone();
    assert!(
        !drawn.rows.iter().any(|r| r.column == target_col),
        "{target_col} must start off screen"
    );

    win.ctx.memory_mut(|m| m.request_focus(first_id));
    win.settle();

    for _ in 0..steps {
        win.key(egui::Key::ArrowDown);
    }
    let after_down = win.app.column_explorer_drawn().expect("the explorer drew");
    assert!(
        win.app.column_explorer_state().scroll > 0.0,
        "the list scrolled to reveal {target_col}"
    );
    let target_row = after_down
        .rows
        .iter()
        .find(|r| r.column == target_col)
        .unwrap_or_else(|| panic!("{target_col} was not scrolled into view"));
    assert!(
        target_row.rect.top() >= after_down.list_rect.top() - 0.5
            && target_row.rect.bottom() <= after_down.list_rect.bottom() + 0.5,
        "{target_col} is fully inside the list viewport: row {:?} vs list {:?}",
        target_row.rect,
        after_down.list_rect
    );
    assert_eq!(win.ctx.memory(|m| m.focused()), Some(target_row.id));

    win.key(egui::Key::Enter);
    assert!(
        win.app.column_explorer_state().open.contains(&target_col),
        "Enter opened {target_col}'s card"
    );
    assert_eq!(
        win.app.chart_doc().selected_column_name(),
        Some(target_col.as_str())
    );

    // Close the card, then arrow back to the first row.
    win.key(egui::Key::Enter);
    assert!(!win.app.column_explorer_state().open.contains(&target_col));
    for _ in 0..steps {
        win.key(egui::Key::ArrowUp);
    }
    assert_eq!(win.app.column_explorer_state().scroll, 0.0);
    assert_eq!(win.ctx.memory(|m| m.focused()), Some(first_id));
    let after_up = win.app.column_explorer_drawn().expect("the explorer drew");
    assert_eq!(
        after_up.rows.first().map(|r| r.column.as_str()),
        Some(first_col.as_str())
    );
}

/// **Opening an overlay while a column row is focused stops the Columns tab
/// from stealing ArrowDown from the overlay, even on the first frame before
/// the modal layer is registered.**
#[test]
fn an_open_overlay_keeps_arrow_keys_away_from_a_focused_column_row() {
    let mut win = scenes::data_file_of("wide", "epoch-ai-models-synthetic.csv");
    win.press("cmd-alt-g");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();

    let drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let visible = drawn.rows.len();
    assert!(
        drawn.matched > visible,
        "fixture must have an off-screen row after the last drawn row"
    );
    let last_visible = drawn.rows[visible - 1].clone();
    win.ctx.memory_mut(|m| m.request_focus(last_visible.id));
    win.settle();

    // `request_focus` may scroll a partially clipped bottom row fully into
    // view; record the settled scroll and the first off-screen column after it.
    let scroll_before = win.app.column_explorer_state().scroll;
    let settled_drawn = win.app.column_explorer_drawn().expect("the explorer drew");
    let focused_index = win
        .app
        .protocol_model()
        .columns()
        .iter()
        .position(|c| c.column == last_visible.column)
        .expect("focused column exists");
    let next_col = win.app.protocol_model().columns()[focused_index + 1]
        .column
        .clone();
    assert!(
        !settled_drawn.rows.iter().any(|r| r.column == next_col),
        "{next_col} must be off screen after settling on {}",
        last_visible.column
    );

    // Send Cmd+Shift+P and ArrowDown in the same frame: `overlay_open_keys`
    // opens the palette before the rail draws, while `last_visible` still holds
    // widget focus and before `ModalLayer` has set `top_modal_layer`.
    let key = |k, modifiers, pressed| egui::Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let chord = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    win.run(vec![vec![
        key(egui::Key::P, chord, true),
        key(egui::Key::P, chord, false),
        key(egui::Key::ArrowDown, egui::Modifiers::NONE, true),
        key(egui::Key::ArrowDown, egui::Modifiers::NONE, false),
    ]]);

    assert_eq!(win.app.open_overlay(), Some("palette"));
    assert_eq!(
        win.app.column_explorer_state().scroll,
        scroll_before,
        "ArrowDown under the palette must not scroll the Columns tab"
    );
    let after = win.app.column_explorer_drawn().expect("the explorer drew");
    assert!(
        !after.rows.iter().any(|r| r.column == next_col),
        "ArrowDown under the palette must not advance focus to {next_col}"
    );
    assert_ne!(
        win.ctx.memory(|m| m.focused()),
        Some(egui::Id::new(("column-explorer-row", next_col.as_str()))),
    );
}
