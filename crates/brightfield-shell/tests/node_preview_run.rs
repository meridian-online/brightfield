//! **A node no run has reached runs on its own as a preview.** Grid over a
//! table the Protocol's last run did not make runs the Protocol, marks that
//! run as a preview, and shows the node's rows when it lands. A source the
//! run would fetch over the network is read as a sample instead: its first
//! thousand rows, in a scratch copy of the folder, with the pane saying so and
//! offering the whole run.
//!
//! The fetched sources are served by the loopback stub in
//! `support/http_stub.rs`, so nothing here leaves the machine.

use crate::support::http_stub;
use crate::support::scenes;

use std::path::{Path, PathBuf};
use std::time::Instant;

use brightfield_shell::node_preview::{NOT_SAMPLEABLE, RUNNING_PREVIEW, RUN_IN_FULL, SAMPLE_NOTE};
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::Boot;
use http_stub::Stub;

/// The table the file opens as, as the graph spells it.
const OPENED: &str = "asset.prices.prices";

/// The load step every fixture starts with, making the table the file opens
/// as from the file beside the manifest.
const LOAD: &str = "  - name: load\n    \
                    sql: models/load.sql\n    \
                    depends_on:\n      \
                    - './prices.csv'\n    \
                    produces:\n      \
                    - prices\n";

const LOAD_SQL: (&str, &str) = (
    "models/load.sql",
    "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
);

/// A Protocol of the load and a second table, `price_bands`, that no run has
/// made: the folder holds no database.
fn bands_manifest() -> (String, Vec<(&'static str, &'static str)>) {
    (
        format!(
            "name: prices\nengine: duckdb\ndb: local.duckdb\nsteps:\n{LOAD}  \
             - name: bands\n    \
             sql: models/bands.sql\n    \
             produces:\n      \
             - price_bands\n"
        ),
        vec![
            LOAD_SQL,
            (
                "models/bands.sql",
                "CREATE OR REPLACE TABLE price_bands AS SELECT * FROM \
                 (VALUES ('low', 7001), ('mid', 7002), ('high', 7003)) t(band, total);\n",
            ),
        ],
    )
}

