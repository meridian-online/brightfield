//! `buffer-geometry` in the window: grow a point into an area from the
//! palette, adjust distance, keep on Enter, Save, reopen, and run.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "points.csv";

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

fn prepare_shapes(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("points opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("points".to_string()),
        reads: Vec::new(),
        args: vec![
            ("x".into(), "x".into()),
            ("y".into(), "y".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "pts", &req).expect("pts records");
}

#[test]
fn buffer_geometry_previews_keeps_saves_reopens_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(FILE, "id,x,y\n1,0,0\n2,10,0\n", prepare_shapes)
        .with_height(1200.0);
    win.run_to_end();
    win.show_grid_of("pts");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 3 });
    win.settle();

    until_making(&mut win, |w| w.palette("buffer-geometry"));
    win.settle_reads();
    let draft = win.making().expect("buffer-geometry draft");
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert_eq!(draft.value("distance"), Some("1"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns(), vec!["id", "x", "y", "geom"]);
    let cell = win.grid_cell(0, "geom").expect("buffered geometry cell");
    assert!(
        cell.contains("POLYGON"),
        "expected POLYGON buffer, got {cell}"
    );

    // Type a new column name into `into`.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("buffer-geometry-into")));
    win.settle();
    win.type_text("buf");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win.grid_columns().iter().any(|c| c == "buf"));

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "pts_buffered_geom");

    win.save().expect("save records buffer-geometry");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Buffer"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let areas = reopened.db_text(&format!(
        "LOAD spatial; SELECT CAST(round(ST_Area(buf), 1) AS VARCHAR) FROM \"{step_name}\" ORDER BY id"
    ));
    assert_eq!(areas.len(), 2);
    // Circle of radius 1 has area ~ pi (~3.1).
    let a0: f64 = areas[0].parse().expect("area float");
    assert!((3.0..3.2).contains(&a0), "expected ~3.14, got {a0}");
}
