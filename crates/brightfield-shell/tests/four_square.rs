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

use crate::support::scenes;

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

/// Switch a raw single-file window from its calm opening Grid onto its live
/// generated dashboard.
fn show_chart(win: &mut scenes::Window) {
    if win.app.canvas_holds().view() == Some(brightfield_shell::protocol::NodeView::Grid) {
        win.app.open_queue().ask_verb("show-chart");
        win.settle();
    }
}

/// A window over the housing sample with a draft chart open over its table.
fn drafted() -> (scenes::Window, String) {
    let mut win = scenes::data_file();
    show_chart(&mut win);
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

/// Put `column` on `channel` through the band: a click on the channel's
/// cell opens its list of columns under the spine, and a click on the
/// column's row there keeps it.
///
/// The window is made taller and the spine opened first, so the list has the
/// room under the spine to be drawn there rather than as a card over the plot.
fn put(win: &mut scenes::Window, column: &str, channel: ShelfChannel) {
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1200.0));
    win.settle();
    win.expand_spine();
    let cell = win.app.shelf_drawn().expect("the band drew").cells[channel.index()];
    win.click(cell.center());
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Column && r.label == column)
        .unwrap_or_else(|| panic!("the list under the spine drew no row for {column}"))
        .rect;
    win.click(row.center());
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
        doc.composed.plots.len() > 1,
        "the page holds {} plots, not the dashboard's",
        doc.composed.plots.len()
    );
    // The draft draws its whole page, as the saved dashboard file does when
    // opened: the hero and its tiles, not the hero alone.
    assert_eq!(
        doc.composed_plots(),
        doc.composed.plots.len(),
        "the draft composed {} of its {} plots",
        doc.composed_plots(),
        doc.composed.plots.len()
    );
    let viewport = win.app.chart_viewport().expect("the chart pane drew");
    let rects = win.app.composed_plot_rects();
    let tile = rects
        .iter()
        .skip(1)
        .find(|rect| rect.is_positive())
        .expect("a tile beside the hero was drawn");
    assert!(
        viewport.intersects(*tile),
        "the first tile {tile:?} is outside the pane {viewport:?}"
    );
    assert!(win.app.title().contains(UNSAVED_MARK));
}

/// **A dashboard draft keeps its whole page** through a reflow, a Save and
/// the saved file read back, and a column put on the shelf; a draft closed
/// without saving puts back the table's generated dashboard, its hero alone.
#[test]
fn a_dashboard_draft_keeps_its_whole_page_and_closing_it_puts_back_the_hero_alone() {
    use brightfield_shell::overlays::CloseAnswer;
    let mut win = scenes::data_file();
    show_chart(&mut win);
    assert_eq!(
        win.app.chart_doc().composed_plots(),
        1,
        "fixture check: the generated dashboard composes its hero alone"
    );
    let generated = plot_paths(&win);
    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table));
    win.settle();
    assert!(win.app.pick_suggestion(&ctx, 3), "the pick was refused");
    win.settle();
    let whole = |win: &scenes::Window| {
        let doc = win.app.chart_doc();
        (doc.composed_plots(), doc.composed.plots.len())
    };
    let (drawn, plots) = whole(&win);
    assert!(plots > 1 && drawn == plots, "{drawn} of {plots}");
    let page = plot_paths(&win);

    // A reflow to another window keeps the whole page.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
    win.settle();
    assert_eq!(
        whole(&win),
        (plots, plots),
        "a reflow composed the hero alone"
    );

    // Closing without saving puts the table's dashboard back, hero alone.
    win.press("cmd-w");
    assert_eq!(
        win.app.open_overlay(),
        Some("close-question"),
        "{}",
        win.said()
    );
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    win.settle();
    assert!(
        win.app.draft().is_none(),
        "the draft stayed: {}",
        win.said()
    );
    assert_eq!(
        plot_paths(&win),
        generated,
        "the dashboard's page is not back"
    );
    assert_eq!(win.app.chart_doc().composed_plots(), 1);

    // A second dashboard draft, edited on the shelf, keeps its whole page.
    assert!(win.app.open_draft(&ctx, &table));
    win.settle();
    assert!(
        win.app.pick_suggestion(&ctx, 3),
        "the second pick was refused"
    );
    win.settle();
    assert_eq!(plot_paths(&win), page, "the second draft drew another page");
    let column = win
        .app
        .protocol_model()
        .source()
        .and_then(|s| s.profiles.first().map(|p| p.name.clone()))
        .expect("a column");
    put(&mut win, &column, ShelfChannel::Colour);
    let (drawn, plots) = whole(&win);
    assert_eq!(drawn, plots, "the shelf edit composed {drawn} of {plots}");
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
fn place_at(win: &mut scenes::Window, label: &str) -> egui::Pos2 {
    win.expand_spine();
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
    show_chart(&mut win);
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
    show_chart(&mut win);
    let before = win.app.canvas_holds().clone();
    let plots = plot_paths(&win);
    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table));
    win.settle();
    let dashboard = place_at(&mut win, "dashboard");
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
    let dashboard = place_at(&mut win, "dashboard");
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
    assert!(
        win.app.four_square_cells().is_some(),
        "the four-square is gone after the run: {}",
        win.said()
    );
}

