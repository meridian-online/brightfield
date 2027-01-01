//! A finished run heads the canvas with what it changed in the data.
//!
//! Each run here is a real one: the window is given the `brightfield-shell` binary cargo built
//! as its runner, and what the sheet says is read back from the records `arc` wrote.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::scenes::{runner, Window};
use brightfield_shell::run_changes::{Earlier, RunChanges};
use brightfield_shell::window::{Boot, Filled};
use brightfield_workbench::arrangement::LEDGER_RAIL;

/// How long a run may take before the test calls it hung.
const PATIENCE: Duration = Duration::from_secs(180);

/// A CSV of `rows` rows in `dir`.
fn write_csv(dir: &Path, rows: usize) -> PathBuf {
    let path = dir.join("quakes.csv");
    let mut text = String::from("id,place,mag\n");
    for i in 0..rows {
        text.push_str(&format!("{i},place {i},{}.5\n", i % 7));
    }
    std::fs::write(&path, text).expect("the CSV writes");
    path
}

fn window_over(path: &Path) -> Window {
    let boot = Boot::data_file(&path.to_string_lossy()).expect("the CSV opens");
    let mut win = Window::open_with_runner(boot, Some(runner()));
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();
    win
}

/// Take Run from the title band, and draw frames until the run has landed.
fn run(win: &mut Window) {
    let at = win.app.run_control_rect().expect("the band drew Run");
    win.click(at.center());
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
}

/// The words the last frame drew inside `rect`.
fn words_in(win: &Window, rect: egui::Rect) -> Vec<String> {
    win.drawn
        .iter()
        .filter(|(at, _)| rect.expand(1.0).contains_rect(*at))
        .map(|(_, text)| text.clone())
        .collect()
}

/// The words of the sheet, which must be drawn.
fn sheet(win: &Window) -> Vec<String> {
    let drawn = win
        .app
        .run_changes_drawn()
        .unwrap_or_else(|| panic!("no sheet was drawn: {}", win.said()));
    words_in(win, drawn.rect)
}

/// The first run says it is the first and gives the count alone. The next says how many rows
/// more the table has than after the run before. Both fill Share, with its key beside it, and
/// leave the console put away.
#[test]
fn a_finished_run_heads_the_canvas_with_the_rows_it_added() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    assert_eq!(
        win.app.run_changes(),
        None,
        "a file just opened has not run"
    );

    run(&mut win);
    let words = sheet(&win);
    assert!(words.iter().any(|w| w == "First run"), "{words:?}");
    assert!(words.iter().any(|w| w == "40 rows"), "{words:?}");
    assert_eq!(win.app.filled_button(), Filled::Share);

    write_csv(dir.path(), 65);
    run(&mut win);
    // The window's clock stands at the run before, so midnight does not come between them.
    let earlier = win.app.run_changes().expect("the run's changes").earlier;
    let Earlier::Run(Some(at)) = earlier else {
        panic!("no run before: {earlier:?}");
    };
    win.app.set_run_clock(at);
    win.settle();
    let words = sheet(&win);
    assert!(
        words.iter().any(|w| w.starts_with("25 more rows in ")),
        "{words:?}"
    );
    assert!(
        words.iter().any(|w| w.starts_with("since the run at ")),
        "{words:?}"
    );
    assert!(words.iter().any(|w| w == "40 to 65"), "{words:?}");
    assert!(words.iter().any(|w| w == "+25"), "{words:?}");

    assert_eq!(win.app.filled_button(), Filled::Share);
    let share = win.app.share_control_rect().expect("the band drew Share");
    let key = brightfield_keys::keys_label("cmd-alt-s", brightfield_keys::KeyPlatform::host());
    let words = words_in(&win, share);
    assert!(
        words.contains(&key),
        "the filled Share shows no {key}: {words:?}"
    );
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "the run opened its log"
    );
}

/// The table stands under the sheet, whole, at the smallest window too. Close puts the sheet
/// away, gives the canvas back and leaves no button filled.
#[test]
fn the_rows_stand_under_the_sheet_and_close_gives_the_canvas_back() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    let grid_top = |win: &Window| {
        win.app
            .canvas_panes()
            .pane("grid")
            .expect("the grid is on the canvas")
            .rect
    };
    let before = grid_top(&win);
    run(&mut win);

    for size in [egui::vec2(1440.0, 900.0), egui::vec2(960.0, 640.0)] {
        win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        win.settle();
        win.settle();
        let drawn = win.app.run_changes_drawn().expect("the sheet").clone();
        let grid = grid_top(&win);
        assert!(
            grid.top() > drawn.rect.bottom() && grid.height() >= 200.0,
            "at {size:?} the grid {grid:?} does not stand under the sheet {:?}",
            drawn.rect
        );
        assert!(
            drawn.rect.contains_rect(drawn.close),
            "at {size:?} Close {:?} is off the sheet {:?}",
            drawn.close,
            drawn.rect
        );
        assert!(
            win.app
                .chart_doc()
                .grid_drawn()
                .is_some_and(|g| g.on_screen() > 0),
            "at {size:?} no rows are drawn"
        );
    }

    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();
    win.settle();
    let close = win.app.run_changes_drawn().expect("the sheet").close;
    win.click(close.center());
    assert_eq!(win.app.run_changes(), None);
    assert_eq!(win.app.run_changes_drawn(), None);
    assert_eq!(grid_top(&win), before, "Close did not give the canvas back");
    assert_eq!(win.app.filled_button(), Filled::None);
}

