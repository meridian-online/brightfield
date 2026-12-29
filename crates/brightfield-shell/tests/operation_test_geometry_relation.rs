//! `test-geometry-relation` in the window: open over a kept `make-geometry`
//! step's preview (where storage types are unknown), compare two shapes in the
//! same row across relations including `within_distance` on earth, keep on
//! Enter, Save, reopen, and run.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "pairs.csv";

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

fn click_exact(win: &mut OpWindow, text: &str) {
    let at = win
        .text_rects
        .iter()
        .rev()
        .find(|(drawn, _)| drawn == text)
        .unwrap_or_else(|| panic!("no exact text {text:?} drawn: {:?}", win.texts))
        .1
        .center();
    win.click(at);
}

fn prepare_first_shape(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("pairs opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("pairs".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "box_wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "with_box", &req).expect("with_box records");
}

#[test]
fn test_geometry_relation_opens_over_kept_make_geometry_preview_keeps_saves_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "id,box_wkt,pt_wkt\n1,\"POLYGON ((0 0, 2 0, 2 2, 0 2, 0 0))\",\"POINT (1 1)\"\n2,\"POLYGON ((0 0, 2 0, 2 2, 0 2, 0 0))\",\"POINT (5 5)\"\n",
        prepare_first_shape,
    )
    .with_height(1200.0);
    win.run_to_end();
    win.show_grid_of("with_box");
    win.focus_grid();
    // Put cursor on `pt_wkt` (col 2) and keep a second `make-geometry` step without saving!
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();

    until_making(&mut win, |w| w.palette("make-geometry"));
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    let kept_make = win.kept()[0].name.clone();
    win.wait_for_preview();

    // Now we are on the kept `make-geometry` step's preview (unknown storage!).
    // Cursor on `geometry` (last column, index 4) so `begin` picks `geometry`
    // and finds `geom` as `other_geometry` via `named_like_a_shape`.
    win.focus_grid();
    let cols = win.preview_columns();
    let geom_col = cols
        .iter()
        .position(|c| c == "geometry")
        .unwrap_or_else(|| panic!("no geometry column in {cols:?}"));
    win.app.chart_doc_mut().grid_cursor = Some(brightfield_shell::data_grid::GridCursor {
        row: 0,
        col: geom_col,
    });
    win.settle();

    until_making(&mut win, |w| w.palette("test-geometry-relation"));
    win.settle_reads();
    let draft = win.making().expect("test-geometry-relation draft");
    assert_eq!(draft.value("geometry"), Some("geometry"));
    assert_eq!(draft.value("other_geometry"), Some("geom"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "intersects").as_deref(), Some("true"));
    assert_eq!(win.grid_cell(1, "intersects").as_deref(), Some("false"));

    // Switch to `within_distance` with distance `10`, then back to `intersects` and verify cleanup.
    click_exact(&mut win, "Within distance");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("test-geometry-relation-distance")));
    win.settle();
    win.type_text("10");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(1, "within_distance").as_deref(), Some("true"));

    click_exact(&mut win, "Intersects");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("distance"), Some(""));
    assert_eq!(win.making().unwrap().value("surface"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    assert_eq!(win.kept().len(), 2, "{:?}", win.said());
    let rel_step = win.kept()[1].name.clone();
    assert_eq!(rel_step, format!("{kept_make}_related_geometry"));

    win.save().expect("save records both steps");
    assert!(win.manifest_steps().iter().any(|s| s == &rel_step));
    assert!(win.model_of(&rel_step).contains("ST_Intersects"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let flags = reopened.db_text(&format!(
        "SELECT intersects::VARCHAR FROM \"{rel_step}\" ORDER BY id"
    ));
    assert_eq!(flags, vec!["true", "false"]);
}
