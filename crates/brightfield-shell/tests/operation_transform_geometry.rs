//! `transform-geometry` in the window: open on centroid, switch across
//! reproject/simplify/envelope clearing forbidden values, keep, save, reopen,
//! and run.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "polys.csv";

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

fn prepare_shapes(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("polys opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let req = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("polys".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "boxes", &req).expect("boxes records");
}

#[test]
fn transform_geometry_previews_switches_clears_keeps_saves_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "id,wkt\n1,\"POLYGON ((0 0, 2 0, 2 2, 0 2, 0 0))\"\n",
        prepare_shapes,
    )
    .with_height(1200.0);
    win.run_to_end();
    win.show_grid_of("boxes");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();

    until_making(&mut win, |w| w.palette("transform-geometry"));
    win.settle_reads();
    let draft = win.making().expect("transform-geometry draft");
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert_eq!(draft.value("change"), Some("centroid"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "geom").as_deref(), Some("POINT (1 1)"));

    // Switch to `simplify`, enter tolerance, verify preview.
    click_exact(&mut win, "Simplify");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("transform-geometry-tolerance")));
    win.settle();
    win.type_text("0.1");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `reproject`: `tolerance` must be cleared.
    click_exact(&mut win, "Reproject");
    assert_eq!(win.making().unwrap().value("tolerance"), Some(""));
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("transform-geometry-to_crs")));
    win.settle();
    win.type_text("EPSG:3857");
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("transform-geometry-from_crs")));
    win.settle();
    win.type_text("EPSG:4326");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch back to `centroid`: `to_crs` and `from_crs` must be cleared.
    click_exact(&mut win, "Centroid");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("to_crs"), Some(""));
    assert_eq!(win.making().unwrap().value("from_crs"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "geom").as_deref(), Some("POINT (1 1)"));

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "boxes_changed_geom");

    win.save().expect("save records transform-geometry");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Centroid"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let wkt = reopened.db_text(&format!(
        "LOAD spatial; SELECT ST_AsText(geom) FROM \"{step_name}\""
    ));
    assert_eq!(wkt, vec!["POINT (1 1)"]);
}