/// A Protocol that fetches `url` to `raw/<file>` and makes `sales` from it,
/// after the load: a Run writes a manifest whose first step loads the file.
fn fetching_manifest(url: &str, file: &str) -> (String, Vec<(&'static str, String)>) {
    (
        format!(
            "name: prices\nengine: duckdb\ndb: local.duckdb\nsteps:\n{LOAD}  \
             - name: fetch_sales\n    \
             op: http_fetch@1\n    \
             with:\n      \
             url: {url}\n      \
             out: raw/{file}\n  \
             - name: sales\n    \
             sql: models/sales.sql\n    \
             depends_on:\n      \
             - './raw/{file}'\n    \
             produces:\n      \
             - sales\n"
        ),
        vec![
            (LOAD_SQL.0, LOAD_SQL.1.to_string()),
            (
                "models/sales.sql",
                format!(
                    "CREATE OR REPLACE TABLE sales AS SELECT * FROM read_csv('./raw/{file}');\n"
                ),
            ),
        ],
    )
}

/// A folder holding the data file, `manifest` and its `models`, and no run.
fn folder(stem: &str, manifest: &str, models: &[(&str, &str)]) -> PathBuf {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("preview-{stem}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("a folder");
    std::fs::write(dir.join("prices.csv"), "price,beds\n10,1\n20,2\n30,3\n").expect("the table");
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("the manifest");
    for (rel, text) in models {
        std::fs::write(dir.join(rel), text).expect("a model");
    }
    dir
}

/// A window over `dir`'s data file whose Protocol is `manifest` with its
/// `models`, the manifest the folder holds.
fn open(dir: &Path, manifest: &str, models: &[(&str, &str)]) -> scenes::Window {
    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, models)
        .unwrap_or_else(|e| panic!("the manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    assert_eq!(table, OPENED);
    inputs.hold_table(table);
    inputs.add_chart_files(&brightfield_shell::chart_files::chart_files_in(
        dir,
        Some("prices"),
    ));
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    let mut win = scenes::Window::open(boot);
    win.expand_spine();
    win
}

fn open_bands(stem: &str) -> (PathBuf, scenes::Window) {
    let (manifest, models) = bands_manifest();
    let dir = folder(stem, &manifest, &models);
    let win = open(&dir, &manifest, &models);
    (dir, win)
}

fn open_fetching(stem: &str, url: &str, file: &str) -> (PathBuf, scenes::Window) {
    let (manifest, models) = fetching_manifest(url, file);
    let models: Vec<(&str, &str)> = models.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let dir = folder(stem, &manifest, &models);
    let win = open(&dir, &manifest, &models);
    (dir, win)
}

/// A dashboard of `sales`, saved in `dir`'s folder of dashboards, so the
/// graph has a chart over it.
fn chart_sales(dir: &Path) {
    std::fs::create_dir_all(dir.join("dashboards")).expect("a folder");
    std::fs::write(
        dir.join("dashboards/sales.yaml"),
        "plot:\n  - mark: rectY\n    data: { from: sales }\n    x: amount\n",
    )
    .expect("the dashboard");
}

/// Click the spine's row for the dashboard file named `name`: the row the
/// model lists as a dashboard of that label, found among the drawn rows of
/// that label by its place among them.
fn click_chart_of(win: &mut scenes::Window, name: &str) {
    let spine = win.app.protocol_model().spine();
    let named: Vec<_> = spine.iter().filter(|row| row.label == name).collect();
    let nth = named
        .iter()
        .position(|row| row.kind == "dashboard")
        .unwrap_or_else(|| panic!("the spine lists no dashboard labelled {name:?}"));
    let rect = win
        .app
        .spine_rows()
        .iter()
        .filter(|row| row.label == name)
        .nth(nth)
        .map(|row| row.rect)
        .unwrap_or_else(|| panic!("the rail drew no row for the dashboard {name:?}"));
    win.click(rect.center());
}

/// Click the asset row labelled `node` to open its grid.
fn click_grid_under(win: &mut scenes::Window, node: &str) {
    let rows = win.app.spine_rows().to_vec();
    let asset = rows
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == node)
        .unwrap_or_else(|| panic!("the rail drew no asset row labelled {node:?}"));
    win.click(asset.rect.center());
}

fn drawn(win: &scenes::Window) -> Vec<String> {
    win.drawn.iter().map(|(_, text)| text.clone()).collect()
}

fn draws(win: &scenes::Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, t)| t.contains(text))
}

/// How long a test waits for a run to land before calling it hung. A run is a
/// child process of arc, so on a machine busy with other builds it takes far
/// longer than a fetch from the stub does.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(180);

/// Draw frames until `done` holds, failing after [`PATIENCE`].
fn until(win: &mut scenes::Window, what: &str, done: impl Fn(&scenes::Window) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(win) {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen inside {PATIENCE:?}: drew {:?}; said {}",
            drawn(win),
            win.said()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.settle();
    }
}

fn running(label: &str) -> String {
    RUNNING_PREVIEW.replace("{label}", label)
}

/// The run records under `dir`.
fn records(dir: &Path) -> Vec<PathBuf> {
    brightfield_shell::run::record_paths_newest_first(dir)
}

/// Five thousand rows of CSV, `id` numbering them from 0.
fn five_thousand_rows() -> Vec<u8> {
    let mut csv = String::from("id,amount\n");
    for i in 0..5_000 {
        csv.push_str(&format!("{i},{}\n", i * 3));
    }
    csv.into_bytes()
}

fn row_count(parquet: &Path) -> i64 {
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory DuckDB");
    conn.query_row(
        &format!("SELECT count(*) FROM read_parquet('{}')", parquet.display()),
        [],
        |row| row.get(0),
    )
    .expect("the snapshot reads")
}