/// Build a 14,132-row, 16-column earthquakes-shaped CSV matching the scale
/// where synchronous four-square composition froze the UI thread and squashed
/// the dashboard preview cell.
fn earthquakes_14k_csv() -> String {
    use std::fmt::Write as _;
    const ROWS: usize = 14_132;
    let mut out = String::with_capacity(ROWS * 120);
    out.push_str(
        "time,latitude,longitude,depth,mag,magType,nst,gap,dmin,rms,net,\
         horizontalError,depthError,magError,magNst,status\n",
    );
    let mag_types = ["ml", "mb", "md", "mw", "mwr"];
    let nets = ["us", "ak", "nc", "ci", "hv", "pr"];
    let statuses = ["reviewed", "automatic"];
    for row in 0..ROWS {
        let r = row as f64;
        let day = (row % 28) + 1;
        let month = ((row / 28) % 12) + 1;
        let hour = row % 24;
        let lat = -60.0 + (r * 3.17) % 130.0;
        let lon = -180.0 + (r * 7.31) % 360.0;
        let depth = (r * 1.93) % 660.0;
        let mag = 1.5 + (r * 0.37) % 6.5;
        let nst = 5 + (row % 120);
        let gap = (r * 11.3) % 320.0;
        let dmin = (r * 0.13) % 15.0;
        let rms = 0.05 + (r * 0.07) % 1.4;
        let herr = 0.2 + (r * 0.19) % 12.0;
        let derr = 0.1 + (r * 0.23) % 18.0;
        let merr = 0.01 + (r * 0.03) % 0.5;
        let mnst = 2 + (row % 90);
        let _ = writeln!(
            out,
            "2024-{month:02}-{day:02}T{hour:02}:15:00Z,{lat:.4},{lon:.4},{depth:.2},{mag:.2},\
             {},{nst},{gap:.1},{dmin:.3},{rms:.2},{},{herr:.2},{derr:.2},{merr:.3},{mnst},{}",
            mag_types[row % mag_types.len()],
            nets[row % nets.len()],
            statuses[row % statuses.len()],
        );
    }
    out
}

