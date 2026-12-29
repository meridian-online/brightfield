//! A folder holding a data-file load and steps arc generated for operations
//! other than a filter or a sort: it opens as its chain, each step reading
//! the tables its header lists, and each step's grid previews by running the
//! model arc wrote.
//!
//! The steps are recorded through arc itself (the `brightfield-shell` binary
//! cargo built for this suite is the runner), so the reader is held to what
//! arc writes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::support::harness::{button, runner};
use brightfield_engine::{preview_first_page, FileReader, RecordBatch};
use brightfield_protocol::layout::Flow;
use brightfield_shell::data_file;
use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, PREVIEW_LABEL};
use brightfield_shell::design::Mode;
use brightfield_shell::generated::{
    generated_protocol_in, preview_chain, GeneratedProtocol, StepEffect,
};
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

/// The table the sample's load makes.
const ROOT: &str = "california_housing_sample";

/// A directory of this test's own, removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bf-generated-any-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

fn record(
    dir: &Path,
    name: &str,
    long_name: &str,
    on: &str,
    other: &[&str],
    args: &[(&str, &str)],
) {
    let request = StepRequest {
        long_name: long_name.to_string(),
        on: Some(on.to_string()),
        reads: other
            .iter()
            .map(|t| ("other".to_string(), (*t).to_string()))
            .collect(),
        args: pairs(args),
    };
    operation::record_step(&runner(), dir, name, &request)
        .unwrap_or_else(|e| panic!("arc records {name}: {e}"));
}

/// A copy of the housing sample saved once, so its load is written, and then
/// five steps recorded through arc:
///
/// - `h` hides `house_age` on the load's table;
/// - `r` renames `median_income` to `income` on `h`;
/// - `s` counts the load's rows by `house_age`;
/// - `j` joins the load's table to `s` on `house_age`;
/// - `a` appends `r`'s rows to `h`'s.
fn folder(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    let data = dir.path().join("california_housing_sample.csv");
    std::fs::write(&data, include_bytes!("data/california_housing_sample.csv"))
        .expect("the sample writes");
    let opened = data_file::open(&data.to_string_lossy()).expect("the sample opens");
    opened
        .protocol
        .save_to(dir.path())
        .expect("the Protocol saves");
    let d = dir.path();
    record(d, "h", "hide-column", ROOT, &[], &[("column", "house_age")]);
    record(
        d,
        "r",
        "rename-column",
        "h",
        &[],
        &[("column", "median_income"), ("to", "income")],
    );
    record(
        d,
        "s",
        "summarise-rows",
        ROOT,
        &[],
        &[("aggregates", "count(*) AS n"), ("group_by", "house_age")],
    );
    record(
        d,
        "j",
        "join-tables",
        ROOT,
        &["s"],
        &[("using", "house_age")],
    );
    record(d, "a", "append-rows", "h", &["r"], &[]);
    dir
}

fn manifest_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("arcform.yaml")).expect("the manifest reads")
}

fn read(dir: &Path) -> GeneratedProtocol {
    generated_protocol_in(&manifest_text(dir), dir)
        .expect("the folder's steps read")
        .expect("the folder is a load and generated steps")
}

fn model_path(dir: &Path, name: &str) -> PathBuf {
    let parsed =
        brightfield_protocol::parse_manifest_str(&manifest_text(dir)).expect("the manifest parses");
    let step = parsed
        .top_level_steps()
        .iter()
        .find(|s| s.name == name)
        .expect("the step is in the manifest");
    dir.join(step.sql.as_ref().expect("a sql step"))
}