#[test]
fn a_node_no_run_reached_starts_a_preview_run_and_then_shows_its_rows() {
    let (dir, mut win) = open_bands("plain");
    assert!(records(&dir).is_empty(), "the fixture has a run already");
    click_grid_under(&mut win, "price_bands");
    until(&mut win, "the preview's rows", |win| draws(win, "7001"));
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some("asset.prices.price_bands"),
        "the window did not move to the previewed node"
    );
    let ran = records(&dir);
    assert_eq!(ran.len(), 1, "one preview run, recorded: {ran:?}");
    let id = ran[0].file_stem().unwrap().to_string_lossy().into_owned();
    assert!(
        brightfield_shell::run::preview_ids(&dir).contains(&id),
        "the run is not listed in {}",
        brightfield_shell::run::PREVIEWS_FILE
    );
    assert_eq!(win.app.protocol_model().last_run_label(), "last preview");
    assert!(
        !draws(&win, SAMPLE_NOTE.split('{').next().unwrap()),
        "a whole run's rows are called a sample"
    );
    // Landed once, it does not run again.
    win.settle();
    win.settle();
    assert_eq!(records(&dir).len(), 1, "the preview ran again");
}

#[test]
fn the_pane_says_what_it_is_waiting_for_while_the_preview_runs() {
    let stub = Stub::held(five_thousand_rows());
    let (_dir, mut win) = open_fetching("waiting", &stub.url_of("sales.csv"), "sales.csv");
    click_grid_under(&mut win, "sales");
    assert!(
        draws(&win, &running("sales")),
        "the pane does not say a preview runs: {:?}",
        drawn(&win)
    );
    assert!(
        !draws(&win, "No rows for sales"),
        "the pane still says the node has no rows while its preview runs"
    );
    win.settle();
    assert!(draws(&win, &running("sales")), "the waiting pane went away");
    stub.release();
    until(&mut win, "the sample's rows", |win| {
        !draws(win, &running("sales"))
    });
}

#[test]
fn a_fetch_upstream_reads_only_its_first_thousand_rows_and_says_so() {
    let stub = Stub::declaring_length(five_thousand_rows());
    let (dir, mut win) = open_fetching("sample", &stub.url_of("sales.csv"), "sales.csv");
    click_grid_under(&mut win, "sales");
    let note = SAMPLE_NOTE.replace("{source}", "sales.csv");
    until(&mut win, "the sample note", |win| draws(win, &note));
    assert_eq!(
        win.app.protocol_model().table().map(String::as_str),
        Some("asset.prices.sales"),
        "the window did not move to the sampled node: {}",
        win.said()
    );
    assert!(draws(&win, RUN_IN_FULL), "the sample offers no full run");
    // Where a move copies a node's rows to: the window's own folder of them.
    let snapshot = dir.join(".grid").join("sales.parquet");
    assert_eq!(
        row_count(&snapshot),
        1_000,
        "the grid holds other than 1,000 rows"
    );
    assert!(
        !dir.join("raw").exists(),
        "the sample wrote the fetched file into the Protocol's folder"
    );
    assert!(
        records(&dir).is_empty(),
        "the sample left a run record in the Protocol's folder: {:?}",
        records(&dir)
    );
    assert!(
        !dir.join("local.duckdb").exists(),
        "the sample wrote the Protocol's database"
    );
}

#[test]
fn run_in_full_starts_the_analysts_run() {
    let stub = Stub::declaring_length(five_thousand_rows());
    let (_dir, mut win) = open_fetching("full", &stub.url_of("sales.csv"), "sales.csv");
    click_grid_under(&mut win, "sales");
    let note = SAMPLE_NOTE.replace("{source}", "sales.csv");
    until(&mut win, "the sample note", |win| draws(win, &note));
    assert!(
        !win.app.run_outstanding(),
        "a run started before it was asked for"
    );
    let button = win
        .drawn
        .iter()
        .find(|(_, t)| t.contains(RUN_IN_FULL))
        .map(|(rect, _)| rect.center())
        .expect("the sample band draws Run in full");
    win.click(button);
    assert!(
        win.app.run_outstanding(),
        "Run in full did not start the Protocol's run: {}",
        win.said()
    );
    until(&mut win, "the full run's landing", |win| {
        !win.app.run_outstanding()
    });
    win.settle();
    assert!(
        !draws(&win, &note),
        "the sample band stayed after the full run landed: {}",
        win.said()
    );
}