/// A Protocol of several steps opens with its Run log standing. A run that finishes well puts it
/// away, and leaves it once the reader has opened it.
#[test]
fn a_finished_run_puts_away_a_log_nobody_asked_for() {
    let dir = crate::support::hand_written::fixture("create_then_upsert");
    brightfield_shell::trust::Store::current()
        .trust(dir.path())
        .expect("the folder is trusted");
    let spec = dir.path().join("arcform.yaml");
    let boot = Boot::open_in_mode(
        &spec.to_string_lossy(),
        brightfield_protocol::layout::Flow::Vertical,
        None,
        brightfield_shell::design::Mode::Light,
    )
    .expect("the Protocol opens");
    let mut win = Window::open_with_runner(boot, Some(runner()));
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "this Protocol opens with its log put away, so the test shows nothing"
    );

    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "the log nobody opened still stands"
    );

    win.choose("open-run-log");
    assert!(!win.app.rail_is_collapsed(LEDGER_RAIL));
    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "the run closed a log the reader opened"
    );
}

/// Another document opening takes the sheet with it.
#[test]
fn another_file_opening_puts_the_sheet_away() {
    let dir = tempfile::tempdir().expect("a folder");
    let other = tempfile::tempdir().expect("another folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some());

    let next = other.path().join("other.csv");
    std::fs::write(&next, "a,b\n1,2\n3,4\n").expect("the CSV writes");
    win.open_path(&next);
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_changes_drawn().is_some() && Instant::now() < deadline {
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(win.app.run_changes(), None);
    assert_eq!(win.app.run_changes_drawn(), None);
}

/// Over a Protocol of several tables, another table's rows stand under the same sheet: the
/// Protocol has not run again. A run from the Model screen, which draws no sheet, ends it.
#[test]
fn moving_to_another_table_keeps_the_sheet() {
    use brightfield_render::model_scene::Selection;
    let mut win = crate::support::scenes::own_files();
    let ctx = win.ctx.clone();
    let open = |win: &mut Window, table: &str| {
        assert!(win
            .app
            .open_model_in_grid(&ctx, &Selection::Dataset(table.to_string())));
        win.settle();
        assert_eq!(win.app.model_grid_table(), Some(table));
    };
    open(&mut win, "customers");
    run(&mut win);
    let first = sheet(&win);
    assert!(first.iter().any(|w| w == "orders"), "{first:?}");

    assert!(win.app.back_to_model());
    win.settle();
    assert_eq!(win.app.run_changes_drawn(), None, "the model draws a sheet");
    open(&mut win, "orders");
    assert_eq!(sheet(&win), first);
    assert_eq!(win.app.filled_button(), Filled::Share);

    assert!(win.app.back_to_model());
    win.settle();
    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    win.settle();
    open(&mut win, "orders");
    assert_eq!(
        win.app.run_changes(),
        None,
        "the sheet of the run before came back"
    );
}

/// Where the canvas is too short for the sheet, Share is not filled either: nothing on the
/// screen would say why, and there is no Close.
#[test]
fn share_is_filled_only_while_the_sheet_is_drawn() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert_eq!(win.app.filled_button(), Filled::Share);

    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 340.0));
    win.settle();
    win.settle();
    assert_eq!(win.app.run_changes_drawn(), None, "the canvas is not short");
    assert_eq!(win.app.filled_button(), Filled::None);

    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();
    win.settle();
    assert!(win.app.run_changes_drawn().is_some());
    assert_eq!(win.app.filled_button(), Filled::Share);
}

/// Reload data reads the rows again without a Run, so the counts of the run before no longer
/// speak for the rows on the canvas, over one table or several.
#[test]
fn reloading_the_data_puts_the_sheet_away() {
    use brightfield_render::model_scene::Selection;
    let reload = |win: &mut Window| {
        assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());
        let ctx = win.ctx.clone();
        win.app.reload_data_file(&ctx);
        win.settle();
        assert_eq!(win.app.run_changes(), None, "{}", win.said());
        assert_eq!(win.app.filled_button(), Filled::None);
    };

    let dir = tempfile::tempdir().expect("a folder");
    let mut one = window_over(&write_csv(dir.path(), 40));
    run(&mut one);
    write_csv(dir.path(), 65);
    reload(&mut one);

    let mut several = crate::support::scenes::own_files();
    let ctx = several.ctx.clone();
    assert!(several
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".to_string())));
    several.settle();
    run(&mut several);
    reload(&mut several);
    assert_eq!(several.app.model_grid_table(), Some("customers"));
}

