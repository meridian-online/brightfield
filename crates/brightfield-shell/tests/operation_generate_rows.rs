//! `generate-rows` in the window: preview integer series, date spines,
//! seeded repeat rows, and inline values, keep on Enter, Save, and reopen.

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn start_with_key(win: &mut OpWindow) {
    win.cursor_on("city");
    until_making(win, |win| win.press("ctrl-g"));
    win.settle_reads();
}

#[test]
fn generate_rows_switches_across_all_four_modes_keeps_saves_and_reopens() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let draft = win.making().expect("generate-rows draft");
    assert_eq!(draft.long_name, "generate-rows");
    assert_eq!(draft.on, None);
    assert_eq!(draft.value("mode"), Some("series"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["value"]);
    assert_eq!(win.grid_cell(0, "value").as_deref(), Some("1"));

    // Switch to `dates` mode.
    win.click_text("dates");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["date"]);
    assert_eq!(win.grid_cell(0, "date").as_deref(), Some("2026-01-01"));

    // Switch to `repeat` mode, set a random seed, and add an expression column.
    win.click_text("repeat");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["row_number"]);

    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("generate-rows-seed")));
    win.settle();
    win.type_text("0.5");
    win.click_text("+ Add column");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["col"]);

    // Switch to `values` mode and verify inline rows preview, keep, Save, and reopen.
    win.click_text("inline values");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("values"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "label"]);
    assert_eq!(win.grid_cell(0, "id").as_deref(), Some("1"));
    assert_eq!(win.grid_cell(0, "label").as_deref(), Some("a"));

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "table_generated_values");
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records generate-rows");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s == "table_generated_values"),
        "{:?}",
        win.manifest_steps()
    );

    let mut reopened = win.reopen();
    reopened.show_grid_of("table_generated_values");
    reopened.wait_for_preview();
    assert_eq!(reopened.preview_columns(), vec!["id", "label"]);
}

#[test]
fn generate_rows_starts_from_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win);
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("generate-rows"));
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn generate_rows_started_from_graph_switches_to_grid_and_stays_open() {
    use brightfield_shell::operation_ui::{self, Start};
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    // Keep one unsaved step so the Protocol has a second viewable node and
    // unsaved work on the held table.
    start_with_key(&mut win);
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1);
    let kept_name = win.kept()[0].name.clone();

    let graph_chip = win
        .text_rects
        .iter()
        .find(|(drawn, _)| drawn == "graph")
        .expect("graph chip drawn in spine")
        .1
        .center();
    win.click(graph_chip);
    win.settle();
    assert!(win.app.graph_on_canvas(), "graph should hold canvas");

    // Select the second node in the graph while the root table remains held,
    // then start `generate-rows`: it should return to the held table's grid
    // without triggering a close question or dropping the draft.
    win.click_text(&kept_name);
    win.settle();

    let spec = operation_ui::spec("generate-rows").expect("generate-rows is built");
    until_making(&mut win, |win| {
        win.app
            .start_operation_spec(&win.ctx, spec, Start::Cell, None);
        win.settle();
    });
    win.settle_reads();
    assert!(
        !win.app.graph_on_canvas(),
        "starting generate-rows switches out of graph view"
    );
    assert_eq!(
        win.app.open_overlay(),
        None,
        "no close question modal should open when starting from graph"
    );
    assert!(
        win.making().is_some(),
        "generate-rows draft stays open on subsequent frames: {:?}",
        win.said()
    );
    assert_eq!(win.grid_columns(), vec!["value"]);
}

#[test]
fn generate_rows_started_from_chart_switches_to_grid_and_previews() {
    use brightfield_shell::operation_ui::{self, Start};
    use brightfield_shell::protocol::NodeView;
    use brightfield_shell::window::CanvasHolds;
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.palette("show-chart");
    win.settle();
    if win.app.split_partner().is_some() {
        win.palette("split-canvas");
        win.settle();
    }
    assert!(
        win.app.split_partner().is_none(),
        "split should be closed so the chart holds the canvas alone"
    );
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "dashboard chart should hold canvas before starting form: {:?}",
        win.app.canvas_holds()
    );

    let spec = operation_ui::spec("generate-rows").expect("generate-rows is built");
    until_making(&mut win, |win| {
        win.app
            .start_operation_spec(&win.ctx, spec, Start::Cell, None);
        win.settle();
    });
    win.settle_reads();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::View {
                view: NodeView::Grid,
                ..
            }
        ),
        "starting generate-rows from a chart switches canvas to the grid: {:?}",
        win.app.canvas_holds()
    );
    assert!(win.making().is_some(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["value"]);
}