#[test]
fn a_zip_source_offers_a_full_run_and_fetches_nothing() {
    let stub = Stub::declaring_length(b"not a zip archive".repeat(200));
    let (dir, mut win) = open_fetching("zip", &stub.url_of("sales.zip"), "sales.csv");
    click_grid_under(&mut win, "sales");
    win.settle();
    let sentence = NOT_SAMPLEABLE.replace("{source}", "sales.zip");
    assert!(
        draws(&win, &sentence),
        "the pane does not say the source cannot be sampled: {:?}",
        drawn(&win)
    );
    assert!(draws(&win, RUN_IN_FULL), "the pane offers no full run");
    assert!(
        !draws(&win, &running("sales")),
        "the pane says a preview runs"
    );
    win.settle();
    win.settle();
    assert_eq!(stub.hits(), 0, "the zip was fetched");
    assert!(!win.app.run_outstanding(), "a run started unasked");
    assert!(records(&dir).is_empty(), "a run was recorded");
}

#[test]
fn a_refused_url_says_why_and_still_offers_run_in_full() {
    let url = format!("http://{}/sales.csv", Stub::nothing_listening());
    let (dir, mut win) = open_fetching("refused", &url, "sales.csv");
    click_grid_under(&mut win, "sales");
    until(&mut win, "the sample's failure", |win| {
        !draws(win, &running("sales"))
    });
    assert!(
        draws(&win, "sales.csv could not be sampled"),
        "the pane does not say why the sample failed: {:?}",
        drawn(&win)
    );
    assert!(
        draws(&win, RUN_IN_FULL),
        "the failed sample offers no full run"
    );
    // Latched: no spinner comes back, and no second attempt starts.
    for _ in 0..10 {
        win.settle();
        assert!(
            !draws(&win, &running("sales")),
            "the failed sample started again"
        );
        assert!(!win.app.node_preview_running(), "a second sample started");
    }
    assert!(
        !dir.join("raw").exists(),
        "a fetched file reached the folder"
    );
    assert!(records(&dir).is_empty(), "a run was recorded in the folder");
}

#[test]
fn a_protocol_naming_no_database_is_previewed_the_same_way() {
    let (manifest, models) = bands_manifest();
    let manifest = manifest.replace("db: local.duckdb\n", "");
    let dir = folder("nodb", &manifest, &models);
    let mut win = open(&dir, &manifest, &models);
    click_grid_under(&mut win, "price_bands");
    until(&mut win, "the preview's rows", |win| draws(win, "7001"));
    assert_eq!(win.app.protocol_model().last_run_label(), "last preview");
}

/// The step `export` with the model arc would generate for it, writing
/// `prices` to `to`.
const EXPORT: &str = "  - name: export\n    sql: models/export.sql\n";

fn export_model(to: &str) -> String {
    format!("-- generated: write-delimited on prices\nCOPY prices TO '{to}' (HEADER);\n")
}