/// Opening a join nobody has made yet makes its table, and the rest with it, without a Run. The
/// counts of the run before then speak for tables that have been made again since.
#[test]
fn making_a_join_after_a_run_puts_the_sheet_away() {
    use brightfield_render::model_scene::Selection;
    let mut win = crate::support::scenes::own_files();
    let ctx = win.ctx.clone();
    let join = win
        .app
        .model_pane()
        .expect("the folder opens on its model")
        .model
        .relationships
        .first()
        .expect("the model has a join")
        .name
        .clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".to_string())));
    win.settle();
    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());

    assert!(
        win.app
            .open_model_in_grid(&ctx, &Selection::Relationship(join)),
        "{}",
        win.said()
    );
    win.settle();
    assert_eq!(win.app.run_changes(), None, "{}", win.said());
    assert_eq!(win.app.run_changes_drawn(), None);
    assert_eq!(win.app.filled_button(), Filled::None);
}

/// Saving the model makes the tables the sheet speaks for again, and going to the model and back
/// without a save does not.
#[test]
fn saving_the_model_puts_the_sheet_away() {
    use brightfield_render::model_scene::Selection;
    let mut win = crate::support::scenes::own_files();
    let ctx = win.ctx.clone();
    let customers = Selection::Dataset("customers".to_string());
    assert!(win.app.open_model_in_grid(&ctx, &customers));
    win.settle();
    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());

    assert!(win.app.back_to_model());
    assert!(win.app.open_model_in_grid(&ctx, &customers));
    win.settle();
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());

    assert!(win.app.back_to_model());
    let pane = win.app.model_pane_mut().expect("the model is back");
    let model = pane.model.clone();
    pane.save_model(model).expect("the model saves");
    assert!(win.app.open_model_in_grid(&ctx, &customers));
    win.settle();
    assert_eq!(win.app.run_changes(), None, "{}", win.said());
    assert_eq!(win.app.filled_button(), Filled::None);
}

/// How many rows the grid on the canvas holds.
fn grid_rows(win: &Window) -> u64 {
    let drawn = win.app.chart_doc().grid_drawn();
    drawn
        .unwrap_or_else(|| panic!("no grid: {}", win.said()))
        .rows
}

/// The rows under the sheet are the ones its counts speak for.
#[test]
fn the_grid_under_the_sheet_holds_the_rows_the_run_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert_eq!(grid_rows(&win), 40);
    write_csv(dir.path(), 65);
    run(&mut win);
    assert!(
        sheet(&win).iter().any(|w| w == "40 to 65"),
        "{:?}",
        sheet(&win)
    );
    assert_eq!(grid_rows(&win), 65, "{}", win.said());
    assert_eq!(id_figures(&win), [65, 65], "{}", win.said());
}

/// How many rows the held table's `id` column was measured over, as the Protocol's columns and
/// the grid's header band have it.
fn id_figures(win: &Window) -> [u64; 2] {
    let model = win.app.protocol_model().columns();
    let model = model.iter().find(|c| c.column == "id").expect("the column");
    let header = win.app.chart_doc().column_facts();
    [model.rows, header.get("id").expect("its facts").rows]
}

/// A filter from the column explorer goes over the new rows.
#[test]
fn the_column_explorers_filter_goes_over_the_rows_the_run_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert!(win
        .app
        .chart_doc_mut()
        .toggle_explorer_value("mag", Some("1.5".to_string())));
    win.settle();
    assert_eq!(grid_rows(&win), 6, "{}", win.said());
    write_csv(dir.path(), 65);
    run(&mut win);
    assert!(!win.app.chart_doc().explorer_filter().is_empty());
    assert_eq!(grid_rows(&win), 10, "{}", win.said());
}

/// Select the first five rows on a chart of the page.
fn select_five_rows(win: &mut Window) {
    use brightfield_engine::{coordinator::Interaction, SqlPredicate};
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    let name = live.rows_selection().expect("the rows' selection");
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name,
            contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
            predicate: SqlPredicate::Expr("id < 5".to_string()),
        }));
    win.settle();
    assert_eq!(grid_rows(win), 5, "{}", win.said());
}

/// Rows selected on a chart cannot be selected again over other rows, so they stay, and a banner
/// says what holds them.
#[test]
fn rows_selected_on_a_chart_keep_the_earlier_rows_and_a_banner_says_so() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    select_five_rows(&mut win);
    write_csv(dir.path(), 65);
    run(&mut win);
    assert_eq!(grid_rows(&win), 5, "{}", win.said());
    let said = win.said();
    assert!(said.contains("a selection made on a chart"), "{said}");
}

