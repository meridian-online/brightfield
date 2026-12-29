//! `join-spatial` in the window: join two tables by place through the spine's
//! pick, switch between left/inner and intersects/within_distance, keep on
//! Enter, Save, reopen, and run.

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "sites.csv";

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

fn prepare_sites_and_zones(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("sites opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let pts = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("sites".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "pt_wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "site_pts", &pts).expect("site_pts records");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT 'North' AS zone_name, 'POLYGON ((0 0, 4 0, 4 4, 0 4, 0 0))' AS poly_wkt",
        "zones_raw",
    )
    .expect("zones_raw records");
    let zones = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("zones_raw".to_string()),
        reads: Vec::new(),
        args: vec![
            ("format".into(), "wkt".into()),
            ("column".into(), "poly_wkt".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "zones", &zones).expect("zones records");
}

#[test]
fn join_spatial_previews_left_inner_and_within_distance_keeps_saves_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "site,pt_wkt\nInside,\"POINT (1 1)\"\nOutside,\"POINT (10 10)\"\n",
        prepare_sites_and_zones,
    )
    .with_height(1300.0);
    win.run_to_end();
    win.show_grid_of("site_pts");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 2 });
    win.settle();

    until_picking(&mut win, |w| w.palette("join-spatial"));
    pick_table(&mut win, "zones");

    let draft = win.making().expect("join-spatial draft");
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "zones_zone_name"),
        "{:?}",
        win.grid_columns()
    );
    assert_eq!(
        win.grid_cell(0, "zones_zone_name").as_deref(),
        Some("North")
    );
    assert_eq!(win.grid_cell(1, "zones_zone_name").as_deref(), Some("NULL"));

    // Switch to `within_distance` with distance 2, then back to `intersects` and verify cleanup.
    click_in_inspector(&mut win, "Within distance", 0);
    win.ctx
        .memory_mut(|m| m.request_focus(egui::Id::new("join-spatial-distance")));
    win.settle();
    win.type_text("2");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    click_in_inspector(&mut win, "Intersects", 0);
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("distance"), Some(""));
    assert_eq!(win.making().unwrap().value("surface"), Some(""));

    // Switch join kind to Inner -> only the matching row remains.
    click_in_inspector(&mut win, "Inner (matched only)", 0);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "site").as_deref(), Some("Inside"));
    assert_eq!(win.grid_cell(1, "site"), None);

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "site_pts_joined_by_place_zones");

    win.save().expect("save records join-spatial");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Intersects"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let matched = reopened.db_text(&format!(
        "SELECT site || ':' || zones_zone_name FROM \"{step_name}\""
    ));
    assert_eq!(matched, vec!["Inside:North"]);
}
