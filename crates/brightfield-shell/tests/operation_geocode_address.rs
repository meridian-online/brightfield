//! `geocode-address` in the window: opens through the spine's pick with
//! `address_columns` and `address_geometry` left unset until chosen, then
//! previews a forward match on a written address and a postcode fallback,
//! keeps on Enter, saves, reopens, and runs.

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};

use crate::support::operations::{runner, OpWindow};

const FILE: &str = "requests.csv";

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

fn prepare_known_addresses(dir: &Path) {
    let opened = data_file::open(&dir.join(FILE).to_string_lossy()).expect("requests opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    operation::record_sql(
        &runner(),
        dir,
        "SELECT '10 George Street Sydney 2000' AS street, '2000' AS postcode, 151.2093 AS lon, -33.8688 AS lat",
        "known_raw",
    )
    .expect("known_raw records");
    let known = StepRequest {
        long_name: "make-geometry".to_string(),
        on: Some("known_raw".to_string()),
        reads: Vec::new(),
        args: vec![
            ("x".into(), "lon".into()),
            ("y".into(), "lat".into()),
            ("crs".into(), "EPSG:4326".into()),
            ("into".into(), "geom".into()),
        ],
    };
    operation::record_step(&runner(), dir, "known", &known).expect("known records");
}

#[test]
fn geocode_address_waits_for_reference_columns_then_matches_address_and_postcode() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "id,raw_address\n1,10 George St Sydney 2000\n2,99 Mystery Rd 2000\n",
        prepare_known_addresses,
    )
    .with_height(1800.0);
    win.run_to_end();
    win.cursor_on("raw_address");

    until_picking(&mut win, |w| w.palette("geocode-address"));
    pick_table(&mut win, "known");

    // Before `address_columns` and `address_geometry` are picked, the status
    // band reports the missing reference columns and Enter does not keep a step.
    let draft = win.making().expect("geocode-address draft");
    assert_eq!(draft.value("address"), Some("raw_address"));
    assert_eq!(draft.value("address_columns"), None);
    assert_eq!(draft.value("address_geometry"), None);
    let said = win
        .said()
        .expect("missing reference columns should be reported");
    assert!(
        said.contains("address_columns") || said.contains("address_geometry"),
        "expected arc refusal naming missing column, got {said:?}"
    );
    win.key(egui::Key::Enter);
    assert!(
        win.kept().is_empty(),
        "cannot keep without reference columns"
    );

    // Pick `street` in REFERENCE ADDRESS COLUMNS (1st occurrence in inspector),
    // `geom` in REFERENCE POINT COLUMN (2nd occurrence of `geom` in inspector),
    // and `postcode` in REFERENCE POSTCODE COLUMN (3rd occurrence of `postcode`).
    click_in_inspector(&mut win, "street", 0);
    click_in_inspector(&mut win, "geom", 1);
    click_in_inspector(&mut win, "postcode", 2);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "matched_on").as_deref(), Some("address"));
    assert_eq!(win.grid_cell(1, "matched_on").as_deref(), Some("postcode"));
    assert_eq!(
        win.grid_cell(0, "geometry").as_deref(),
        Some("POINT (151.2093 -33.8688)")
    );

    // Switch to reverse: clears forward-only fields, then switch back to forward.
    click_in_inspector(&mut win, "Point to address", 0);
    assert_eq!(win.making().unwrap().value("address"), Some(""));
    assert_eq!(win.making().unwrap().value("postcode_column"), Some(""));
    click_in_inspector(&mut win, "Address to point", 0);
    click_in_inspector(&mut win, "raw_address", 0);
    click_in_inspector(&mut win, "postcode", 2);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "requests_geocoded");

    win.save().expect("save records geocode-address");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("matched_on"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let results = reopened.db_text(&format!(
        "SELECT id::VARCHAR || ':' || matched_on FROM \"{step_name}\" ORDER BY id"
    ));
    assert_eq!(results, vec!["1:address", "2:postcode"]);
}