/// Draw frames until `done`.
fn wait_for(win: &mut Window, done: impl Fn(&Window) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(win) {
        assert!(
            Instant::now() < deadline,
            "{:?} over {:?}: {}",
            win.app.canvas_holds(),
            win.app.protocol_model().table(),
            win.said()
        );
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
}

/// A selection that narrows the page's second plot alone is kept too.
#[test]
fn rows_selected_for_another_plot_keep_the_earlier_rows() {
    use brightfield_engine::{coordinator::Interaction, SqlPredicate};
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    std::fs::write(
        &chart,
        "params:\n  brush: { select: intersect }\n  other: { select: intersect }\nvconcat:\n  - plot:\n      - mark: dot\n        \
         data: { from: quakes, filterBy: $other }\n        x: id\n        y: mag\n      - { select: intervalX, as: \
         $brush }\n  - plot:\n      - mark: dot\n        data: { from: quakes, filterBy: $brush }\n        \
         x: mag\n        y: id\n",
    )
    .expect("the chart");
    write_csv(dir.path(), 50);
    run(&mut win);
    assert!(win
        .app
        .chart_doc_mut()
        .apply_interaction(Interaction::Select {
            name: "brush".to_string(),
            contributor: brightfield_spec::analysis::ComponentPath("root/a-chart".to_string()),
            predicate: SqlPredicate::Expr("id < 5".to_string()),
        }));
    win.settle();
    let held = |win: &Window| {
        let live = win.app.chart_doc().live_dashboard().expect("a live page");
        live.chart_gesture_clauses().len()
    };
    assert_eq!(held(&win), 1);
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    assert!(
        !live.rows_selected_on_a_chart(),
        "it narrows the grid's rows"
    );
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(said.contains("a selection made on a chart"), "{said}");
    assert_eq!(held(&win), 1, "{said}");
}

/// Draw the chart written in `text` over 50 rows, as the saved chart of a window in `dir`.
fn window_with_chart(dir: &Path, text: &str) -> Window {
    let mut win = window_with_its_chart_shown(dir);
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    std::fs::write(&chart, text).expect("the chart");
    write_csv(dir, 50);
    run(&mut win);
    win
}

const MENU: &str = "params:\n  picked: { select: intersect }\nvconcat:\n  - input: menu\n    \
                    as: $picked\n    from: quakes\n    column: place\n    value: place 0\n  \
                    - plot:\n      - mark: dot\n        data: { from: quakes, filterBy: $picked }\n\
                    \u{20}       x: id\n        y: mag\n";

/// A menu's own default is set again as the page loads, so it holds nothing back. One the reader
/// cleared would come back with the new rows, so it keeps the page.
#[test]
fn a_menu_at_its_default_goes_over_the_rows_the_run_made() {
    use brightfield_model::inputs::InputAction;
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_chart(dir.path(), MENU);
    let held = |win: &Window| {
        let live = win.app.chart_doc().live_dashboard().expect("a live page");
        let held = live.session().current_selections().get("picked").cloned();
        held.unwrap_or_default()
    };
    let default = held(&win);
    assert_eq!(default.len(), 1, "{default:?}");
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(!said.contains("from before the last run"), "{said}");
    assert_eq!(id_figures(&win)[1], 65, "{said}");
    assert_eq!(held(&win), default);

    // Cleared by Clear selection, and then, over the page a second run read again, by its All.
    let changed = "One of its controls has been changed";
    win.app.chart_doc_mut().clear_selection();
    win.settle();
    run(&mut win);
    let said = win.said();
    assert!(said.contains(changed), "{said}");
    assert_eq!(held(&win), Vec::new(), "the default came back");
    run(&mut win);
    assert!(!win.said().contains(changed), "{}", win.said());
    assert_eq!(held(&win), default);

    let name = "picked".to_string();
    let contributor = default[0].0.clone();
    let cleared = InputAction::ClearSelect { name, contributor };
    assert!(win.app.chart_doc_mut().apply_input_action(cleared));
    win.settle();
    run(&mut win);
    let said = win.said();
    assert!(said.contains(changed), "{said}");
    assert_eq!(held(&win), Vec::new(), "the default came back");
}

/// A value set on a slider is kept with the page too, until the reader has been told and runs
/// again.
#[test]
fn a_slider_the_reader_moved_keeps_the_earlier_rows() {
    let dir = tempfile::tempdir().expect("a folder");
    let chart =
        "params:\n  size: 2\nplot:\n  - mark: dot\n    data: { from: quakes }\n    x: id\n    \
                 y: mag\n    r: $size\n";
    let mut win = window_with_chart(dir.path(), chart);
    write_csv(dir.path(), 65);
    run(&mut win);
    assert_eq!(id_figures(&win), [65, 65], "{}", win.said());

    assert!(win.app.chart_doc_mut().set_param("size", 5.0));
    win.settle();
    write_csv(dir.path(), 70);
    run(&mut win);
    let said = win.said();
    assert!(
        said.contains("One of its controls has been changed"),
        "{said}"
    );
    let size = win.app.chart_doc().param_value("size").cloned();
    assert_eq!(size, Some(brightfield_spec::ast::SpecValue::Float(5.0)));

    run(&mut win);
    let said = win.said();
    assert!(!said.contains("from before the last run"), "{said}");
    assert_eq!(id_figures(&win), [70, 70], "{said}");
}

/// Click the spine's row for `table`.
fn open_row(win: &mut Window, table: &str) {
    let rows = win.app.spine_rows();
    let row = rows.iter().find(|r| r.label == table).map(|r| r.rect);
    let at = row.unwrap_or_else(|| {
        let labels: Vec<_> = rows.iter().map(|r| &r.label).collect();
        panic!("no row for {table}: {labels:?}")
    });
    win.click(at.center());
    win.settle();
}

/// Make the table `ids` from the opened one.
fn make_ids(win: &mut Window) {
    let request = brightfield_shell::operation::StepRequest {
        long_name: "hide-column".to_string(),
        on: Some("quakes".to_string()),
        reads: Vec::new(),
        args: vec![("column".to_string(), "mag".to_string())],
    };
    let drafted = brightfield_shell::operation_ui::draft::draft_model(&runner(), "ids", &request);
    let model = drafted.expect("arc drafts the step").model;
    let ctx = win.ctx.clone();
    assert!(win.app.keep_draft(&ctx, "ids".to_string(), request, model));
    win.settle();
}

/// A window that opened a CSV of 40 rows with a second table, `ids`, made from it, where a run over
/// 65 rows landed while five were selected, so the 40 are kept.
fn window_kept_over_earlier_rows(dir: &Path) -> Window {
    let mut win = window_that_opened(&write_csv(dir, 40));
    run(&mut win);
    make_ids(&mut win);
    run(&mut win);
    win.expand_spine();
    open_row(&mut win, "quakes");
    select_five_rows(&mut win);
    write_csv(dir, 65);
    run(&mut win);
    win
}

/// Rows kept over a selection as a run landed are the run's once the window has been to another
/// table and back, since the selection has gone with the page.
#[test]
fn coming_back_to_a_table_kept_over_its_earlier_rows_shows_the_runs() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_kept_over_earlier_rows(dir.path());
    assert_eq!(grid_rows(&win), 5, "{}", win.said());

    open_row(&mut win, "ids");
    let table = win.app.protocol_model().table().cloned();
    assert!(
        table.as_ref().is_some_and(|t| t.ends_with("ids")),
        "{table:?}"
    );
    open_row(&mut win, "quakes");
    assert_eq!(grid_rows(&win), 65, "{}", win.said());
    assert_eq!(id_figures(&win), [65, 65], "{}", win.said());
}