fn columns(batches: &[RecordBatch]) -> Vec<String> {
    batches.first().map_or_else(Vec::new, |batch| {
        batch
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    })
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn a_folder_of_any_generated_steps_opens_as_its_chain() {
    let dir = folder("chain");
    let protocol = read(dir.path());
    assert_eq!(protocol.root_table, ROOT);
    let got: Vec<(&str, StepEffect, Vec<String>)> = protocol
        .steps
        .iter()
        .map(|s| (s.name.as_str(), s.effect.clone(), s.reads.clone()))
        .collect();
    let generated = |long: &str| StepEffect::Generated(long.to_string());
    assert_eq!(
        got,
        [
            ("h", generated("hide-column"), strings(&[ROOT])),
            ("r", generated("rename-column"), strings(&["h"])),
            ("s", generated("summarise-rows"), strings(&[ROOT])),
            ("j", generated("join-tables"), strings(&[ROOT, "s"])),
            ("a", generated("append-rows"), strings(&["h", "r"])),
        ]
    );
    assert_eq!(protocol.steps[3].on, ROOT);
    // The argument is the model as arc wrote it.
    let model = std::fs::read_to_string(model_path(dir.path(), "r")).expect("r's model");
    assert_eq!(protocol.steps[1].argument, model);
}

#[test]
fn each_generated_step_previews_through_what_it_reads() {
    let dir = folder("previews");
    let protocol = read(dir.path());
    let page = |step: &str| {
        let chain = preview_chain(&protocol, step).expect("the step is in the folder");
        let names: Vec<String> = chain.iter().map(|(name, _)| name.clone()).collect();
        let page = preview_first_page(&protocol.data, FileReader::Csv, ROOT, &chain, 10)
            .unwrap_or_else(|e| panic!("{step} previews: {e}"));
        (names, columns(&page))
    };
    // `a` reads `h` and `r`, and not `s` or `j`.
    let (names, _) = page("a");
    assert_eq!(names, ["h", "r", "a"]);

    let (names, renamed) = page("r");
    assert_eq!(names, ["h", "r"]);
    assert!(renamed.contains(&"income".to_string()), "{renamed:?}");
    assert!(
        !renamed.contains(&"median_income".to_string()),
        "{renamed:?}"
    );
    assert!(!renamed.contains(&"house_age".to_string()), "{renamed:?}");

    let (names, joined) = page("j");
    assert_eq!(names, ["s", "j"]);
    assert!(joined.contains(&"s_n".to_string()), "{joined:?}");
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_text(shape, out);
            }
        }
        _ => {}
    }
}

/// A headless window.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    texts: Vec<String>,
}

impl Window {
    fn over(boot: Boot) -> Self {
        use_own_preview_gate_on_this_thread();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner())),
            ctx: egui::Context::default(),
            texts: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        self.texts = texts;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Click the asset row labelled `node` to open its grid, and wait for
    /// the preview it shows.
    fn click_grid_under(&mut self, node: &str) {
        let rows = self.app.spine_rows().to_vec();
        let asset = rows
            .iter()
            .find(|row| row.role == SpineRole::Asset && row.label == node)
            .unwrap_or_else(|| panic!("the rail drew no asset row labelled {node:?}"));
        let centre = asset.rect.center();
        self.run(vec![egui::Event::PointerMoved(centre)]);
        self.run(vec![button(centre, true), button(centre, false)]);
        self.settle();
        let deadline = Instant::now() + Duration::from_secs(60);
        while self
            .app
            .chart_doc()
            .grid_preview()
            .is_some_and(|p| p.is_reading())
        {
            assert!(Instant::now() < deadline, "the preview never arrived");
            std::thread::sleep(Duration::from_millis(5));
            self.run(Vec::new());
        }
        self.settle();
    }
}

#[test]
fn the_window_lays_the_steps_out_not_run() {
    let dir = folder("window");
    let manifest = dir.path().join("arcform.yaml");
    let boot =
        Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("the folder opens");
    let mut win = Window::over(boot);

    let assets: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|row| row.role == SpineRole::Asset)
        .map(|row| row.label.clone())
        .collect();
    for step in ["h", "r", "s", "j", "a"] {
        assert!(assets.contains(&step.to_string()), "{step} in {assets:?}");
        assert!(
            !win.app.protocol_model().step_ran(step),
            "{step} has not run"
        );
    }
    assert!(!dir.path().join("build").exists(), "opening ran nothing");

    win.click_grid_under("r");
    assert!(
        win.texts.iter().any(|t| t.contains(PREVIEW_LABEL)),
        "the grid is labelled a preview: {:?}",
        win.texts
    );
    let page = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .expect("the grid holds a preview page");
    let names: Vec<&str> = page.columns.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"income"), "{names:?}");
    assert!(!names.contains(&"median_income"), "{names:?}");
}