#[test]
fn a_protocol_with_an_export_previews_its_other_tables_without_writing_it() {
    let (manifest, mut models) = bands_manifest();
    let manifest = format!("{manifest}{EXPORT}");
    // Outside the folder, where a run in a copy would write it too.
    let out = scenes::scratch().join(format!("export-{}.csv", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let export = export_model(&out.to_string_lossy());
    models.push(("models/export.sql", &export));
    let dir = folder("export", &manifest, &models);
    let mut win = open(&dir, &manifest, &models);
    click_grid_under(&mut win, "price_bands");
    until(&mut win, "the preview's rows", |win| draws(win, "7001"));
    assert!(!out.exists(), "a preview wrote the export");
    assert!(
        records(&dir).is_empty(),
        "the copy's run was recorded in the folder"
    );
}

#[test]
fn a_preview_that_needs_an_export_outside_the_folder_is_refused() {
    use brightfield_shell::node_preview::{sample_run, Upstream};
    let (manifest, models) = bands_manifest();
    let manifest = format!("{manifest}{EXPORT}");
    for to in [
        "../out.csv",
        "/nowhere/out.csv",
        "~/nowhere/out.csv",
        "file:/nowhere/out.csv",
        "s3://bucket/out.csv",
    ] {
        let export = export_model(to);
        let mut models = models.clone();
        models.push(("models/export.sql", &export));
        let dir = folder("export-outside", &manifest, &models);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let needs = Upstream::new(["export".to_string()], Vec::new());
        let runner = crate::support::operations::runner();
        let refused = sample_run(&dir, &runner, scratch.path(), &needs)
            .expect_err("the copy would write outside itself");
        assert!(
            refused.starts_with("export writes outside the Protocol's folder"),
            "{to}: {refused}"
        );
    }
}

#[test]
fn a_node_with_no_fetch_upstream_runs_without_an_unrelated_fetch() {
    let stub = Stub::declaring_length(b"not a zip archive".repeat(200));
    let (manifest, models) = bands_manifest();
    let manifest = format!(
        "{manifest}  - name: fetch_other\n    op: http_fetch@1\n    with:\n      \
         url: {}\n      out: raw/other.zip\n",
        stub.url_of("other.zip")
    );
    let dir = folder("unrelated", &manifest, &models);
    let mut win = open(&dir, &manifest, &models);
    click_grid_under(&mut win, "price_bands");
    assert!(
        !draws(&win, &NOT_SAMPLEABLE.replace("{source}", "other.zip")),
        "an unrelated fetch made the node unsampleable"
    );
    until(&mut win, "the preview's rows", |win| draws(win, "7001"));
    assert!(
        !draws(&win, SAMPLE_NOTE.split('{').next().unwrap()),
        "whole rows are called a sample"
    );
    assert!(!draws(&win, RUN_IN_FULL), "whole rows offer a full run");
    // The unrelated source is not fetched: the run went in a copy without it.
    assert_eq!(
        stub.hits(),
        0,
        "the preview fetched a source the node does not need"
    );
    assert!(
        !dir.join("raw").exists(),
        "a fetched file reached the folder"
    );
    assert!(
        records(&dir).is_empty(),
        "the copy's run was recorded in the folder"
    );
}

#[test]
fn a_chart_over_a_node_says_its_preview_runs() {
    let stub = Stub::held(five_thousand_rows());
    let (manifest, models) = fetching_manifest(&stub.url_of("sales.csv"), "sales.csv");
    let models: Vec<(&str, &str)> = models.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let dir = folder("chartwait", &manifest, &models);
    chart_sales(&dir);
    let mut win = open(&dir, &manifest, &models);
    click_chart_of(&mut win, "sales");
    win.settle();
    assert!(
        draws(&win, &running("sales")),
        "the chart does not say a preview runs: {:?}",
        drawn(&win)
    );
    assert!(
        draws(&win, "Chart \u{b7} sales"),
        "the pane is not the chart's"
    );
    stub.release();
    until(&mut win, "the sample's landing", |win| {
        !draws(win, &running("sales"))
    });
}

#[test]
fn a_chart_over_a_sampled_node_says_it_is_a_sample() {
    let stub = Stub::declaring_length(five_thousand_rows());
    let (manifest, models) = fetching_manifest(&stub.url_of("sales.csv"), "sales.csv");
    let models: Vec<(&str, &str)> = models.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let dir = folder("chartsample", &manifest, &models);
    chart_sales(&dir);
    let mut win = open(&dir, &manifest, &models);
    click_chart_of(&mut win, "sales");
    let note = SAMPLE_NOTE.replace("{source}", "sales.csv");
    until(&mut win, "the sample note", |win| draws(win, &note));
    assert!(draws(&win, RUN_IN_FULL), "the sample offers no full run");
}

#[test]
fn a_database_outside_the_folder_is_not_written_by_a_sample() {
    let stub = Stub::declaring_length(five_thousand_rows());
    let (manifest, models) = fetching_manifest(&stub.url_of("sales.csv"), "sales.csv");
    let models: Vec<(&str, &str)> = models.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let outside = format!("outside-{}.duckdb", std::process::id());
    let manifest = manifest.replace("db: local.duckdb", &format!("db: ../{outside}"));
    let dir = folder("escape", &manifest, &models);
    let db = dir.parent().unwrap().join(&outside);
    std::fs::write(&db, b"the analyst's database").expect("the outside file");
    let mut win = open(&dir, &manifest, &models);
    click_grid_under(&mut win, "sales");
    until(&mut win, "the refusal", |win| {
        !draws(win, &running("sales"))
    });
    assert!(
        draws(&win, "is outside its folder"),
        "the pane does not say why: {:?}",
        drawn(&win)
    );
    assert!(draws(&win, RUN_IN_FULL), "the refusal offers no full run");
    assert_eq!(
        std::fs::read(&db).expect("the outside file reads"),
        b"the analyst's database",
        "the sample wrote the database outside the folder"
    );
    assert_eq!(stub.hits(), 0, "the source was fetched");
}

#[test]
fn clicking_a_saved_chart_over_an_unrun_table_after_unsaved_work_opens_it_when_preview_lands() {
    use brightfield_shell::window::CanvasHolds;
    let (manifest, models) = bands_manifest();
    let dir = folder("unsavedunrun", &manifest, &models);
    std::fs::create_dir_all(dir.join("charts")).expect("a folder");
    std::fs::write(
        dir.join("charts/a.yaml"),
        "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n",
    )
    .expect("saved chart a");
    std::fs::write(
        dir.join("charts/b.yaml"),
        "plot:\n  - mark: dot\n    data: { from: price_bands }\n    x: total\n    y: band\n",
    )
    .expect("saved chart b");
    let mut win = open(&dir, &manifest, &models);
    let proto = win.app.protocol_model().protocol.clone();
    let chart_a = format!("chart.{proto}.a");
    let chart_b = format!("chart.{proto}.b");
    let bands = format!("asset.{proto}.price_bands");

    // Open saved chart `a` over `prices` and make an unsaved edit on it.
    let rect_a = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "a")
        .expect("saved chart a in spine")
        .rect;
    win.click(rect_a.center());
    assert_eq!(win.app.protocol_model().held_chart(), Some(&chart_a));
    assert!(scenes::keep_a_column(&mut win), "no column was kept on a");
    assert!(win.app.has_unsaved_work());

    // Click saved chart `b` over unrun `price_bands`: internal navigation does
    // not block, so preview runs immediately and lands directly on `b`.
    let rect_b = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "b")
        .expect("saved chart b in spine")
        .rect;
    win.click(rect_b.center());
    assert_eq!(win.app.open_overlay(), None);
    until(&mut win, "saved chart b after preview", |win| {
        win.app.protocol_model().held_chart() == Some(&chart_b)
    });
    assert_eq!(win.app.protocol_model().table(), Some(&bands));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: chart_b,
            table: bands,
        },
        "{}",
        win.said()
    );
    assert!(win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .is_some_and(|p| p.ends_with("charts/b.yaml")));
}