/// Going back to the opened table reads the rows a run made before it failed at a later step.
#[test]
fn coming_back_to_a_table_after_a_failed_run_shows_what_it_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_that_opened(&write_csv(dir.path(), 40));
    run(&mut win);
    make_ids(&mut win);
    run(&mut win);
    win.expand_spine();
    open_row(&mut win, "ids");
    let folder = win.app.held_protocol_dir().expect("the file's Protocol");
    let step = folder.join("models/03_ids.sql");
    assert!(step.is_file(), "{}", step.display());
    std::fs::write(
        step,
        "CREATE OR REPLACE TABLE ids AS SELECT error('no') AS id FROM quakes;\n",
    )
    .expect("the step");
    write_csv(dir.path(), 65);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    wait_for(&mut win, |win| !win.app.run_outstanding());
    assert_ne!(win.app.protocol_model().last_run_word(), "success");
    open_row(&mut win, "quakes");
    assert_eq!(grid_rows(&win), 65, "{}", win.said());
}

/// Going back to such a table while a run is under way leaves the database to the run, and its rows
/// are read when it lands.
#[test]
fn coming_back_to_a_kept_table_during_a_run_waits_for_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_kept_over_earlier_rows(dir.path());
    open_row(&mut win, "ids");
    write_csv(dir.path(), 70);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    open_row(&mut win, "quakes");
    assert!(win.app.run_outstanding(), "the run landed before the move");
    let said = win.said();
    assert!(
        said.contains("cannot be read while the Protocol runs"),
        "{said}"
    );
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    let said = win.said();
    assert_eq!(
        win.app.protocol_model().last_run_word(),
        "success",
        "{said}"
    );
    assert!(!said.contains("from before the last run"), "{said}");
    assert_eq!(grid_rows(&win), 70, "{said}");
}