#[test]
fn a_generated_model_edited_away_from_its_step_is_refused_naming_it() {
    let dir = folder("edited");
    let path = model_path(dir.path(), "r");
    let model = std::fs::read_to_string(&path).expect("r's model");
    let edited = model.replace(
        "CREATE OR REPLACE TABLE \"r\" AS",
        "CREATE OR REPLACE TABLE \"other\" AS",
    );
    assert_ne!(edited, model);
    std::fs::write(&path, edited).expect("the edit writes");
    let err = generated_protocol_in(&manifest_text(dir.path()), dir.path())
        .expect_err("r's model no longer makes r");
    assert!(err.contains("step \"r\""), "{err}");
    assert!(err.contains("does not make \"r\""), "{err}");
}

#[test]
fn a_table_whose_name_holds_a_comma_is_read_as_one_table() {
    let dir = folder("comma");
    let d = dir.path();
    record(
        d,
        "s, j",
        "hide-column",
        ROOT,
        &[],
        &[("column", "latitude")],
    );
    record(
        d,
        "c",
        "hide-column",
        "s, j",
        &[],
        &[("column", "longitude")],
    );
    let protocol = read(d);
    let c = protocol.steps.iter().find(|s| s.name == "c").expect("c");
    // The header reads `hide-column on s, j`, and steps `s` and `j` both exist.
    assert_eq!(c.reads, ["s, j"]);
    assert_eq!(c.on, "s, j");
    let chain = preview_chain(&protocol, "c").expect("c is in the folder");
    let names: Vec<&str> = chain.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["s, j", "c"]);
    let page =
        preview_first_page(&protocol.data, FileReader::Csv, ROOT, &chain, 10).expect("c previews");
    let got = columns(&page);
    assert!(!got.contains(&"latitude".to_string()), "{got:?}");
    assert!(!got.contains(&"longitude".to_string()), "{got:?}");
}

#[test]
fn a_step_that_reads_a_local_file_previews_and_one_that_reads_a_url_says_run_reads_it() {
    let dir = folder("read-file");
    let d = dir.path();
    std::fs::write(d.join("extra.csv"), "house_age,label\n33,old\n37,older\n")
        .expect("the second file writes");
    let read_file = |name: &str, path: &str| {
        let request = StepRequest {
            long_name: "read-file".to_string(),
            on: None,
            reads: Vec::new(),
            args: pairs(&[("path", path)]),
        };
        operation::record_step(&runner(), d, name, &request)
            .unwrap_or_else(|e| panic!("arc records {name}: {e}"));
    };
    read_file("extra", "extra.csv");
    record(
        d,
        "je",
        "join-tables",
        ROOT,
        &["extra"],
        &[("using", "house_age")],
    );
    read_file("remote", "https://example.com/x.csv");
    record(
        d,
        "jr",
        "join-tables",
        ROOT,
        &["remote"],
        &[("using", "house_age")],
    );

    let protocol = read(d);
    let extra = protocol
        .steps
        .iter()
        .find(|s| s.name == "extra")
        .expect("extra");
    assert_eq!(extra.effect, StepEffect::Generated("read-file".to_string()));
    assert!(extra.reads.is_empty());
    assert_eq!(extra.on, "");

    let preview = |step: &str| {
        let chain = preview_chain(&protocol, step).expect("the step is in the folder");
        preview_first_page(&protocol.data, FileReader::Csv, ROOT, &chain, 10)
    };
    // The file is read against the Protocol's folder, and a step that reads
    // its table previews through it.
    assert_eq!(
        columns(&preview("extra").expect("extra previews")),
        ["house_age", "label"]
    );
    let joined = columns(&preview("je").expect("je previews"));
    assert!(joined.contains(&"extra_label".to_string()), "{joined:?}");

    let why =
        "Brightfield previews a local CSV, Parquet, or JSON file; Run reads https://example.com/x.csv.";
    for step in ["remote", "jr"] {
        match preview(step) {
            Err(brightfield_engine::PreviewRefusal::Engine(said)) => assert_eq!(said, why),
            other => panic!("{step}: expected the sentence, got {other:?}"),
        }
    }
}

