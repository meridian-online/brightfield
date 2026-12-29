//! `measure-geometry` in the window: measure area, length, perimeter, and
//! distance (on a flat plane and on the earth in metres), started from the
//! palette, header menu, and `ctrl-shift-a`, kept on Enter, saved, reopened,
//! and run.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "places.csv";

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

fn prepare_two_point_columns(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("places opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let first = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("places".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "wkt_a".into()),
            ("crs".into(), "EPSG:4326".into()),
            ("into".into(), "pt_a".into()),
        ],
    };
    operation::record_step(&runner(), dir, "step_a", &first).expect("step_a records");
    let second = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("step_a".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "wkt_b".into()),
            ("crs".into(), "EPSG:4326".into()),
            ("into".into(), "pt_b".into()),
        ],
    };
    operation::record_step(&runner(), dir, "step_b", &second).expect("step_b records");
}

fn shape_window() -> OpWindow {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "wkt_a,wkt_b\n\"POINT (151.2093 -33.8688)\",\"POINT (144.9631 -37.8136)\"\n",
        prepare_two_point_columns,
    )
    .with_height(1400.0);
    win.run_to_end();
    win.show_grid_of("step_b");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();
    win
}

#[test]
fn measure_geometry_previews_plane_and_earth_matches_starts_keeps_saves_and_runs() {
    let mut win = shape_window();

    // Start from the palette.
    until_making(&mut win, |w| w.palette("measure-geometry"));
    win.settle_reads();
    let palette_draft = win.making().expect("measure-geometry draft from palette");
    assert_eq!(palette_draft.long_name, "measure-geometry");
    assert_eq!(palette_draft.value("geometry"), Some("pt_a"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "area"),
        "{:?}",
        win.grid_columns()
    );
    assert_eq!(win.grid_cell(0, "area").as_deref(), Some("0.0"));

    // Escape and verify key start (`ctrl-shift-a`) and header-menu start give the same draft.
    win.key(egui::Key::Escape);
    win.settle();
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();
    until_making(&mut win, |w| w.press("ctrl-shift-a"));
    assert_eq!(win.making(), Some(palette_draft.clone()));
    win.key(egui::Key::Escape);
    win.settle();
    until_making(&mut win, |w| w.header_menu("pt_a", "Measure shapes"));
    assert_eq!(win.making(), Some(palette_draft));
    win.settle_reads();

    // Switch measure to `distance`, pick `pt_b` as the second shape column, and switch surface to `earth`.
    click_in_inspector(&mut win, "Distance", 0);
    click_in_inspector(&mut win, "pt_b", 1);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("measure"), Some("distance"));
    assert_eq!(win.making().unwrap().value("other_geometry"), Some("pt_b"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "distance"),
        "{:?}",
        win.grid_columns()
    );

    click_in_inspector(&mut win, "Earth (metres)", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("surface"), Some("earth"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    let earth_val: f64 = win
        .grid_cell(0, "distance")
        .expect("earth distance cell")
        .replace(',', "")
        .parse()
        .expect("numeric metres");
    assert!(
        (700_000.0..730_000.0).contains(&earth_val),
        "expected Sydney-Melbourne ~713 km in metres, got {earth_val}"
    );

    // Switch back to flat plane and verify preview stays live, then back to earth to save.
    click_in_inspector(&mut win, "Flat plane", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("surface"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switching measure off `distance` empties `other_geometry`.
    click_in_inspector(&mut win, "Perimeter", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("other_geometry"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch back to distance on earth, keep on Enter, Save, reopen, and run.
    click_in_inspector(&mut win, "Distance", 0);
    click_in_inspector(&mut win, "pt_b", 1);
    click_in_inspector(&mut win, "Earth (metres)", 0);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "step_b_measured_pt_a");

    win.save().expect("save records measure-geometry");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Distance_Spheroid"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let rows = reopened.db_text(&format!(
        "SELECT CAST(round(distance) AS BIGINT)::VARCHAR FROM \"{step_name}\""
    ));
    assert_eq!(rows.len(), 1);
    let db_m: i64 = rows[0].parse().expect("integer metres");
    assert!((700_000..730_000).contains(&db_m), "db distance {db_m}");
}
