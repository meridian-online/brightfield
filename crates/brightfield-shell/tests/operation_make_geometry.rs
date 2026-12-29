//! `make-geometry` in the window: build shapes from coordinate columns and
//! WKT text via the palette, keep on Enter, Save, reopen, and run.

use crate::support::operations::OpWindow;

const FILE: &str = "coords.csv";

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

#[test]
fn make_geometry_from_coordinates_and_wkt_previews_keeps_saves_and_runs() {
    let mut win = OpWindow::on_inline_csv_prepared(
        FILE,
        "name,longitude,latitude,wkt\nSydney,151.2093,-33.8688,\"POINT (1 2)\"\nMelbourne,144.9631,-37.8136,\"POINT (3 4)\"\n",
        |_| {},
    )
    .with_height(1200.0);
    win.cursor_on("longitude");

    until_making(&mut win, |w| w.palette("make-geometry"));
    win.settle_reads();
    let draft = win.making().expect("make-geometry draft");
    assert_eq!(draft.value("x"), Some("longitude"));
    assert_eq!(draft.value("y"), Some("latitude"));
    assert_eq!(draft.value("crs"), Some("EPSG:4326"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "geometry"),
        "{:?}",
        win.grid_columns()
    );
    assert_eq!(
        win.grid_cell(0, "geometry").as_deref(),
        Some("POINT (151.2093 -33.8688)")
    );

    // Switch to WKT: clears `x` and `y`.
    click_in_inspector(&mut win, "WKT", 0);
    assert_eq!(win.making().unwrap().value("x"), Some(""));
    assert_eq!(win.making().unwrap().value("y"), Some(""));
    // Pick the `wkt` column in the inspector's column picker.
    click_in_inspector(&mut win, "wkt", 0);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_cell(0, "geometry").as_deref(), Some("POINT (1 2)"));

    // Switch back to coordinates: clears `column`.
    click_in_inspector(&mut win, "Coordinates", 0);
    assert_eq!(win.making().unwrap().value("column"), Some(""));
    // Pick `longitude` in the first column picker (`x`) and `latitude` in the second (`y`).
    click_in_inspector(&mut win, "longitude", 0);
    click_in_inspector(&mut win, "latitude", 1);
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(
        win.grid_cell(0, "geometry").as_deref(),
        Some("POINT (151.2093 -33.8688)")
    );

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    let step_name = kept[0].name.clone();
    assert_eq!(step_name, "coords_shapes");

    // A kept, unrun make-geometry step previews its shape cells as WKT while
    // keeping `GEOMETRY` storage and neutral cell ink (not `VARCHAR` text ink).
    win.wait_for_preview();
    let page = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .expect("kept unrun make-geometry step previews on the grid");
    let geom_idx = page
        .columns
        .iter()
        .position(|c| c.name == "geometry")
        .expect("geometry column in preview");
    assert_eq!(
        page.columns[geom_idx].storage.as_deref(),
        Some("GEOMETRY"),
        "previewed unrun shape column must report GEOMETRY storage"
    );
    assert_eq!(
        page.rows[0][geom_idx].full(),
        "POINT (151.2093 -33.8688)",
        "previewed unrun shape cell must render as WKT"
    );
    assert_eq!(
        page.rows[0][geom_idx].ink,
        brightfield_shell::data_grid::CellInk::Primary,
        "shape cells must keep neutral Primary ink rather than Text ink"
    );

    win.save().expect("save records make-geometry");
    assert!(win.manifest_steps().iter().any(|s| s == &step_name));
    assert!(win.model_of(&step_name).contains("ST_Point"));

    let mut reopened = win.reopen();
    reopened.run_to_end();
    let pts = reopened.db_text(&format!(
        "LOAD spatial; SELECT ST_AsText(geometry) FROM \"{step_name}\" ORDER BY name"
    ));
    assert_eq!(
        pts,
        vec!["POINT (144.9631 -37.8136)", "POINT (151.2093 -33.8688)"]
    );
}
