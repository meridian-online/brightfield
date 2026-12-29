//! `grid-cell` in the managed edition: previews refuse calmly saying the
//! edition cannot load `h3`, and Enter keeps nothing. In the full edition,
//! previews succeed and Enter keeps the step.

use std::path::Path;

use brightfield_shell::data_file;
use brightfield_shell::edition::{self, Edition};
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
fn grid_cell_in_managed_edition_refuses_h3_and_keeps_nothing() {
    let managed = edition::current() == Edition::Managed;
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "name,lon,lat\nSydney,151.2093,-33.8688\n",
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

    if managed {
        let said = win
            .said()
            .expect("managed edition refuses h3 extension in grid-cell preview");
        assert!(
            said.contains("h3"),
            "refusal should name h3 extension, got {said:?}"
        );
        win.key(egui::Key::Enter);
        assert!(
            win.kept().is_empty(),
            "managed edition must keep nothing when h3 cannot load"
        );
    } else {
        assert!(!win.grid_faded(), "{:?}", win.said());
        win.key(egui::Key::Enter);
        assert_eq!(win.kept().len(), 1, "{:?}", win.said());
    }
}