/// A runner wrapper that holds `arc run` until [`HeldRunner::release`] removes
/// its hold file, so a plain node preview stays in flight across frames.
struct HeldRunner {
    hold: PathBuf,
    runner: brightfield_shell::run::Runner,
}

impl HeldRunner {
    fn new(name: &str) -> Self {
        let dir = scenes::scratch()
            .join("input")
            .join(format!("preview-held-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the runner's folder");
        let hold = dir.join("hold");
        let script = dir.join("held-runner");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ \"$1\" = run ]; then\n  i=0\n  while [ -f '{}' ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\nfi\nexec '{}' \"$@\"\n",
                hold.display(),
                env!("CARGO_BIN_EXE_brightfield-shell"),
            ),
        )
        .expect("the runner writes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("the runner is executable");
        }
        Self {
            hold,
            runner: brightfield_shell::run::Runner::at(script),
        }
    }

    fn hold(&self) {
        std::fs::write(&self.hold, "").expect("the hold writes");
    }

    fn release(&self) {
        let _ = std::fs::remove_file(&self.hold);
    }
}

impl Drop for HeldRunner {
    fn drop(&mut self) {
        self.release();
    }
}

/// Like [`open`], but runs previews through `runner`.
fn open_with_runner(
    dir: &Path,
    manifest: &str,
    models: &[(&str, &str)],
    runner: brightfield_shell::run::Runner,
) -> scenes::Window {
    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("the file opens");
    let mut inputs = brightfield_shell::protocol::load_protocol_str(manifest, models)
        .unwrap_or_else(|e| panic!("the manifest loads: {e}"));
    let table = boot.protocol.table.clone().expect("the file holds a table");
    assert_eq!(table, OPENED);
    inputs.hold_table(table);
    inputs.add_chart_files(&brightfield_shell::chart_files::chart_files_in(
        dir,
        Some("prices"),
    ));
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;
    scenes::Window::open_with_runner(boot, Some(runner))
}

