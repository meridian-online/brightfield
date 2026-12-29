//! `overlay-geometry` in the window: needs a second table, opens the spine's
//! pick from palette, header menu, and `ctrl-shift-o`, previews intersection
//! and clip (clearing `prefix` on clip), keeps on Enter, saves, reopens, and
//! runs.

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "parcels.csv";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            let deadline = Instant::now() + Duration::from_secs(60);
            while win
                .app
                .spine_pick()
                .is_some_and(|pick| pick.candidates().iter().any(|c| c.columns.is_none()))
            {
                assert!(Instant::now() < deadline, "the columns never arrived");
                std::thread::sleep(Duration::from_millis(5));
                win.run(Vec::new());
            }
            win.settle();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn pick_table(win: &mut OpWindow, target: &str) {
    let count = win
        .app
        .spine_pick()
        .expect("spine pick open")
        .candidates()
        .len();
    for _ in 0..count {
        if win
            .app
            .spine_pick()
            .and_then(|p| p.under_cursor())
            .is_some_and(|c| c.table == target)
        {
            win.key(egui::Key::Enter);
            assert!(win.making().is_some(), "{:?}", win.said());
            win.settle_reads();
            win.wait_for_preview();
            return;
        }
        win.letter(egui::Key::J, "j");
    }
    panic!("table {target:?} not offered in spine pick");
}

fn click_in_inspector(win: &mut OpWindow, text: &str, nth: usize) {
    let matches: Vec<egui::Pos2> = win
        .text_rects
        .iter()
        .filter(|(drawn, rect)| drawn == text && rect.min.x > 1000.0)
        .map(|(_, rect)| rect.center())
        .collect();
    let at = matches
        .get(nth)
        .copied()
        .unwrap_or_else(|| panic!("no inspector text {text:?} #{nth} drawn: {:?}", win.texts));
    win.click(at);
}

fn prepare_two_polygon_tables(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("parcels opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let left_req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("parcels".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "left_wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "left_shapes", &left_req).expect("left_shapes records");
    let right_req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("parcels".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "right_wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "mask_shapes", &right_req).expect("mask_shapes records");
}

#[test]
fn overlay_geometry_needs_second_table_opens_pick_from_all_starts_and_runs() {
    // With no second table, pressing `ctrl-shift-o` states the unmet need.
    let mut single = OpWindow::on_inline_csv_prepared(FILE, "id,val\n1,a\n", |_| {});
    single.cursor_on("val");
    single.press("ctrl-shift-o");
    assert!(single.app.spine_pick().is_none());
    let said = single
        .said()
        .expect("overlay-geometry says it needs a second table");
    assert!(
        said.contains("Cut shapes by another table's shapes"),
        "expected catalogue title in refusal, got {said:?}"
    );

    // With two shape tables: palette, header menu, and `ctrl-shift-o` each open the spine pick.
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "id,left_wkt,right_wkt\n1,\"POLYGON ((0 0, 4 0, 4 4, 0 4, 0 0))\",\"POLYGON ((2 0, 6 0, 6 4, 2 4, 2 0))\"\n",
        prepare_two_polygon_tables,
    )
    .with_height(1200.0);
    win.run_to_end();
    win.show_grid_of("left_shapes");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 3 });
    win.settle();

    // Key start opens spine pick.
    until_picking(&mut win, |w| w.press("ctrl-shift-o"));
    win.key(egui::Key::Escape);
    win.settle();

    // Header menu start opens spine pick.
    until_picking(&mut win, |w| {
        w.header_menu("geom", "Cut shapes by another table's shapes")
    });
    win.key(egui::Key::Escape);
    win.settle();

    // Palette start -> pick `mask_shapes`.
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 3 });
    win.settle();
    until_picking(&mut win, |w| w.palette("overlay-geometry"));
    pick_table(&mut win, "mask_shapes");

    let draft = win.making().expect("overlay-geometry draft");
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let geom = win.grid_cell(0, "geom").expect("intersection polygon");
    assert!(geom.contains("POLYGON"), "expected POLYGON, got {geom}");

    // Enter prefix, then switch to `Clip`: `prefix` must be cleared.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("overlay-geometry-prefix")));
    win.settle();
    win.type_text("m_");
    win.settle_reads();
    click_in_inspector(&mut win, "Clip", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("prefix"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch back to Intersection, keep, save, reopen, and run.
    click_in_inspector(&mut win, "Intersection", 0);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "left_shapes_overlaid_mask_shapes");

    win.save().expect("save records overlay-geometry");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Intersection"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let areas = reopened.db_text(&format!(
        "LOAD spatial; SELECT CAST(round(ST_Area(geom), 1) AS VARCHAR) FROM \"{step_name}\""
    ));
    assert_eq!(areas, vec!["8.0"]);
}