/// Opening the suggestion four-square on 14,132 rows composes cell previews on
/// its background worker without blocking the UI thread, renders a clean
/// non-overlapping dashboard preview cell with no rotated y-axis titles on its
/// stacked tiles, and still loads the full multi-column dashboard when picked.
#[test]
fn opening_the_four_square_on_14k_rows_composes_off_thread_and_lays_out_dashboard_cleanly() {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("earthquakes-14k-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp folder");
    let data = dir.join("earthquakes_2024.csv");
    std::fs::write(&data, earthquakes_14k_csv()).expect("earthquakes fixture writes");

    let boot = brightfield_shell::window::Boot::data_file(data.to_str().expect("utf-8 path"))
        .expect("earthquakes opens");
    let mut win = scenes::Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();

    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_draft(&ctx, &table),
        "open_draft refused over 14k rows: {}",
        win.said()
    );

    // First frame starts background composition rather than blocking inline.
    let began = std::time::Instant::now();
    let first_start = std::time::Instant::now();
    win.run(vec![Vec::new()]);
    let first_frame = first_start.elapsed();
    assert!(
        win.app.four_square_pending(),
        "four-square should compose on its worker instead of blocking the first frame"
    );

    let mut frames = 0usize;
    let mut longest = first_frame;
    let mut saw_engine_query = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.four_square_pending() {
        assert!(
            std::time::Instant::now() < deadline,
            "four-square worker did not finish in 60s ({} ready)",
            win.app.four_square_pictures_ready()
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
        let frame_start = std::time::Instant::now();
        win.run(vec![Vec::new()]);
        longest = longest.max(frame_start.elapsed());
        if win
            .app
            .chart_doc()
            .activity
            .is_live(brightfield_workbench::activity::Activity::EngineQuery)
        {
            saw_engine_query = true;
        }
        frames += 1;
    }
    let whole = began.elapsed();

    assert!(
        frames >= 2,
        "frames should keep drawing while the four-square worker composes (got {frames})"
    );
    assert!(
        longest < whole / 2,
        "longest UI frame ({longest:?}) should stay well below half of total compose time ({whole:?})"
    );
    assert!(
        saw_engine_query,
        "EngineQuery activity should be live while the four-square worker composes"
    );
    // Run one more frame while the four-square stays shown (no document swap)
    // to verify frame.rs clears EngineQuery when composition completes.
    win.run(vec![Vec::new()]);
    assert!(
        !win.app
            .chart_doc()
            .activity
            .is_live(brightfield_workbench::activity::Activity::EngineQuery),
        "EngineQuery activity stayed live after all four-square previews landed"
    );
    assert_eq!(
        win.app.four_square_pictures_ready(),
        4,
        "all four suggestion cells should compose cleanly"
    );

    // Inspect the composed dashboard preview cell (cell 3).
    let preview = win
        .app
        .four_square_picture(3)
        .expect("dashboard preview cell composed");
    assert_eq!(
        preview.plots.len(),
        4,
        "wide 16-column dashboard preview should cap at hero + 3 stacked tiles, got {}",
        preview.plots.len()
    );
    for (i, plot) in preview.plots.iter().enumerate() {
        assert!(
            plot.rect.width >= 140.0 && plot.rect.height >= 100.0,
            "dashboard preview plot {i} is squashed: {}x{}",
            plot.rect.width,
            plot.rect.height
        );
        let plot_w = plot.layout.plot_x_end() - plot.layout.plot_x_start();
        let plot_h = plot.layout.plot_y_end() - plot.layout.plot_y_start();
        assert!(
            plot_w > 20.0 && plot_h > 20.0,
            "dashboard preview plot {i} has collapsed inner area: {plot_w:.1}x{plot_h:.1}"
        );
        if i > 0 {
            assert!(
                plot.axes.y.as_ref().and_then(|y| y.title).is_none(),
                "stacked dashboard preview tile {i} should not draw a rotated y-axis title"
            );
        }
    }
    for i in 0..preview.plots.len() {
        for j in (i + 1)..preview.plots.len() {
            let a = preview.plots[i].rect;
            let b = preview.plots[j].rect;
            let separated = a.x + a.width <= b.x + 0.5
                || b.x + b.width <= a.x + 0.5
                || a.y + a.height <= b.y + 0.5
                || b.y + b.height <= a.y + 0.5;
            assert!(
                separated,
                "dashboard preview plots {i} ({a:?}) and {j} ({b:?}) overlap"
            );
        }
    }

    let preview_plots = preview.plots.len();
    // Picking the dashboard cell still loads the full multi-column dashboard.
    assert!(win.app.pick_suggestion(&ctx, 3), "picking dashboard failed");
    win.settle();
    assert!(
        win.app.chart_doc().composed.plots.len() > preview_plots,
        "picked dashboard should load every plottable column, not just the preview cap ({} vs {preview_plots})",
        win.app.chart_doc().composed.plots.len(),
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Picking a cell or leaving an untouched draft while the four-square worker
/// is still composing cancels the batch without joining on the UI thread and
/// leaves no EngineQuery activity stuck live.
#[test]
fn picking_a_cell_while_previews_compose_leaves_no_stuck_activity() {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("earthquakes-cancel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp folder");
    let data = dir.join("earthquakes_2024.csv");
    std::fs::write(&data, earthquakes_14k_csv()).expect("earthquakes fixture writes");

    let boot = brightfield_shell::window::Boot::data_file(data.to_str().expect("utf-8 path"))
        .expect("earthquakes opens");
    let mut win = scenes::Window::open(boot);
    win.settle();

    let table = held(&win);
    let ctx = win.ctx.clone();
    assert!(win.app.open_draft(&ctx, &table));
    win.run(vec![Vec::new()]);
    assert!(win.app.four_square_pending());
    // Draw one more frame so frame.rs marks EngineQuery live before we cancel.
    win.run(vec![Vec::new()]);

    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    assert!(win.app.four_square_cells().is_none());
    assert!(!win.app.four_square_pending());
    assert!(
        !win.app
            .chart_doc()
            .activity
            .is_live(brightfield_workbench::activity::Activity::EngineQuery),
        "EngineQuery activity stayed live after picking a four-square cell"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Opening a 12-column CSV, saving a `Filter rows` step (`status = 'returned'`),
/// running it, and opening `New chart` omits internal `__source_file`,
/// `__source_part`, and `__source_row` staging columns from the filtered
/// output snapshot, the Grid, the Columns tab, and the four-square chart
/// suggestions (`binned-histogram`, `scatter`, and `dashboard`).
#[test]
fn saved_filtered_csv_step_omits_internal_lineage_from_grid_and_new_chart_suggestions() {
    use brightfield_shell::design::Mode;
    use brightfield_shell::node_rows::{rows_from_run, NodeRows};
    use brightfield_shell::open_queue::OpenRequest;
    use brightfield_shell::run::Runner;
    use brightfield_shell::window::{Boot, MeridianApp};
    use std::time::{Duration, Instant};

    let expected_columns = [
        "order_id",
        "order_date",
        "customer_id",
        "region",
        "category",
        "product",
        "status",
        "quantity",
        "unit_price",
        "discount",
        "shipping_cost",
        "total_amount",
    ];
    let mut csv = format!("{}\n", expected_columns.join(","));
    // Interleave returned and completed orders so `__source_row` has gaps in
    // the filtered table (which would otherwise defeat `numbers_the_rows`).
    let rows = [
        (
            1001,
            "2026-01-03",
            501,
            "North",
            "Apparel",
            "Jacket",
            "completed",
            1,
            120.0,
            0.0,
            8.5,
            128.5,
        ),
        (
            1002,
            "2026-01-04",
            502,
            "South",
            "Home",
            "Lamp",
            "returned",
            2,
            45.0,
            5.0,
            6.0,
            91.0,
        ),
        (
            1003,
            "2026-01-05",
            503,
            "East",
            "Tech",
            "Mouse",
            "completed",
            3,
            25.0,
            0.0,
            4.0,
            79.0,
        ),
        (
            1004,
            "2026-01-06",
            504,
            "West",
            "Apparel",
            "Boots",
            "returned",
            1,
            160.0,
            10.0,
            9.0,
            159.0,
        ),
        (
            1005,
            "2026-01-07",
            505,
            "North",
            "Tech",
            "Keyboard",
            "completed",
            2,
            85.0,
            5.0,
            5.0,
            170.0,
        ),
        (
            1006,
            "2026-01-08",
            506,
            "South",
            "Home",
            "Kettle",
            "returned",
            4,
            38.0,
            4.0,
            7.5,
            155.5,
        ),
        (
            1007,
            "2026-01-09",
            507,
            "East",
            "Apparel",
            "Scarf",
            "completed",
            5,
            18.0,
            0.0,
            3.5,
            93.5,
        ),
        (
            1008,
            "2026-01-10",
            508,
            "West",
            "Tech",
            "Webcam",
            "returned",
            2,
            92.0,
            8.0,
            6.5,
            182.5,
        ),
        (
            1009,
            "2026-01-11",
            509,
            "North",
            "Home",
            "Mug",
            "completed",
            6,
            14.0,
            2.0,
            4.5,
            86.5,
        ),
        (
            1010,
            "2026-01-12",
            510,
            "South",
            "Apparel",
            "Coat",
            "returned",
            3,
            210.0,
            15.0,
            12.0,
            627.0,
        ),
        (
            1011,
            "2026-01-13",
            511,
            "East",
            "Tech",
            "Stand",
            "completed",
            1,
            55.0,
            0.0,
            5.5,
            60.5,
        ),
        (
            1012,
            "2026-01-14",
            512,
            "West",
            "Home",
            "Blanket",
            "returned",
            5,
            64.0,
            6.0,
            9.5,
            323.5,
        ),
    ];
    for (id, date, cust, region, cat, prod, status, qty, price, disc, ship, total) in rows {
        csv.push_str(&format!(
            "{id},{date},{cust},{region},{cat},{prod},{status},{qty},{price},{disc},{ship},{total}\n"
        ));
    }

    let root = scenes::scratch();
    let input_dir = root
        .join("input")
        .join(format!("ecommerce-orders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&input_dir);
    std::fs::create_dir_all(&input_dir).expect("create input dir");
    let csv_path = input_dir.join("ecommerce_orders.csv");
    std::fs::write(&csv_path, csv).expect("write ecommerce_orders.csv");

    let app = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);

    fn step_until(
        harness: &mut egui_kittest::Harness<'_, MeridianApp>,
        timeout: Duration,
        mut done: impl FnMut(&MeridianApp) -> bool,
        what: &str,
    ) {
        let start = Instant::now();
        while start.elapsed() < timeout {
            harness.step();
            if done(harness.state()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    }

    // 1. Open the 12-column CSV through the real own-files Protocol flow.
    harness
        .state_mut()
        .open_queue()
        .push(OpenRequest::Path(csv_path.clone()));
    step_until(
        &mut harness,
        Duration::from_secs(30),
        |app| app.own_protocol().is_some() && !app.work_outstanding(),
        "ecommerce_orders.csv to open as an own-files Protocol",
    );
    let protocol_dir = harness
        .state()
        .own_protocol()
        .expect("own-files protocol")
        .dir
        .clone();

    // 2. Apply `Filter rows` (`status = 'returned'`) and save (`Cmd+S`).
    harness
        .state_mut()
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("status = 'returned'".to_owned()),
            order: None,
        });
    harness.step();
    let ctx = harness.ctx.clone();
    let saved = harness
        .state_mut()
        .save_protocol(&ctx)
        .expect("save_protocol returned None");
    assert!(saved.is_ok(), "saving filtered step failed: {saved:?}");
    harness.step();

    let filtered_label = "ecommerce_orders_filtered_by_status";
    let filtered_node = harness
        .state()
        .protocol_model()
        .node_of_step_table(filtered_label)
        .cloned()
        .expect("saved filtered step node exists on the spine");

    // 3. Move to the filtered step's Grid (triggering the preview run that
    //    materialises `ecommerce_orders_filtered_by_status` in DuckDB) and
    //    verify both the Grid header band and the Columns tab unconditionally
    //    before opening `New chart`.
    assert!(
        !harness.state_mut().move_to_node(
            &ctx,
            &filtered_node,
            brightfield_shell::node_activity::NodeActivity::Grid,
        ) || harness.state().protocol_model().table() == Some(&filtered_node),
        "move_to_node should start preview run or immediately hold the filtered step"
    );
    step_until(
        &mut harness,
        Duration::from_secs(30),
        |app| {
            app.protocol_model().table() == Some(&filtered_node)
                && !app.run_in_progress()
                && !app.work_outstanding()
        },
        "preview run to materialise and move to ecommerce_orders_filtered_by_status",
    );
    // Open the right rail on the Columns tab so `column_explorer_drawn` is
    // guaranteed to draw over the filtered step's Grid.
    harness
        .state_mut()
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Columns);
    harness.step();
    harness.step();

    // 4. Grid and Columns tab assertions: only the 12 business columns appear.
    let band_cols: Vec<String> = harness
        .state()
        .chart_doc()
        .grid_band_facts()
        .columns()
        .map(|f| f.column.clone())
        .collect();
    assert_eq!(
        band_cols, expected_columns,
        "filtered step grid header band must show only the 12 business columns"
    );
    let explorer = harness
        .state()
        .column_explorer_drawn()
        .expect("Columns tab must draw over the filtered step grid");
    let explorer_cols: Vec<&str> = explorer.rows.iter().map(|r| r.column.as_str()).collect();
    assert_eq!(
        explorer_cols, expected_columns,
        "Columns tab must list only the 12 business columns in order"
    );

    // 5. Open `View -> New chart` over the filtered step and wait for the
    //    four-square cards to finish composing.
    harness.state_mut().open_queue().ask_verb("new-chart");
    step_until(
        &mut harness,
        Duration::from_secs(30),
        |app| app.four_square_cells().is_some() && !app.four_square_pending(),
        "New chart four-square to open and finish composing",
    );

    // 6. Engine integration assertion: `rows_from_run` omits `__source_*` from
    //    the filtered output Parquet snapshot and keeps the 12 CSV columns in order.
    let snap_dir = tempfile::tempdir().expect("snapshot temp dir");
    let snap = rows_from_run(
        &protocol_dir,
        &[filtered_label.to_owned()],
        snap_dir.path(),
        false,
    )
    .expect("rows_from_run succeeds");
    let NodeRows::Ready { tables, .. } = snap else {
        panic!("expected Ready snapshot for {filtered_label}, got {snap:?}");
    };
    let parquet_path = &tables[0].1;
    let conn = duckdb::Connection::open_in_memory().expect("duckdb opens");
    let describe_sql = format!(
        "DESCRIBE SELECT * FROM read_parquet('{}')",
        parquet_path.to_string_lossy().replace('\'', "''")
    );
    let mut stmt = conn.prepare(&describe_sql).expect("describe prepares");
    let output_cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("describe runs")
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        output_cols, expected_columns,
        "filtered output snapshot leaked internal staging columns or altered column order"
    );

    // 7. Four-square suggestion assertions: binned-histogram, scatter, and
    //    dashboard cards omit `__source_file`, `__source_part`, and `__source_row`.
    let specs = harness
        .state()
        .four_square_specs()
        .expect("four-square specs available");
    assert!(
        specs[0].is_some() && specs[1].is_some() && specs[3].is_some(),
        "expected binned-histogram, scatter, and dashboard specs: {specs:?}"
    );
    for (i, spec_opt) in specs.iter().enumerate() {
        if let Some(spec) = spec_opt {
            for lineage in brightfield_ossie::LINEAGE {
                assert!(
                    !spec.contains(lineage),
                    "four-square card {i} plotted internal lineage column {lineage}:\n{spec}"
                );
            }
        }
    }

    // 8. A previously saved chart that explicitly references `__source_row` on
    //    the filtered step still composes when opened, while the Grid stays
    //    free of `__source_*` columns.
    let charts_dir = protocol_dir.join("charts");
    std::fs::create_dir_all(&charts_dir).expect("create charts dir");
    let lineage_chart_path = charts_dir.join("by_source_row.yaml");
    std::fs::write(
        &lineage_chart_path,
        format!(
            "plot:\n  - mark: dot\n    data:\n      from: {filtered_label}\n    x: __source_row\n    y: total_amount\n"
        ),
    )
    .expect("write lineage chart");

    let reopened = MeridianApp::headless(Boot::empty(), Mode::Light)
        .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))));
    let mut reopen_harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), reopened);
    reopen_harness
        .state_mut()
        .open_queue()
        .push(OpenRequest::Path(protocol_dir.clone()));
    step_until(
        &mut reopen_harness,
        Duration::from_secs(30),
        |app| {
            app.protocol_model()
                .node_of_step_table(filtered_label)
                .is_some()
                && !app.work_outstanding()
        },
        "reopened protocol to finish loading",
    );
    let chart_node = reopen_harness
        .state()
        .protocol_model()
        .charts_reading(
            reopen_harness
                .state()
                .protocol_model()
                .node_of_step_table(filtered_label)
                .expect("filtered node in reopened protocol"),
        )
        .into_iter()
        .find(|id| {
            reopen_harness
                .state()
                .protocol_model()
                .label_of(id)
                .is_some_and(|l| l == "by_source_row")
        })
        .expect("saved by_source_row chart node exists after reopen");
    let reopen_filtered = reopen_harness
        .state()
        .protocol_model()
        .node_of_step_table(filtered_label)
        .cloned()
        .expect("filtered node exists");
    let reopen_ctx = reopen_harness.ctx.clone();
    // Open the saved chart referencing `__source_row` through the spine/activity path.
    reopen_harness.state_mut().move_to_node(
        &reopen_ctx,
        &reopen_filtered,
        brightfield_shell::node_activity::NodeActivity::Grid,
    );
    step_until(
        &mut reopen_harness,
        Duration::from_secs(30),
        |app| app.protocol_model().table() == Some(&reopen_filtered) && !app.work_outstanding(),
        "reopened window to hold filtered step",
    );
    reopen_harness
        .state_mut()
        .open_queue()
        .ask_verb("show-chart");
    reopen_harness.step();
    reopen_harness.step();
    assert_eq!(
        reopen_harness.state().canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_node,
            table: reopen_filtered,
        },
        "saved chart referencing __source_row must open and compose cleanly"
    );
    assert!(
        !reopen_harness.state().chart_doc().composed.plots.is_empty(),
        "saved chart referencing __source_row must compose a plot"
    );
    let reopened_band_cols: Vec<String> = reopen_harness
        .state()
        .chart_doc()
        .grid_band_facts()
        .columns()
        .map(|f| f.column.clone())
        .collect();
    assert_eq!(
        reopened_band_cols, expected_columns,
        "companion grid beside a lineage-referencing chart must still omit __source_* columns"
    );

    let _ = std::fs::remove_dir_all(&input_dir);
}
