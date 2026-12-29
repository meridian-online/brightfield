//! `grid-cell` in the window: assign points to H3 hexagonal cells at
//! resolution 7 with an optional outline column, keep on Enter, Save, reopen,
//! and run.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "cities.csv";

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

fn prepare_points(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("cities opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("cities".to_string()),
        reads: Vec::new(),
        args: vec![
            ("x".into(), "lon".into()),
            ("y".into(), "lat".into()),
            ("crs".into(), "EPSG:4326".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "city_pts", &req).expect("city_pts records");
}

#[test]
fn grid_cell_previews_h3_index_and_boundary_keeps_saves_reopens_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "name,lon,lat\nSydney,151.2093,-33.8688\nMelbourne,144.9631,-37.8136\n",
        prepare_points,
    )
    .with_height(1200.0);
    win.run_to_end();
    win.show_grid_of("city_pts");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 3 });
    win.settle();

    until_making(&mut win, |w| w.palette("grid-cell"));
    win.settle_reads();
    let draft = win.making().expect("grid-cell draft");
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert_eq!(draft.value("resolution"), Some("7"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(win.grid_columns().iter().any(|c| c == "cell"));
    let cell = win.grid_cell(0, "cell").expect("h3 cell text");
    assert!(
        cell.starts_with("87") && cell.len() == 15,
        "expected resolution-7 H3 hex index, got {cell:?}"
    );

    // Add an optional cell outline column.
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("grid-cell-boundary_column")));
    win.settle();
    win.type_text("outline");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    let outline = win.grid_cell(0, "outline").expect("outline polygon");
    assert!(
        outline.contains("POLYGON"),
        "expected POLYGON cell outline, got {outline}"
    );

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "city_pts_gridded_geom");

    win.save().expect("save records grid-cell");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win
        .model_of(&step_name)
        .contains("h3_latlng_to_cell_string"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let cells = reopened.db_text(&format!("SELECT cell FROM \"{step_name}\" ORDER BY name"));
    assert_eq!(cells.len(), 2);
    assert!(cells.iter().all(|c| c.starts_with("87") && c.len() == 15));
}