#[test]
fn a_second_file_changed_on_disk_is_read_again() {
    let dir = folder("second-file");
    let d = dir.path();
    let extra = d.join("extra.csv");
    std::fs::write(&extra, "house_age,label\n33,old\n").expect("the second file writes");
    let request = StepRequest {
        long_name: "read-file".to_string(),
        on: None,
        reads: Vec::new(),
        args: pairs(&[("path", "extra.csv")]),
    };
    operation::record_step(&runner(), d, "extra", &request).expect("arc records extra");

    let manifest = d.join("arcform.yaml");
    let boot =
        Boot::open(&manifest.to_string_lossy(), Flow::Vertical, None).expect("the folder opens");
    let mut win = Window::over(boot);
    let rows = |win: &Window| {
        win.app
            .chart_doc()
            .grid_preview()
            .and_then(|p| p.page())
            .map(|page| page.rows.len())
    };
    win.click_grid_under("extra");
    assert_eq!(rows(&win), Some(1));

    // The file gains a row while another step's grid is in front.
    win.click_grid_under("h");
    std::fs::write(&extra, "house_age,label\n33,old\n37,older\n").expect("the rewrite");
    win.click_grid_under("extra");
    assert_eq!(rows(&win), Some(2));
}

#[test]
fn patch_rows_generated_model_with_guards_parses_as_generated_step() {
    use brightfield_shell::generated::parse_any_generated;

    let model = "\
-- generated: patch-rows on orders, edits
-- operation: {\"arguments\":{\"action_column\":\"__arc_action\",\"columns\":[\"amount\"],\"keys\":[\"order_id\"]},\"on\":\"orders\",\"operation\":\"patch-rows\",\"reads\":{\"patch\":\"edits\"}}
BEGIN TRANSACTION;
SELECT CASE WHEN EXISTS (SELECT 1 FROM edits WHERE __arc_action IS NOT NULL AND __arc_action NOT IN ('update', 'replace', 'delete', 'insert')) THEN error('patch-rows: unknown action value') END;
SELECT CASE WHEN EXISTS (SELECT 1 FROM edits WHERE __arc_action IS DISTINCT FROM 'insert' GROUP BY order_id HAVING count(*) > 1) THEN error('patch-rows: duplicate keys in patch table') END;
CREATE OR REPLACE TABLE \"patched\" AS
SELECT __arc_base.* FROM orders AS __arc_base;
COMMIT;
";
    let step = parse_any_generated(
        "patched",
        "patch-rows",
        &["orders".to_string(), "edits".to_string()],
        model,
    )
    .expect("patch-rows model with guard queries parses");
    assert_eq!(step.effect, StepEffect::Generated("patch-rows".to_string()));
    assert_eq!(step.on, "orders");

    // Multi-line guard queries inside BEGIN TRANSACTION; are also tolerated.
    let multiline = model.replace(" THEN error(", "\n  THEN error(");
    let step_multi = parse_any_generated(
        "patched",
        "patch-rows",
        &["orders".to_string(), "edits".to_string()],
        &multiline,
    )
    .expect("multiline guard parses");
    assert_eq!(
        step_multi.effect,
        StepEffect::Generated("patch-rows".to_string())
    );

    // Tampering with the created table name is still refused.
    let tampered = model.replace(
        "CREATE OR REPLACE TABLE \"patched\" AS",
        "CREATE OR REPLACE TABLE \"other\" AS",
    );
    let err = parse_any_generated(
        "patched",
        "patch-rows",
        &["orders".to_string(), "edits".to_string()],
        &tampered,
    )
    .expect_err("tampered patch-rows model must be refused");
    assert!(err.contains("patched"), "{err}");
}

#[test]
fn merge_tables_generated_model_with_inline_create_parses_as_generated_step() {
    use brightfield_shell::generated::parse_any_generated;

    let model = "\
-- generated: merge-tables on orders, incoming
-- operation: {\"arguments\":{\"keys\":[\"order_id\"],\"mode\":\"upsert\"},\"on\":\"orders\",\"operation\":\"merge-tables\",\"reads\":{\"other\":\"incoming\"}}
BEGIN TRANSACTION;
SELECT CASE WHEN EXISTS (SELECT 1 FROM incoming WHERE order_id IS NOT NULL GROUP BY order_id HAVING count(*) > 1) THEN error('merge-tables: duplicate keys in other') END;
CREATE OR REPLACE TABLE \"merged\" AS SELECT * FROM orders;
MERGE INTO \"merged\" AS __arc_target
USING (SELECT * FROM incoming WHERE order_id IS NOT NULL) AS __arc_source
  ON __arc_target.order_id = __arc_source.order_id
WHEN MATCHED THEN UPDATE BY NAME
WHEN NOT MATCHED THEN INSERT BY NAME;
COMMIT;
";
    let step = parse_any_generated(
        "merged",
        "merge-tables",
        &["orders".to_string(), "incoming".to_string()],
        model,
    )
    .expect("merge-tables model with inline CREATE parses");
    assert_eq!(
        step.effect,
        StepEffect::Generated("merge-tables".to_string())
    );
    assert_eq!(step.on, "orders");
    assert_eq!(step.reads, ["orders", "incoming"]);
}

#[test]
fn earth_and_reverse_map_steps_reopen_and_preview() {
    use_own_preview_gate_on_this_thread();
    let dir = TempDir::new("map-earth-reopen");
    let data = dir.path().join("places.csv");
    std::fs::write(
        &data,
        "id,label,lon,lat\n1,Sydney,151.2093,-33.8688\n2,Melbourne,144.9631,-37.8136\n",
    )
    .expect("places writes");
    let opened = data_file::open(&data.to_string_lossy()).expect("places opens");
    opened
        .protocol
        .save_to(dir.path())
        .expect("the Protocol saves");

    let runner = runner();
    // Build a point column, then measure distance on earth (emits SET geometry_always_xy = true;)
    // and reverse-geocode against the same points table (emits SET geometry_always_xy = true; + guard).
    record(
        dir.path(),
        "pts",
        "make-geometry",
        "places",
        &[],
        &[
            ("x", "lon"),
            ("y", "lat"),
            ("crs", "EPSG:4326"),
            ("into", "geom"),
        ],
    );
    record(
        dir.path(),
        "pts_two",
        "make-geometry",
        "pts",
        &[],
        &[
            ("x", "lon"),
            ("y", "lat"),
            ("crs", "EPSG:4326"),
            ("into", "geom2"),
        ],
    );
    record(
        dir.path(),
        "earth_dist",
        "measure-geometry",
        "pts_two",
        &[],
        &[
            ("geometry", "geom"),
            ("measure", "distance"),
            ("surface", "earth"),
            ("other_geometry", "geom2"),
            ("into", "dist_m"),
        ],
    );
    let reverse_req = StepRequest {
        long_name: "geocode-address".to_string(),
        on: Some("pts".to_string()),
        reads: vec![("addresses".to_string(), "pts_two".to_string())],
        args: pairs(&[
            ("mode", "reverse"),
            ("geometry", "geom"),
            ("address_columns", "label"),
            ("address_geometry", "geom"),
            ("max_distance", "1000"),
        ]),
    };
    operation::record_step(&runner, dir.path(), "rev_geo", &reverse_req)
        .expect("arc records reverse geocode-address");

    // Folder reopens as a generated Protocol with both earth-axis steps recognised.
    let protocol = read(dir.path());
    assert!(
        protocol.steps.iter().any(|s| s.name == "earth_dist"),
        "{:?}",
        protocol.steps
    );
    assert!(
        protocol.steps.iter().any(|s| s.name == "rev_geo"),
        "{:?}",
        protocol.steps
    );

    // Both steps preview cleanly on a locked preview connection with spatial pre-loaded.
    if brightfield_engine::Extensions::linked() == brightfield_engine::Extensions::Installable {
        let conn = duckdb::Connection::open_in_memory().expect("open scratch duckdb");
        conn.execute_batch("INSTALL spatial;")
            .expect("install spatial extension");
    }
    let spatial = [brightfield_engine::PreviewExtensionRequest {
        name: "spatial".to_string(),
        pin_sha256: None,
    }];
    let vetted = brightfield_engine::VettedPolicy::default();
    let exts = brightfield_engine::PreviewExtensions {
        requests: &spatial,
        vetted: &vetted,
        mode: brightfield_engine::Extensions::linked(),
    };
    let stop = brightfield_engine::PreviewStop::default();
    let bounds = brightfield_engine::PreviewBounds::new(&stop);

    for step in ["earth_dist", "rev_geo"] {
        let chain =
            preview_chain(&protocol, step).unwrap_or_else(|| panic!("{step} has a preview chain"));
        let batches = brightfield_engine::preview_first_page_stoppable(
            &protocol.data,
            FileReader::Csv,
            &protocol.root_table,
            &chain,
            10,
            bounds,
            exts,
        )
        .unwrap_or_else(|e| panic!("{step} previews: {e}"));
        assert_eq!(
            batches.iter().map(RecordBatch::num_rows).sum::<usize>(),
            2,
            "{step} row count"
        );
    }

    // Tampering a model to carry an unrelated SET line is still refused on reopen.
    let earth_path = model_path(dir.path(), "earth_dist");
    let orig = std::fs::read_to_string(&earth_path).expect("earth_dist model reads");
    std::fs::write(
        &earth_path,
        orig.replace("SET geometry_always_xy = true;", "SET threads = 1;"),
    )
    .expect("tampered model writes");
    assert!(
        generated_protocol_in(&manifest_text(dir.path()), dir.path()).is_err(),
        "SET threads = 1 must be refused on reopen"
    );
}

#[test]
fn all_ten_map_operations_and_variants_reopen_and_preview_with_wkt_geometry_cells() {
    use_own_preview_gate_on_this_thread();
    let dir = TempDir::new("all-ten-map-ops");
    let data = dir.path().join("base.csv");
    std::fs::write(
        &data,
        "id,label,postcode,lon,lat,box_wkt,from_p,to_p,cost\n\
         1,10 George Street Sydney 2000,2000,151.2093,-33.8688,\"POLYGON ((0 0, 4 0, 4 4, 0 4, 0 0))\",A,B,1\n\
         2,20 Pitt Street Sydney 2000,2000,144.9631,-37.8136,\"POLYGON ((2 0, 6 0, 6 4, 2 4, 2 0))\",B,C,2\n",
    )
    .expect("base writes");
    let opened = data_file::open(&data.to_string_lossy()).expect("base opens");
    opened
        .protocol
        .save_to(dir.path())
        .expect("the Protocol saves");

    let runner = runner();
    let record_with =
        |name: &str, long: &str, on: &str, reads: &[(&str, &str)], args: &[(&str, &str)]| {
            let req = StepRequest {
                long_name: long.to_string(),
                on: Some(on.to_string()),
                reads: reads
                    .iter()
                    .map(|(r, t)| ((*r).to_string(), (*t).to_string()))
                    .collect(),
                args: pairs(args),
            };
            operation::record_step(&runner, dir.path(), name, &req)
                .unwrap_or_else(|e| panic!("arc records {name} ({long}): {e}"));
        };

    // 1. make-geometry (coordinates + WKT)
    record_with(
        "s_make_pt",
        "make-geometry",
        "base",
        &[],
        &[
            ("x", "lon"),
            ("y", "lat"),
            ("crs", "EPSG:4326"),
            ("into", "pt"),
        ],
    );
    record_with(
        "s_make_box",
        "make-geometry",
        "s_make_pt",
        &[],
        &[("format", "wkt"), ("column", "box_wkt"), ("into", "poly")],
    );
    // 2. measure-geometry (plane + earth)
    record_with(
        "s_measure_plane",
        "measure-geometry",
        "s_make_box",
        &[],
        &[("geometry", "poly")],
    );
    record_with(
        "s_measure_earth",
        "measure-geometry",
        "s_make_box",
        &[],
        &[
            ("geometry", "pt"),
            ("measure", "distance"),
            ("surface", "earth"),
            ("other_geometry", "pt"),
        ],
    );
    // 3. buffer-geometry
    record_with(
        "s_buffer",
        "buffer-geometry",
        "s_make_box",
        &[],
        &[("geometry", "poly"), ("distance", "1")],
    );
    // 4. transform-geometry
    record_with(
        "s_transform",
        "transform-geometry",
        "s_make_box",
        &[],
        &[("geometry", "poly"), ("change", "centroid")],
    );
    // 5. overlay-geometry
    record_with(
        "s_overlay",
        "overlay-geometry",
        "s_make_box",
        &[("other", "s_buffer")],
        &[("geometry", "poly")],
    );
    // 6. test-geometry-relation (plane + earth within_distance)
    record_with(
        "s_rel_plane",
        "test-geometry-relation",
        "s_make_box",
        &[],
        &[("geometry", "poly"), ("other_geometry", "poly")],
    );
    record_with(
        "s_rel_earth",
        "test-geometry-relation",
        "s_make_box",
        &[],
        &[
            ("geometry", "pt"),
            ("other_geometry", "pt"),
            ("relation", "within_distance"),
            ("distance", "100"),
            ("surface", "earth"),
        ],
    );
    // 7. geocode-address (forward + reverse)
    record_with(
        "s_geo_fwd",
        "geocode-address",
        "s_make_pt",
        &[("addresses", "s_make_box")],
        &[
            ("address", "label"),
            ("address_columns", "label"),
            ("address_geometry", "pt"),
        ],
    );
    record_with(
        "s_geo_rev",
        "geocode-address",
        "s_make_pt",
        &[("addresses", "s_make_box")],
        &[
            ("mode", "reverse"),
            ("geometry", "pt"),
            ("address_columns", "label"),
            ("address_geometry", "pt"),
            ("max_distance", "1000"),
        ],
    );
    // 8. grid-cell
    record_with(
        "s_grid",
        "grid-cell",
        "s_make_pt",
        &[],
        &[("geometry", "pt"), ("resolution", "7")],
    );
    // 9. route-network
    record_with(
        "s_route",
        "route-network",
        "base",
        &[],
        &[
            ("from_column", "from_p"),
            ("to_column", "to_p"),
            ("cost_column", "cost"),
            ("start", "'A'"),
            ("end", "'C'"),
        ],
    );
    // 10. join-spatial (plane + earth within_distance)
    record_with(
        "s_join_plane",
        "join-spatial",
        "s_make_box",
        &[("other", "s_buffer")],
        &[("geometry", "poly")],
    );
    record_with(
        "s_join_earth",
        "join-spatial",
        "s_make_pt",
        &[("other", "s_make_box")],
        &[
            ("geometry", "pt"),
            ("relation", "within_distance"),
            ("distance", "100"),
            ("surface", "earth"),
        ],
    );

    let protocol = read(dir.path());
    if brightfield_engine::Extensions::linked() == brightfield_engine::Extensions::Installable {
        let conn = duckdb::Connection::open_in_memory().expect("open scratch duckdb");
        conn.execute_batch(
            "INSTALL spatial; INSTALL h3 FROM community; INSTALL onager FROM community;",
        )
        .expect("install spatial, h3, and onager extensions");
    }
    let vetted = brightfield_engine::VettedPolicy {
        entries: vec![
            ("h3".into(), brightfield_engine::VettedSource::Community),
            ("onager".into(), brightfield_engine::VettedSource::Community),
        ],
        ..Default::default()
    };
    let stop = brightfield_engine::PreviewStop::default();
    let bounds = brightfield_engine::PreviewBounds::new(&stop);

    let steps = [
        ("s_make_pt", &["spatial"][..]),
        ("s_make_box", &["spatial"][..]),
        ("s_measure_plane", &["spatial"][..]),
        ("s_measure_earth", &["spatial"][..]),
        ("s_buffer", &["spatial"][..]),
        ("s_transform", &["spatial"][..]),
        ("s_overlay", &["spatial"][..]),
        ("s_rel_plane", &["spatial"][..]),
        ("s_rel_earth", &["spatial"][..]),
        ("s_geo_fwd", &["spatial"][..]),
        ("s_geo_rev", &["spatial"][..]),
        ("s_grid", &["h3", "spatial"][..]),
        ("s_route", &["onager"][..]),
        ("s_join_plane", &["spatial"][..]),
        ("s_join_earth", &["spatial"][..]),
    ];
    for (step, ext_names) in steps {
        let chain =
            preview_chain(&protocol, step).unwrap_or_else(|| panic!("{step} has a preview chain"));
        let reqs: Vec<brightfield_engine::PreviewExtensionRequest> = ext_names
            .iter()
            .map(|n| brightfield_engine::PreviewExtensionRequest {
                name: (*n).to_string(),
                pin_sha256: None,
            })
            .collect();
        let exts = brightfield_engine::PreviewExtensions {
            requests: &reqs,
            vetted: &vetted,
            mode: brightfield_engine::Extensions::linked(),
        };
        let batches = brightfield_engine::preview_first_page_stoppable(
            &protocol.data,
            FileReader::Csv,
            &protocol.root_table,
            &chain,
            10,
            bounds,
            exts,
        )
        .unwrap_or_else(|e| panic!("{step} previews: {e}"));
        assert!(
            batches.iter().map(RecordBatch::num_rows).sum::<usize>() > 0,
            "{step} returned no rows"
        );
        if step == "s_make_pt" {
            let page = brightfield_shell::data_grid::page_of(
                &batches,
                &brightfield_shell::data_grid::Shown::new(),
            );
            let pt_col = page
                .columns
                .iter()
                .position(|c| c.name == "pt")
                .expect("pt column");
            assert_eq!(page.rows[0][pt_col].full(), "POINT (151.2093 -33.8688)");
        }
    }
}