/// The banner over rows kept as a run landed goes once the table's dashboard is opened again from
/// a saved chart, since that reads the run's rows.
#[test]
fn opening_the_dashboard_again_takes_the_banner_over_kept_rows_down() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let open = |win: &mut Window, label: &str| {
        let rows = win.app.spine_rows();
        let row = rows.iter().find(|r| r.label == label).map(|r| r.rect);
        win.click(row.expect("its row").center());
        win.settle();
    };
    open(&mut win, "dashboard");
    select_five_rows(&mut win);
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(said.contains("from before the last run"), "{said}");

    open(&mut win, "mags");
    open(&mut win, "dashboard");
    let said = win.said();
    assert_eq!(id_figures(&win), [65, 65], "{said}");
    assert!(!said.contains("from before the last run"), "{said}");
}

/// A window over a CSV of 40 rows that has run, with its saved chart `charts/mags.yaml` shown.
fn window_with_its_chart_shown(dir: &Path) -> Window {
    let csv = write_csv(dir, 40);
    std::fs::create_dir_all(dir.join("charts")).expect("a folder");
    std::fs::write(
        dir.join("charts/mags.yaml"),
        "plot:\n  - mark: dot\n    data: { from: quakes }\n    x: id\n    y: mag\n",
    )
    .expect("the chart");
    let mut win = window_over(&csv);
    run(&mut win);
    win.expand_spine();
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.label == "mags")
        .map(|r| r.rect.center())
        .expect("the chart's row");
    win.click(row);
    win.settle();
    let shown = win.app.chart_doc().spec_path.clone();
    assert!(
        shown
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/mags.yaml")),
        "{shown:?}: {}",
        win.said()
    );
    win
}

/// A saved chart shown over the table is drawn again over the new rows, and stays.
#[test]
fn a_saved_chart_shown_stays_over_the_rows_the_run_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let shown = |win: &Window| {
        (
            win.app.chart_doc().spec_path.clone(),
            win.app.protocol_model().held_chart().cloned(),
        )
    };
    let before = shown(&win);
    write_csv(dir.path(), 65);
    run(&mut win);
    assert_eq!(shown(&win), before, "{}", win.said());
    assert_eq!(id_figures(&win), [65, 65], "{}", win.said());
    let said = win.said();
    assert!(!said.contains("Could not read"), "{said}");
}

/// Write the same CSV as [`write_csv`] with `mag` under the name `size`.
fn write_csv_without_mag(dir: &Path, rows: usize) {
    let path = write_csv(dir, rows);
    let text = std::fs::read_to_string(&path).expect("the CSV");
    std::fs::write(&path, text.replacen("mag", "size", 1)).expect("the CSV writes");
}

/// Where the chart cannot be drawn again the table's own page is shown over the new rows, and a
/// banner says so.
#[test]
fn a_chart_that_cannot_be_drawn_again_gives_way_to_the_tables_own_page() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    std::fs::write(
        chart,
        "data:\n  gone: { file: gone.csv }\nplot:\n  - mark: dot\n    data: { from: quakes }\n    \
         x: id\n    y: mag\n  - mark: dot\n    data: { from: gone }\n    x: id\n    y: mag\n",
    )
    .expect("the chart");
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(said.contains("Could not draw mags again"), "{said}");
    assert_eq!(id_figures(&win), [65, 65], "{said}");
    assert_eq!(grid_rows(&win), 65, "{said}");
}

/// Where the chart's file has gone, the table's own page is shown over the new rows.
#[test]
fn a_chart_whose_file_has_gone_gives_way_to_the_tables_own_page() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    std::fs::remove_file(chart).expect("the chart goes");
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(!said.contains("Could not read"), "{said}");
    assert_eq!(id_figures(&win), [65, 65], "{said}");
}

/// A chart edited to read another table is not drawn over the one it was shown on.
#[test]
fn a_chart_that_now_reads_another_table_gives_way_to_the_tables_own_page() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    let other = dir.path().join("other.csv");
    std::fs::write(&other, "a,b\n1,2\n3,5\n").expect("the other table");
    std::fs::write(
        &chart,
        format!(
            "data:\n  other: {{ file: '{}' }}\nplot:\n  - mark: dot\n    data: {{ from: other }}\n    \
             x: a\n    y: b\n",
            other.display()
        ),
    )
    .expect("the chart");
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    let shown = win.app.chart_doc().spec_path.clone();
    assert!(
        !shown
            .as_ref()
            .is_some_and(|p| p.ends_with("charts/mags.yaml")),
        "{shown:?}: {said}"
    );
    assert_eq!(id_figures(&win), [65, 65], "{said}");
}

