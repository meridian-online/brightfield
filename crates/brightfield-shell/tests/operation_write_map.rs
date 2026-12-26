//! `write-map` end-to-end: on a Protocol holding a `GEOMETRY` table, find
//! `write-map` from the palette, confirm the Destination modal, verify the
//! `GEOMETRY` column is selected, preview without writing `exports/`, keep,
//! save, reopen, run, read the GeoJSON back via DuckDB `ST_Read`, inspect the
//! post-Run output summary, then edit in place to GeoPackage (`.gpkg`) and
//! re-run.

use std::time::{Duration, Instant};

use brightfield_shell::protocol::{SinkOutputTarget, EDIT_STEP, REVEAL_IN_FINDER};
use brightfield_workbench::RunState;

use crate::support::operations::OpWindow;

const SITES_CSV: &str = "name,lon,lat\nHarbour,151.2093,-33.8688\nDocklands,144.9460,-37.8142\n";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn start_from_palette(win: &mut OpWindow, query: &str) {
    for _ in 0..600 {
        win.key(egui::Key::Space);
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.settle();
        win.type_text(query);
        win.key(egui::Key::Enter);
        win.settle();
        if win.app.open_overlay() == Some("destination") {
            return;
        }
        assert!(
            reading_description(win),
            "expected Destination modal or pending description, got overlay={:?} said={:?}",
            win.app.open_overlay(),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for {query}");
}

fn open_edit_step(win: &mut OpWindow) {
    for _ in 0..600 {
        win.click_text(EDIT_STEP);
        win.settle();
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never arrived for Edit step");
}

fn show_inspector(win: &mut OpWindow) {
    if !win.texts.iter().any(|t| t == "Columns") && !win.texts.iter().any(|t| t == "STEP") {
        win.app.open_queue().ask_verb("toggle-inspector-rail");
        win.settle();
    }
    if win.texts.iter().any(|t| t == "Columns") && win.texts.iter().any(|t| t == "Inspector") {
        win.click_text("Inspector");
        win.settle();
    }
}

fn cmd_s_close_form(win: &mut OpWindow) {
    win.key_with(egui::Key::S, egui::Modifiers::COMMAND);
    let started = Instant::now();
    while win.making().is_some() {
        assert!(
            started.elapsed().as_secs() < 30,
            "Cmd+S never closed form: {:?}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(10));
        win.settle();
    }
    win.settle();
}

fn read_map_names(path: &std::path::Path) -> Vec<String> {
    let conn = duckdb::Connection::open_in_memory().expect("in-memory DuckDB");
    conn.execute_batch("INSTALL spatial; LOAD spatial;")
        .expect("spatial loads");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT name FROM ST_Read('{}') ORDER BY name",
            path.display().to_string().replace('\'', "''")
        ))
        .expect("prepare ST_Read");
    stmt.query_map([], |row| row.get::<_, String>(0))
        .expect("query ST_Read")
        .map(|r| r.expect("row"))
        .collect()
}

#[test]
fn write_map_palette_preview_keep_save_run_and_edit_formats() {
    // Prepare a data-file Protocol with a SQL step that builds a GEOMETRY column
    // via `ST_Point(lon, lat)`, run it once so `sites_geo` is materialised, then
    // export `sites_geo` through `write-map`.
    let mut win = OpWindow::on_inline_csv_prepared("sites.csv", SITES_CSV, |dir| {
        let data = dir.join("sites.csv");
        let opened =
            brightfield_shell::data_file::open(&data.to_string_lossy()).expect("sites.csv opens");
        opened.protocol.save_to(dir).expect("Protocol saves");
        let manifest = dir.join("arcform.yaml");
        let mut text = std::fs::read_to_string(&manifest).expect("manifest reads");
        text.push_str(
            "  - name: sites_geo\n    sql: models/sites_geo.sql\n    extensions:\n      - spatial\n",
        );
        std::fs::write(&manifest, text).expect("manifest writes");
        std::fs::write(
            dir.join("models/sites_geo.sql"),
            "CREATE OR REPLACE TABLE \"sites_geo\" AS\n\
             SELECT name, ST_Point(lon, lat) AS geom FROM sites;\n",
        )
        .expect("sites_geo.sql writes");
    });

    win.run_to_end();
    win.show_grid_of("sites_geo");
    win.focus_grid();
    win.app.chart_doc_mut().grid_cursor =
        Some(brightfield_shell::data_grid::GridCursor { row: 0, col: 0 });
    win.settle();

    start_from_palette(&mut win, "write-map");
    // Confirm default `exports/sites_geo.geojson` into the Operation form.
    win.key(egui::Key::Enter);
    win.settle();
    win.settle_reads();
    let draft = win.making().expect("write-map form opens");
    assert_eq!(draft.long_name, "write-map");
    assert_eq!(draft.value("path"), Some("exports/sites_geo.geojson"));
    assert_eq!(draft.value("geometry"), Some("geom"));
    assert!(
        !win.dir().join("exports").exists(),
        "preview must not create exports/"
    );
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Keep and Save.
    win.key(egui::Key::Enter);
    win.settle();
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, "sites_geo_map");
    assert!(!win.dir().join("exports").exists());

    win.save().expect("save records write-map");
    assert!(win.manifest_steps().iter().any(|s| s == "sites_geo_map"));
    let model = win.model_of("sites_geo_map");
    assert!(model.contains("SET geometry_always_xy = true;"), "{model}");
    assert!(model.contains("DRIVER 'GeoJSON'"), "{model}");
    assert!(!win.dir().join("exports").exists());

    // Reopen (verifying `SET geometry_always_xy = true;` parses as a sink),
    // Run, and read the GeoJSON back via DuckDB `ST_Read`.
    let mut reopened = win.reopen();
    reopened.run_to_end();
    let geojson_path = reopened.dir().join("exports/sites_geo.geojson");
    assert!(
        geojson_path.is_file(),
        "Run must create exports/sites_geo.geojson: {}",
        reopened.banners()
    );
    assert_eq!(
        read_map_names(&geojson_path),
        vec!["Docklands".to_string(), "Harbour".to_string()]
    );

    reopened.show_grid_of("sites_geo_map");
    show_inspector(&mut reopened);
    let expected_bytes = std::fs::metadata(&geojson_path).expect("metadata").len();
    let summary = reopened
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/sites_geo.geojson".to_string(),
            full_path: geojson_path.clone(),
            bytes: Some(expected_bytes),
        }
    );
    assert!(reopened.texts.iter().any(|t| t == REVEAL_IN_FINDER));

    // Edit step in place: verify target derived table columns and GEOMETRY facts
    // are populated even when opened from the sink step's Inspector, then switch
    // to FileGDB (verifying `geometry_type` seeding and save-panel Browse…),
    // then switch to GeoPackage (`.gpkg`), save, check StaleOwnEdit, and run.
    open_edit_step(&mut reopened);
    {
        let making = reopened.app.making().expect("edit making");
        assert_eq!(
            making.with.columns,
            vec!["name".to_string(), "geom".to_string()],
            "Edit step on derived GEOMETRY table must populate columns"
        );
        assert!(
            making
                .with
                .facts
                .iter()
                .any(|f| f.column == "geom"
                    && f.storage.to_ascii_uppercase().starts_with("GEOMETRY")),
            "Edit step must populate GEOMETRY facts: {:?}",
            making.with.facts
        );
    }
    reopened.click_text("FileGDB (.gdb)");
    reopened.settle();
    {
        let draft = reopened.making().expect("edit draft");
        assert_eq!(draft.value("path"), Some("exports/sites_geo.gdb"));
        assert_eq!(draft.value("geometry_type"), Some("POINT"));
    }
    // Browse… on a `.gdb` destination proposes `sites_geo.gdb` as a save path
    // rather than picking a bare directory that drops the `.gdb` suffix.
    reopened.click_text(brightfield_shell::destination_picker::BROWSE);
    reopened.settle();
    assert_eq!(reopened.app.open_overlay(), Some("destination"));
    let dir = reopened.dir().to_path_buf();
    {
        let modal = reopened
            .app
            .destination_modal_mut()
            .expect("destination modal");
        assert_eq!(modal.proposed_name(), "sites_geo.gdb");
        assert_eq!(
            modal.destination(Some(&dir)).map(|chosen| chosen.path),
            Ok("exports/sites_geo.gdb".to_string())
        );
    }
    reopened.click_text(brightfield_shell::destination_picker::CONTINUE);
    reopened.settle();
    assert_eq!(reopened.app.open_overlay(), None);
    assert_eq!(
        reopened.making().expect("edit draft").value("path"),
        Some("exports/sites_geo.gdb")
    );
    reopened.click_text("GeoPackage");
    reopened.settle();
    assert_eq!(
        reopened.making().expect("edit draft").value("path"),
        Some("exports/sites_geo.gpkg")
    );
    cmd_s_close_form(&mut reopened);
    assert!(reopened.model_of("sites_geo_map").contains("DRIVER 'GPKG'"));
    reopened.show_grid_of("sites_geo_map");
    show_inspector(&mut reopened);
    assert_eq!(
        reopened
            .app
            .protocol_model()
            .step_run_state("sites_geo_map"),
        RunState::StaleOwnEdit
    );

    reopened.run_to_end();
    let gpkg_path = reopened.dir().join("exports/sites_geo.gpkg");
    assert!(
        gpkg_path.is_file(),
        "Run must create exports/sites_geo.gpkg: {}",
        reopened.banners()
    );
    assert_eq!(
        read_map_names(&gpkg_path),
        vec!["Docklands".to_string(), "Harbour".to_string()]
    );
}