fn says_waiting_for_run(win: &scenes::Window) -> bool {
    win.app.notifications().iter().any(|n| {
        n.title == brightfield_shell::window::WAITING_FOR_RUN_TITLE
            && n.body.as_deref() == Some(brightfield_shell::window::WAITING_FOR_RUN_BODY)
    })
}

fn sent_close(win: &scenes::Window) -> bool {
    win.viewport_commands
        .iter()
        .any(|c| matches!(c, egui::ViewportCommand::Close))
}

#[test]
fn quitting_during_a_plain_preview_run_waits_for_it_to_record_and_mark_preview() {
    let held = HeldRunner::new("quit_plain");
    let (manifest, models) = bands_manifest();
    let dir = folder("quit_plain", &manifest, &models);
    let mut win = open_with_runner(&dir, &manifest, &models, held.runner.clone());
    assert!(records(&dir).is_empty(), "the fixture has a run already");

    held.hold();
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(
        win.app.node_preview_running(),
        "clicking an unrun node did not start a preview"
    );
    assert!(
        win.app.work_outstanding(),
        "an in-flight node preview must count as outstanding work"
    );

    win.viewport_commands.clear();
    win.press("cmd-q");
    assert!(
        !win.app.is_closing() && !sent_close(&win),
        "the window closed while the preview run was still in flight"
    );
    assert!(
        says_waiting_for_run(&win),
        "a banner must say the window is waiting for the run: {}",
        win.said()
    );

    held.release();
    until(&mut win, "window close after preview lands", |win| {
        win.app.is_closing()
    });
    assert!(
        sent_close(&win),
        "the window did not emit ViewportCommand::Close once the preview landed"
    );
    assert!(!win.app.node_preview_running());
    assert!(!win.app.work_outstanding());
    assert!(
        !says_waiting_for_run(&win),
        "the waiting banner stayed after the preview finished"
    );
    let ran = records(&dir);
    assert_eq!(
        ran.len(),
        1,
        "the preview run record was not written: {ran:?}"
    );
    let id = ran[0].file_stem().unwrap().to_string_lossy().into_owned();
    assert!(
        brightfield_shell::run::preview_ids(&dir).contains(&id),
        "the preview run was not marked in {}",
        brightfield_shell::run::PREVIEWS_FILE
    );
}

#[test]
fn quitting_during_a_sample_preview_run_waits_and_a_second_quit_closes_now() {
    let stub = Stub::held(five_thousand_rows());
    let (_dir, mut win) = open_fetching("quit_sample", &stub.url_of("sales.csv"), "sales.csv");

    click_grid_under(&mut win, "sales");
    win.settle();
    assert!(win.app.node_preview_running());
    assert!(win.app.work_outstanding());

    win.viewport_commands.clear();
    win.press("cmd-q");
    assert!(
        !win.app.is_closing() && !sent_close(&win),
        "the window closed while the sample preview was still in flight"
    );
    assert!(
        says_waiting_for_run(&win),
        "a banner must say the window is waiting for the run: {}",
        win.said()
    );

    // A second quit while waiting closes immediately without hanging on the
    // held preview.
    win.press("cmd-q");
    assert!(
        win.app.is_closing() && sent_close(&win),
        "a second quit while waiting for a preview did not close immediately: {}",
        win.said()
    );
    assert!(
        win.app.node_preview_running(),
        "the preview was still held when the second quit closed"
    );

    stub.release();
    until(&mut win, "held sample preview to finish", |win| {
        !win.app.node_preview_running()
    });
}