/// A chart written to draw nothing until something is selected holds no selection of the reader's.
#[test]
fn a_chart_waiting_for_a_selection_goes_over_the_rows_the_run_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_with_its_chart_shown(dir.path());
    let chart = win.app.chart_doc().spec_path.clone().expect("its file");
    std::fs::write(
        &chart,
        "params:\n  picked: { select: intersect, empty: true }\nplot:\n  - mark: dot\n    \
         data: { from: quakes, filterBy: $picked }\n    x: id\n    y: mag\n",
    )
    .expect("the chart");
    write_csv(dir.path(), 50);
    run(&mut win);
    let live = win.app.chart_doc().live_dashboard().expect("a live page");
    assert_eq!(live.rows_selection_sql(&[]).as_deref(), Some("FALSE"));
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(!said.contains("from before the last run"), "{said}");
    assert_eq!(id_figures(&win), [65, 65], "{said}");
}

/// The marked rows shown alone, and a condition being typed, keep the page they are on.
#[test]
fn marked_rows_and_a_condition_being_typed_keep_the_earlier_rows() {
    use brightfield_shell::grid_foot::FootField;
    use brightfield_shell::row_marks::Showing;
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert!(
        crate::support::scenes::click_a_grid_cell(&mut win),
        "no cell took a click"
    );
    win.press("2");
    win.settle();
    let shown = win.app.chart_doc_mut().show_marked_rows(Some(Showing::Any));
    shown.expect("the marked rows are told apart");
    win.settle();
    write_csv(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(said.contains("shows its marked rows alone"), "{said}");
    assert_eq!(
        win.app.chart_doc().row_marks().showing(),
        Some(Showing::Any)
    );

    let every = win.app.chart_doc_mut().show_marked_rows(None);
    every.expect("every row");
    run(&mut win);
    assert_eq!(grid_rows(&win), 65, "{}", win.said());
    let ctx = win.ctx.clone();
    write_csv(dir.path(), 70);
    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    win.app
        .chart_doc_mut()
        .foot_offer(FootField::Where, "id < 5".to_owned());
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    let typed = win.app.chart_doc().foot_asking();
    assert_eq!(typed, Some((FootField::Where, "id < 5")), "{}", win.said());
}

/// A run is compared with one before it: not with one another window ran after it, and one whose
/// record cannot be read is said.
#[test]
fn a_run_is_compared_with_the_one_before_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    write_csv(dir.path(), 65);
    run(&mut win);
    let folder = win.app.held_protocol_dir().expect("its folder");
    let records = brightfield_shell::run::whole_run_paths_newest_first(&folder);
    let [second, first] = &records[..] else {
        panic!("two runs are recorded: {records:?}");
    };
    let of_first = RunChanges::read(&folder, first).expect("the first run's changes");
    assert_eq!(of_first.earlier, Earlier::None, "compared with a later run");
    // Records are ordered by when they were written, which cutting one short does not change.
    let written = std::fs::metadata(first).and_then(|m| m.modified());
    std::fs::write(first, "{").expect("the record is cut short");
    let cut = std::fs::File::options().write(true).open(first);
    cut.and_then(|f| f.set_modified(written?))
        .expect("its time is put back");
    let of_second = RunChanges::read(&folder, second).expect("the second run's changes");
    assert_eq!(of_second.earlier, Earlier::Unread);
}

/// A filter on a column the new rows do not have is let go, and the window says so.
#[test]
fn a_filter_on_a_column_the_run_dropped_is_let_go() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    assert!(win
        .app
        .chart_doc_mut()
        .toggle_explorer_value("mag", Some("1.5".to_string())));
    win.settle();
    write_csv_without_mag(dir.path(), 65);
    run(&mut win);
    let said = win.said();
    assert!(win.app.chart_doc().explorer_filter().is_empty(), "{said}");
    assert_eq!(grid_rows(&win), 65, "{said}");
    assert!(said.contains("filter on mag"), "{said}");

    // The banner is about that table, so it goes as another file opens.
    let other = tempfile::tempdir().expect("another folder");
    let next = other.path().join("other.csv");
    std::fs::write(&next, "a,b\n1,2\n3,4\n").expect("the CSV writes");
    win.open_path(&next);
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_changes_drawn().is_some() && Instant::now() < deadline {
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(win.app.run_changes(), None);
    let said = win.said();
    assert!(!said.contains("filter on mag"), "{said}");
}

/// So it is over a Protocol of several tables, for the table the run was started from.
#[test]
fn a_models_grid_under_the_sheet_holds_the_rows_the_run_made() {
    use brightfield_render::model_scene::Selection;
    let mut win = crate::support::scenes::own_files();
    let ctx = win.ctx.clone();
    let customers = source_of(&win, "customers");
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".to_string())));
    win.settle();
    run(&mut win);
    assert_eq!(grid_rows(&win), 3);
    std::fs::write(&customers, "id,name\n1,Ada\n2,Bo\n3,Cy\n4,Di\n5,Ed\n").expect("the CSV");
    run(&mut win);
    assert!(
        sheet(&win).iter().any(|w| w == "3 to 5"),
        "{:?}",
        sheet(&win)
    );
    assert_eq!(grid_rows(&win), 5, "{}", win.said());
}

