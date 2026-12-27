//! The window at its smallest, 960 by 640 points: the title band still draws
//! the mark, the name, every stage tab, Share and Run with none on another,
//! the regions still tile the window, the grid still shows four columns, and
//! the status band still draws its run status and its keys hint apart.
//!
//! Drawn over a data file just dropped and over a saved Protocol, since the
//! two open with different rails.

use std::path::PathBuf;

use crate::support::scenes::{self, Window};
use brightfield_shell::window::{Boot, KEYS_HINT_STATUS_ID, RUN_STATUS_ID};
use brightfield_workbench::arrangement::{self, Extent, RegionId};
use brightfield_workbench::MIN_WINDOW_SIZE;

/// The window's smallest size, as the screen a frame is drawn in.
fn smallest() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::from(MIN_WINDOW_SIZE))
}

/// A data file just dropped, with nothing saved: the housing sample, copied where this test may
/// write beside it.
fn dropped_file() -> Window {
    let folder = scenes::scratch()
        .join("input")
        .join(format!("minimum-size-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("an input folder");
    let csv = folder.join("california_housing_sample.csv");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the fixture copies");
    let boot = Boot::data_file(&csv.to_string_lossy()).expect("the housing sample opens");
    Window::open(boot)
}

/// A saved Protocol of one table, with the table's rows on the canvas.
fn saved_protocol() -> Window {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.settle();
    win
}

/// The title band's stage tabs, as wide as each was drawn.
fn tab_widths(win: &Window) -> Vec<f32> {
    win.app
        .ribbon_tab_rects()
        .iter()
        .map(|(_, rect)| rect.width())
        .collect()
}

/// Hold `win` to the smallest window's rules. `what` names the document in a failure.
fn holds_at_the_smallest_size(mut win: Window, what: &str) {
    // What the tabs are at a size with room to spare, to hold the smallest size to: the same
    // tabs, the contextual one among them.
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    win.settle();
    let roomy_tabs = tab_widths(&win);
    assert!(
        roomy_tabs.len() >= 5,
        "{what}: a roomy window drew {} stage tabs, so the contextual tab is not among them",
        roomy_tabs.len()
    );
    assert!(
        !win.app.ribbon_tabs_cut(),
        "{what}: a roomy window cuts its tabs short"
    );

    win.screen = smallest();
    win.settle();
    let screen = win.screen;

    // ---- the title band
    let mark = win
        .app
        .mark_rect()
        .unwrap_or_else(|| panic!("{what}: no mark"));
    let name = win
        .app
        .title_name_rect()
        .unwrap_or_else(|| panic!("{what}: no name"));
    let share = win
        .app
        .share_control_rect()
        .unwrap_or_else(|| panic!("{what}: no Share"));
    let run = win
        .app
        .run_control_rect()
        .unwrap_or_else(|| panic!("{what}: no Run"));
    let tabs = win.app.ribbon_tab_rects().to_vec();
    let widths = tab_widths(&win);
    assert_eq!(
        widths.len(),
        roomy_tabs.len(),
        "{what}: the smallest window drew {} of {} stage tabs",
        widths.len(),
        roomy_tabs.len()
    );
    // The four stage tabs are as wide as in a roomy window. The contextual tab, last, may say
    // less (it gives up its node's name on a narrow band), and no tab is cut.
    for (i, (narrow, roomy)) in widths.iter().zip(&roomy_tabs).enumerate().take(4) {
        assert!(
            (narrow - roomy).abs() < 0.5,
            "{what}: stage tab {i} is cut to {narrow}pt of its {roomy}pt"
        );
    }
    assert!(
        !win.app.ribbon_tabs_cut(),
        "{what}: the title band cuts its tabs short: {tabs:?}"
    );
    let mut row: Vec<(String, egui::Rect)> =
        vec![("the mark".to_owned(), mark), ("the name".to_owned(), name)];
    row.extend(
        tabs.iter()
            .map(|(pick, rect)| (format!("the tab {pick:?}"), *rect)),
    );
    row.push(("Share".to_owned(), share));
    row.push(("Run".to_owned(), run));
    for (label, rect) in &row {
        assert!(
            screen.contains_rect(*rect) && rect.width() > 0.0,
            "{what}: {label} at {rect:?} is not whole in the window"
        );
    }
    for pair in row.windows(2) {
        let ((before, a), (after, b)) = (&pair[0], &pair[1]);
        assert!(
            a.right() <= b.left() + 0.5,
            "{what}: {before} at {a:?} runs into {after} at {b:?}"
        );
    }

    // ---- the regions tile the window
    let drawn: Vec<(RegionId, egui::Rect)> = arrangement::default_arrangement()
        .regions
        .iter()
        .filter(|region| !matches!(region.extent, Extent::Overlay(_)))
        .filter_map(|region| win.app.region_rect(region.id).map(|rect| (region.id, rect)))
        .collect();
    assert!(
        drawn.len() >= 4,
        "{what}: only {} regions drew: {drawn:?}",
        drawn.len()
    );
    let mut covered = 0.0;
    for (i, (id, rect)) in drawn.iter().enumerate() {
        assert!(
            screen.expand(0.5).contains_rect(*rect),
            "{what}: {id} at {rect:?} leaves the window"
        );
        covered += rect.area();
        for (other, against) in &drawn[i + 1..] {
            let shared = rect.intersect(*against);
            assert!(
                shared.width() < 0.5 || shared.height() < 0.5,
                "{what}: {id} at {rect:?} lies over {other} at {against:?}"
            );
        }
    }
    assert!(
        (covered - screen.area()).abs() < 1.0,
        "{what}: the regions cover {covered} of the window's {} square points: {drawn:?}",
        screen.area()
    );

    // ---- the grid
    let grid = win
        .app
        .chart_doc()
        .grid_drawn()
        .unwrap_or_else(|| panic!("{what}: no grid on the canvas"));
    assert!(
        grid.on_screen() >= 4,
        "{what}: the grid shows {} of its {} columns",
        grid.on_screen(),
        grid.columns
    );

    // ---- the status band
    let foot = win.app.rail().rects.clone();
    for id in [RUN_STATUS_ID, KEYS_HINT_STATUS_ID] {
        assert!(
            foot.iter()
                .any(|(drawn, rect)| *drawn == id && rect.width() > 0.0),
            "{what}: the status band drew no {id}: {foot:?}"
        );
    }
    for (i, (id, rect)) in foot.iter().enumerate() {
        assert!(
            screen.expand(0.5).contains_rect(*rect),
            "{what}: the status band's {id} at {rect:?} leaves the window"
        );
        for (other, against) in &foot[i + 1..] {
            let shared = rect.intersect(*against);
            assert!(
                shared.width() < 0.5 || shared.height() < 0.5,
                "{what}: the status band's {id} at {rect:?} lies over {other} at {against:?}"
            );
        }
    }
}

#[test]
fn a_dropped_file_holds_at_the_smallest_window() {
    holds_at_the_smallest_size(dropped_file(), "a dropped file");
}

#[test]
fn a_saved_protocol_holds_at_the_smallest_window() {
    holds_at_the_smallest_size(saved_protocol(), "a saved Protocol");
}