#[test]
fn closing_on_the_door_while_a_preview_run_is_in_flight_waits_for_it() {
    let stub = Stub::held(five_thousand_rows());
    let (_dir, mut win) = open_fetching("door_preview", &stub.url_of("sales.csv"), "sales.csv");

    click_grid_under(&mut win, "sales");
    win.settle();
    assert!(win.app.node_preview_running());

    // Closing the Protocol window takes it to the front door, leaving the
    // preview running behind it.
    let cmds = win.request_close();
    assert!(
        cmds.iter()
            .any(|c| matches!(c, egui::ViewportCommand::CancelClose)),
        "closing over a Protocol goes to the front door first"
    );
    win.settle();
    assert!(
        win.app.front_door_is_live(),
        "the window did not go to the front door: {}",
        win.said()
    );
    assert!(
        win.app.node_preview_running() && win.app.work_outstanding(),
        "the preview did not remain outstanding behind the door"
    );

    // Closing on the front door waits for the in-flight preview run.
    win.viewport_commands.clear();
    let cmds = win.request_close();
    assert!(
        cmds.iter()
            .any(|c| matches!(c, egui::ViewportCommand::CancelClose)),
        "closing on the front door did not wait for the in-flight preview"
    );
    win.settle();
    assert!(!win.app.is_closing() && !sent_close(&win));
    assert!(
        says_waiting_for_run(&win),
        "a banner must say the window is waiting for the run: {}",
        win.said()
    );

    stub.release();
    until(&mut win, "window close after door preview lands", |win| {
        win.app.is_closing()
    });
    assert!(sent_close(&win));
    assert!(!win.app.node_preview_running());
    assert!(!win.app.work_outstanding());
}

#[test]
fn a_deferred_run_does_not_start_when_the_window_is_waiting_to_close() {
    let held = HeldRunner::new("quit_deferred");
    let (manifest, models) = bands_manifest();
    let dir = folder("quit_deferred", &manifest, &models);
    let mut win = open_with_runner(&dir, &manifest, &models, held.runner.clone());

    held.hold();
    click_grid_under(&mut win, "price_bands");
    win.settle();
    assert!(win.app.node_preview_running());

    // Queue a Run behind the in-flight plain preview, then ask to quit.
    let ctx = win.ctx.clone();
    assert!(
        win.app.run_protocol(&ctx),
        "run_protocol should defer behind the in-flight preview"
    );
    assert!(
        !win.app.run_outstanding(),
        "the deferred run should not have started yet"
    );

    win.viewport_commands.clear();
    win.press("cmd-q");
    assert!(!win.app.is_closing() && says_waiting_for_run(&win));

    // When the preview lands, the window closes instead of launching the
    // deferred run.
    held.release();
    until(
        &mut win,
        "window close without starting deferred run",
        |win| win.app.is_closing(),
    );
    assert!(sent_close(&win));
    assert!(!win.app.run_outstanding());
    assert!(!win.app.work_outstanding());
    assert_eq!(
        records(&dir).len(),
        1,
        "only the preview run should have executed, not the deferred run"
    );
}

/// A node no run has reached is previewed in the Protocol's own database, and a hand-written
/// `COPY` beside it is left to the analyst's Run.
#[test]
fn a_preview_of_a_node_writes_no_file_another_step_would() {
    let (manifest, mut models) = bands_manifest();
    let manifest = format!("{manifest}  - name: export\n    sql: models/export.sql\n");
    models.push(("models/export.sql", "COPY price_bands TO 'bands.csv';\n"));
    let dir = folder("beside-an-export", &manifest, &models);
    let mut win = open(&dir, &manifest, &models);
    click_grid_under(&mut win, "price_bands");
    until(&mut win, "the node's rows", |win| draws(win, "7002"));
    assert!(!dir.join("bands.csv").exists(), "the preview exported");
    assert_eq!(
        records(&dir).len(),
        1,
        "its record is in the Protocol's folder"
    );
}