/// A run belongs to the Protocol and not to the table it was started from, so moving to another
/// before it lands still ends in its sheet, over rows it made.
#[test]
fn moving_to_another_table_during_a_run_still_ends_in_its_sheet() {
    use brightfield_render::model_scene::Selection;
    let mut win = crate::support::scenes::own_files();
    let ctx = win.ctx.clone();
    let orders = source_of(&win, "orders");
    let open = |win: &mut Window, table: &str| {
        assert!(win
            .app
            .open_model_in_grid(&ctx, &Selection::Dataset(table.to_string())));
    };
    open(&mut win, "customers");
    win.settle();
    run(&mut win);
    std::fs::write(&orders, "id,customer_id\n10,1\n11,2\n12,3\n").expect("the CSV");

    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    assert!(win.app.back_to_model());
    open(&mut win, "orders");
    assert!(win.app.run_outstanding(), "the run landed before the move");
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    assert!(
        sheet(&win).iter().any(|w| w == "2 to 3"),
        "{:?}",
        sheet(&win)
    );
    assert_eq!(grid_rows(&win), 3, "{}", win.said());
}

/// The file the model's table `name` is loaded from.
fn source_of(win: &Window, name: &str) -> PathBuf {
    let pane = win.app.model_pane().expect("the folder opens on its model");
    let mut tables = pane.protocol.sources.tables.iter();
    let table = tables.find(|t| t.name == name).expect("the table's source");
    table.file.clone()
}

/// Edits made while the run was under way are kept over the rows they were made on, and a banner
/// says those are not the run's.
#[test]
fn unsaved_edits_keep_the_earlier_rows_and_a_banner_says_so() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(dir.path(), 40));
    run(&mut win);
    write_csv(dir.path(), 65);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{}", win.said());
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("1 = 1".to_string()),
            order: None,
        });
    assert!(win.app.run_outstanding(), "the run landed before the edit");
    let deadline = Instant::now() + PATIENCE;
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    assert!(win.app.chart_doc().has_unsaved_work(), "the edits went");
    assert_eq!(grid_rows(&win), 40);
    let said = win.said();
    assert!(
        said.contains("shows rows from before the last run"),
        "{said}"
    );
}

/// A window that opened `path` as the front door does, which makes a Protocol of it whose grid
/// reads a copy of the rows.
fn window_that_opened(path: &Path) -> Window {
    let first = tempfile::tempdir().expect("a folder");
    let mut win = window_over(&write_csv(first.path(), 1));
    let before = win.app.held_protocol_dir();
    win.open_path(path);
    let deadline = Instant::now() + PATIENCE;
    while win.app.held_protocol_dir() == before || win.app.chart_doc().grid_drawn().is_none() {
        assert!(Instant::now() < deadline, "the file did not open");
        win.settle();
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    win
}

/// The rows are the run's where the grid reads the Protocol's own copy of them too.
#[test]
fn an_opened_files_grid_under_the_sheet_holds_the_rows_the_run_made() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_that_opened(&write_csv(dir.path(), 40));
    run(&mut win);
    assert_eq!(grid_rows(&win), 40);
    write_csv(dir.path(), 65);
    run(&mut win);
    assert!(
        sheet(&win).iter().any(|w| w == "40 to 65"),
        "{:?}",
        sheet(&win)
    );
    assert_eq!(grid_rows(&win), 65, "{}", win.said());
}

/// A Protocol with a step that reads a secret is not run as a preview, and a reload loads its
/// files again all the same.
#[test]
fn reloading_beside_a_step_that_reads_a_secret_puts_the_sheet_away() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut win = window_that_opened(&write_csv(dir.path(), 40));
    run(&mut win);
    assert!(win.app.run_changes_drawn().is_some(), "{}", win.said());

    let folder = win.app.held_protocol_dir().expect("the file's Protocol");
    std::fs::write(
        folder.join("models/enrich.sql"),
        "CREATE OR REPLACE TABLE enriched AS SELECT 1 AS id;\n",
    )
    .expect("the step's SQL");
    let manifest = folder.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest).expect("the manifest");
    let mut spec: serde_yaml::Value = serde_yaml::from_str(&text).expect("it parses");
    spec["secrets"] = serde_yaml::from_str(
        "api:\n  type: http\n  scope: \"http://127.0.0.1:9/\"\n  env:\n    bearer_token: BF_SHEET_TOKEN\n",
    )
    .expect("the secret");
    spec["steps"].as_sequence_mut().expect("its steps").push(
        serde_yaml::from_str("name: enrich\nsql: models/enrich.sql\nsecrets: [api]\n")
            .expect("the step"),
    );
    std::fs::write(&manifest, serde_yaml::to_string(&spec).expect("it writes"))
        .expect("the manifest");

    write_csv(dir.path(), 65);
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.settle();
    assert_eq!(win.app.run_changes(), None, "{}", win.said());
}
