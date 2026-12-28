//! Protocols holding blocks and waits: safety checks, previews, samples, archives, Share,
//! unknown operators, removal, disk-edit staleness, `b6/1` run adoption, and the guard that
//! every read of the top-level step list in `crates/*/src` says why.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use arc::spec::{Manifest, PathPart};
use brightfield_protocol::contract::SkipReason;
use brightfield_protocol::layout::Flow;
use brightfield_shell::beyond_edition::{self, BeyondEdition, Reason};
use brightfield_shell::design::Mode;
use brightfield_shell::edition::Edition;
use brightfield_shell::node_preview::{self, PreviewPlan, Upstream};
use brightfield_shell::operation::{self, StepRemoval};
use brightfield_shell::protocol::{load_protocol_through_arc, ProtocolModel};
use brightfield_shell::protocol_archive;
use brightfield_shell::secret_check;
use brightfield_shell::share_protocol;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_workbench::RunState;
use sha2::{Digest, Sha256};

use crate::support::harness::runner;
use crate::support::scenes;

fn open_window(dir: &Path) -> scenes::Window {
    scenes::scratch();
    brightfield_shell::trust::Store::current()
        .trust(dir)
        .expect("trust fixture protocol");
    let mut win = scenes::Window::open(Boot::empty());
    win.settle();
    win.open_path(dir);
    win
}

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-blocks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "work", "archives"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch subfolder");
        }
        let root = std::fs::canonicalize(&root).expect("canonical scratch");
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

fn protocol(name: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = scratch().join("work").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("protocol dir");
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("manifest");
    for (rel, content) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(&path, content).expect("protocol file");
    }
    dir
}

fn zip_protocol(zip_name: &str, top: &str, files: &[(&str, &str)]) -> PathBuf {
    let zip_path = scratch().join("archives").join(zip_name);
    let file = std::fs::File::create(&zip_path).expect("zip file");
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (rel, content) in files {
        writer
            .start_file(format!("{top}/{rel}"), opts)
            .expect("start entry");
        writer.write_all(content.as_bytes()).expect("write entry");
    }
    writer.finish().expect("finish zip");
    zip_path
}

struct CountingServer {
    addr: String,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CountingServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = format!("http://{}", listener.local_addr().expect("local addr"));
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\na\n1\n2\n");
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            hits,
            stop,
            handle: Some(handle),
        }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

impl Drop for CountingServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Previewing a step after a block that fetches sends no network request: neither when the step
/// depends on the block's fetch (refused as `CannotSample`) nor when it is independent (run
/// isolated in a scratch copy without the fetching block).
#[test]
fn previewing_a_step_after_a_block_that_fetches_sends_no_request() {
    let server = CountingServer::start();
    let url = format!("{}/data.csv", server.addr);
    let manifest = format!(
        "name: fetch_block\ndb: build/p.duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: fetch_data\n        op: http_fetch@1\n        with:\n          url: \"{url}\"\n          out: build/data.csv\n  - name: after_dep\n    sql: models/after_dep.sql\n  - name: after_indep\n    sql: models/after_indep.sql\n"
    );
    let dir = protocol(
        "preview_after_fetch_block",
        &manifest,
        &[
            (
                "models/after_dep.sql",
                "CREATE OR REPLACE TABLE after_dep AS SELECT * FROM read_csv('build/data.csv');\n",
            ),
            (
                "models/after_indep.sql",
                "CREATE OR REPLACE TABLE after_indep AS SELECT 42 AS answer;\n",
            ),
        ],
    );
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("trust");
    let loaded = Manifest::load(&dir).expect("loads");

    // Case 1: dependent step stands on the fetching block -> CannotSample, zero requests.
    let dep_needs = Upstream::new(
        [
            "gate".to_string(),
            "fetch_data".to_string(),
            "after_dep".to_string(),
        ],
        ["build/data.csv".to_string()],
    );
    assert!(
        matches!(
            node_preview::preview_plan(&dir, &loaded, &dep_needs),
            PreviewPlan::CannotSample { .. }
        ),
        "dependent step must not sample a fetch inside a block: {:?}",
        node_preview::preview_plan(&dir, &loaded, &dep_needs)
    );
    let sample_scratch = tempfile::tempdir().expect("scratch");
    assert!(
        node_preview::sample_run(&dir, &runner(), sample_scratch.path(), &dep_needs).is_err(),
        "sample_run refuses a fetch inside a block"
    );
    assert_eq!(server.hits(), 0, "dependent preview sent a network request");

    // Case 2: independent step after the fetching block -> Isolated, block stripped, zero requests.
    let indep_needs = Upstream::new(["after_indep".to_string()], []);
    assert_eq!(
        node_preview::preview_plan(&dir, &loaded, &indep_needs),
        PreviewPlan::Isolated
    );
    let isolated_scratch = tempfile::tempdir().expect("scratch");
    let copy_dir = node_preview::sample_run(&dir, &runner(), isolated_scratch.path(), &indep_needs)
        .expect("independent step previews in scratch copy without the fetching block");
    assert!(copy_dir.join("build/p.duckdb").is_file());
    assert_eq!(server.hits(), 0, "isolated preview sent a network request");
}

/// A file-writing SQL step and a publishing operator inside a block are each left out of a
/// preview run so no output file is written, while steps outside the block still run.
#[test]
fn a_file_writing_step_or_publisher_inside_a_block_is_left_out_of_a_preview() {
    // 1. SQL COPY ... TO inside a block.
    let sql_dir = protocol(
        "preview_writes_block_sql",
        "name: block_copy\ndb: build/p.duckdb\nsteps:\n  - name: make_t\n    sql: models/make_t.sql\n  - name: export_gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: write_csv\n        sql: models/write_csv.sql\n",
        &[
            (
                "models/make_t.sql",
                "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n",
            ),
            (
                "models/write_csv.sql",
                "COPY t TO 'exports/t.csv' (HEADER, DELIMITER ',');\n",
            ),
        ],
    );
    brightfield_shell::trust::Store::current()
        .trust(&sql_dir)
        .expect("trust");
    let finished = brightfield_shell::preview_writes::run(&sql_dir, &runner());
    assert!(
        finished.succeeded,
        "preview runs without the block's COPY: {}",
        finished.log
    );
    assert!(
        !sql_dir.join("exports/t.csv").exists(),
        "preview must not write the block's CSV"
    );
    let inputs = load_protocol_through_arc(
        &sql_dir,
        brightfield_shell::run::reading_duckdb().as_deref(),
    )
    .expect("reopens through arc");
    assert!(
        inputs.run.is_some(),
        "preview leaving out the block and its inner step is adopted"
    );

    // 2. Publishing operator (`parquet_export@1`) inside a block.
    let op_dir = protocol(
        "preview_writes_block_op",
        "name: block_pub\ndb: build/p.duckdb\nsteps:\n  - name: make_t\n    sql: models/make_t.sql\n  - name: pub_gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: export_parquet\n        op: parquet_export@1\n        with:\n          input: t\n          dest: exports/t.parquet\n",
        &[(
            "models/make_t.sql",
            "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n",
        )],
    );
    brightfield_shell::trust::Store::current()
        .trust(&op_dir)
        .expect("trust");
    let finished = brightfield_shell::preview_writes::run(&op_dir, &runner());
    assert!(
        finished.succeeded,
        "preview runs without the block's parquet_export: {}",
        finished.log
    );
    assert!(
        !op_dir.join("exports/t.parquet").exists(),
        "preview must not write the block's Parquet file"
    );
}

/// In a Protocol that also has a step left out for a server connection, an unrelated local
/// export step whose file already exists on disk does not cause a reader of that file to be
/// left out of the preview.
#[test]
fn server_step_in_protocol_does_not_drop_reader_of_existing_local_export_file() {
    let dir = protocol(
        "preview_server_and_existing_export",
        "\
name: srv_plus_export
db: build/p.duckdb
connections:
  pg:
    type: postgres
    host: localhost
    database: app
steps:
  - name: seed
    sql: models/seed.sql
  - name: pull_server
    sql: models/pull_server.sql
  - name: export_local
    sql: models/export_local.sql
  - name: read_export
    sql: models/read_export.sql
",
        &[
            (
                "models/seed.sql",
                "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
            ),
            (
                "models/pull_server.sql",
                "CREATE OR REPLACE TABLE srv_rows AS SELECT * FROM pg.orders;\n",
            ),
            (
                "models/export_local.sql",
                "COPY (SELECT * FROM seed) TO 'exports/seed.csv' (HEADER, FORMAT CSV);\n",
            ),
            (
                "models/read_export.sql",
                "CREATE OR REPLACE TABLE reloaded AS SELECT * FROM read_csv('exports/seed.csv');\n",
            ),
            ("exports/seed.csv", "id\n1\n"),
        ],
    );
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("trust");
    let finished = brightfield_shell::preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "preview should run over existing local export file alongside server step: {}",
        finished.log
    );
    let conn = duckdb::Connection::open(dir.join("build/p.duckdb")).expect("opens preview db");
    let mut stmt = conn
        .prepare("SELECT table_name FROM duckdb_tables()")
        .expect("prepares table query");
    let landed: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("queries tables")
        .map(|r| r.expect("table name"))
        .collect();
    assert!(
        landed.iter().any(|t| t == "reloaded"),
        "reader of already-present local export file must run in preview: {landed:?}"
    );
    assert!(
        !landed.iter().any(|t| t == "srv_rows"),
        "server step must stay left out of preview: {landed:?}"
    );
}

/// A sample check sees a secret declared on a step inside a block.
#[test]
fn a_sample_asks_for_an_inner_steps_secret() {
    let dir = protocol(
        "sample_secret_in_block",
        "name: block_secret\ndb: build/p.duckdb\nsteps:\n  - name: local_seed\n    sql: models/seed.sql\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: fetch_private\n        op: http_fetch@1\n        with:\n          url: \"https://example.test/private.csv\"\n          out: build/private.csv\n          headers_env:\n            Authorization: API_TOKEN\n",
        &[(
            "models/seed.sql",
            "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
        )],
    );
    let inner_needs = Upstream::new(["fetch_private".to_string()], []);
    assert!(
        secret_check::sample_needs_secrets(&dir, &inner_needs),
        "sample naming an inner secret-bearing step defers for secrets"
    );
    let block_needs = Upstream::new(["gate".to_string()], []);
    assert!(
        secret_check::sample_needs_secrets(&dir, &block_needs),
        "sample naming a block holding a secret-bearing step defers for secrets"
    );
    let unrelated_needs = Upstream::new(["local_seed".to_string()], []);
    assert!(
        !secret_check::sample_needs_secrets(&dir, &unrelated_needs),
        "unrelated local step does not need the block's secret"
    );
}

/// Both the archive opener and Share refuse paths outside the Protocol folder or on another Mac
/// in: an inner step's SQL, `for_each.file`, `wait.for.file`, and inline SQL in `only_if` or
/// `wait.for.query`.
#[test]
fn archive_and_share_refuse_outside_paths_in_blocks_and_waits() {
    type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);
    let cases: [Case<'_>; 9] = [
        (
            "inner_sql_rel",
            "name: p\nsteps:\n  - name: g\n    only_if: \"SELECT true\"\n    steps:\n      - name: s\n        sql: ../outside.sql\n",
            &[],
        ),
        (
            "inner_sql_abs",
            "name: p\nsteps:\n  - name: g\n    only_if: \"SELECT true\"\n    steps:\n      - name: s\n        sql: /Users/someone/outside.sql\n",
            &[],
        ),
        (
            "for_each_file_rel",
            "name: p\nsteps:\n  - name: g\n    for_each:\n      file: ../tickers.csv\n      key: ticker\n    steps:\n      - name: s\n        sql: models/s.sql\n",
            &[("models/s.sql", "CREATE TABLE t AS SELECT 1 AS id;\n")],
        ),
        (
            "for_each_file_abs",
            "name: p\nsteps:\n  - name: g\n    for_each:\n      file: /Users/someone/tickers.csv\n      key: ticker\n    steps:\n      - name: s\n        sql: models/s.sql\n",
            &[("models/s.sql", "CREATE TABLE t AS SELECT 1 AS id;\n")],
        ),
        (
            "for_each_file_tilde",
            "name: p\nsteps:\n  - name: g\n    for_each:\n      file: ~/tickers.csv\n      key: ticker\n    steps:\n      - name: s\n        sql: models/s.sql\n",
            &[("models/s.sql", "CREATE TABLE t AS SELECT 1 AS id;\n")],
        ),
        (
            "wait_file_rel",
            "name: p\nsteps:\n  - name: w\n    wait:\n      for:\n        file: ../ready.flag\n      at_most_sec: 10\n",
            &[],
        ),
        (
            "wait_file_abs",
            "name: p\nsteps:\n  - name: w\n    wait:\n      for:\n        file: /Users/someone/ready.flag\n      at_most_sec: 10\n",
            &[],
        ),
        (
            "only_if_query_outside",
            "name: p\nsteps:\n  - name: g\n    only_if: \"SELECT count(*) > 0 FROM read_csv('../ext.csv')\"\n    steps:\n      - name: s\n        sql: models/s.sql\n",
            &[("models/s.sql", "CREATE TABLE t AS SELECT 1 AS id;\n")],
        ),
        (
            "wait_query_abs",
            "name: p\nsteps:\n  - name: w\n    wait:\n      for:\n        query: \"SELECT count(*) > 0 FROM read_csv('/Users/someone/ext.csv')\"\n      at_most_sec: 10\n",
            &[],
        ),
    ];

    for (label, manifest, files) in cases {
        let mut zip_files = vec![("arcform.yaml", manifest)];
        zip_files.extend(files.iter().copied());
        let zip_path = zip_protocol(&format!("{label}.zip"), label, &zip_files);
        let unpack_into = tempfile::tempdir().expect("unpack dir");
        let err = protocol_archive::unpack(&zip_path, unpack_into.path())
            .expect_err(&format!("{label}: archive unpack must refuse outside path"));
        assert!(
            err.contains("outside the Protocol's folder")
                || err.contains("a place on the Mac")
                || err.contains("is a path inside the Protocol's folder"),
            "{label}: unexpected archive error: {err}"
        );

        let dir = protocol(&format!("share_{label}"), manifest, files);
        match share_protocol::plan(&dir) {
            Ok(plan) => assert!(
                plan.blocker().is_some(),
                "{label}: Share must refuse outside path, got plan: {plan:?}"
            ),
            Err(err) => assert!(
                err.contains("is a path inside the Protocol's folder"),
                "{label}: unexpected Share error: {err}"
            ),
        }
    }
}

/// A shared archive holds SQL files named by inner steps of a block, including `checks/` files
/// outside `models/`.
#[test]
fn a_shared_copy_holds_an_inner_steps_sql_and_checks_file() {
    let dir = protocol(
        "share_block_inner_files",
        "name: block_share\ndb: build/p.duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: build_t\n        sql: sql/build_t.sql\n      - name: check_t\n        check: checks/check_t.sql\n        risk: empty rows\n",
        &[
            ("sql/build_t.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n"),
            ("checks/check_t.sql", "SELECT * FROM t WHERE id IS NULL;\n"),
        ],
    );
    let plan = share_protocol::plan(&dir).expect("share plan");
    assert_eq!(plan.blocker(), None, "clean block protocol can travel");
    let out_zip = scratch().join("archives/block_share.zip");
    share_protocol::write_archive(&dir, &out_zip).expect("writes archive");

    let file = std::fs::File::open(&out_zip).expect("open archive");
    let mut archive = zip::ZipArchive::new(file).expect("read archive");
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().to_string())
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with("/sql/build_t.sql")),
        "missing inner SQL file in {names:?}"
    );
    assert!(
        names.iter().any(|n| n.ends_with("/checks/check_t.sql")),
        "missing inner checks/ file in {names:?}"
    );
}

/// An unknown operator inside a block opens the Protocol restricted, naming the step and
/// pointing to a newer Brightfield.
#[test]
fn an_unknown_operator_inside_a_block_opens_restricted() {
    let dir = protocol(
        "unknown_op_in_block",
        "name: block_future\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: geocode_places\n        op: geocode@1\n        depends_on: [places]\n        produces: [located]\n",
        &[],
    );
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("trust");

    let found = beyond_edition::of_folder(&dir, Edition::Full)
        .expect("unknown operator in block is beyond every edition");
    assert_eq!(
        found,
        BeyondEdition {
            step: "geocode_places".into(),
            reason: Reason::UnknownOperator("geocode@1".into()),
        }
    );

    let mut app = MeridianApp::headless(Boot::empty(), Mode::Light);
    let ctx = egui::Context::default();
    app.open_protocol_path(&ctx, &dir.to_string_lossy());
    let restricted = app
        .restricted()
        .expect("Protocol with unknown operator in block opens restricted");
    let beyond = restricted.beyond.clone().expect("held for the step");
    assert_eq!(beyond.step, "geocode_places");
    assert!(beyond.wants_newer());
    assert!(!restricted.offers_trust());
}

/// Removing an inner step removes that step and its model file while keeping the block and its
/// sibling step intact.
#[test]
fn removing_an_inner_step_removes_that_step() {
    let dir = protocol(
        "remove_inner_step",
        "name: block_rm\nengine: duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: keep_me\n        sql: models/keep_me.sql\n      - name: drop_me\n        sql: models/drop_me.sql\n",
        &[
            (
                "models/keep_me.sql",
                "CREATE OR REPLACE TABLE a AS SELECT 1 AS x;\n",
            ),
            (
                "models/drop_me.sql",
                "CREATE OR REPLACE TABLE b AS SELECT 2 AS y;\n",
            ),
        ],
    );
    let before = Manifest::load(&dir).expect("loads before");
    assert_eq!(
        operation::step_path(&before, "drop_me"),
        Some(vec![
            PathPart::from("steps"),
            PathPart::Named("gate".to_string()),
            PathPart::from("steps"),
            PathPart::Named("drop_me".to_string()),
        ])
    );

    let res = operation::remove_step(&runner(), &dir, "drop_me").expect("removes inner step");
    assert_eq!(res, StepRemoval::Removed { left_behind: None });

    let after = Manifest::load(&dir).expect("loads after");
    let leaf_names: Vec<&str> = after.leaves().iter().map(|s| s.name.as_str()).collect();
    assert_eq!(leaf_names, ["keep_me"]);
    assert!(dir.join("models/keep_me.sql").is_file());
    assert!(!dir.join("models/drop_me.sql").exists());
}

/// Removing the only step inside a block removes the enclosing block and its SQL file cleanly
/// instead of failing block validation with an empty block.
#[test]
fn removing_the_only_step_in_a_block_removes_the_block_and_its_sql_file() {
    let dir = protocol(
        "remove_sole_inner_step",
        "name: block_rm_sole\nengine: duckdb\nsteps:\n  - name: seed\n    sql: models/seed.sql\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: sole_step\n        sql: models/sole_step.sql\n",
        &[
            (
                "models/seed.sql",
                "CREATE OR REPLACE TABLE seed AS SELECT 1 AS x;\n",
            ),
            (
                "models/sole_step.sql",
                "CREATE OR REPLACE TABLE extra AS SELECT 2 AS y;\n",
            ),
        ],
    );

    let res = operation::remove_step(&runner(), &dir, "sole_step")
        .expect("removes sole inner step by removing its block");
    assert_eq!(res, StepRemoval::Removed { left_behind: None });

    let after = Manifest::load(&dir).expect("loads after");
    let names: Vec<&str> = after
        .in_run_order()
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["seed"]);
    assert!(dir.join("models/seed.sql").is_file());
    assert!(!dir.join("models/sole_step.sql").exists());
}

/// Removing both steps of a two-step block in turn exercises the deduplicated-checkpoint path:
/// the first removal writes an arc history entry matching `arcform.yaml`, so removing the
/// remaining sole step skips the duplicate checkpoint and still removes the block and its SQL
/// file cleanly.
#[test]
fn removing_both_steps_of_a_block_in_turn_removes_the_block_and_both_sql_files() {
    let dir = protocol(
        "remove_both_inner_steps",
        "name: block_rm_both\nengine: duckdb\nsteps:\n  - name: seed\n    sql: models/seed.sql\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: first_inner\n        sql: models/first_inner.sql\n      - name: second_inner\n        sql: models/second_inner.sql\n",
        &[
            (
                "models/seed.sql",
                "CREATE OR REPLACE TABLE seed AS SELECT 1 AS x;\n",
            ),
            (
                "models/first_inner.sql",
                "CREATE OR REPLACE TABLE a AS SELECT 2 AS y;\n",
            ),
            (
                "models/second_inner.sql",
                "CREATE OR REPLACE TABLE b AS SELECT 3 AS z;\n",
            ),
        ],
    );

    let first =
        operation::remove_step(&runner(), &dir, "first_inner").expect("removes first inner step");
    assert_eq!(first, StepRemoval::Removed { left_behind: None });
    assert!(!dir.join("models/first_inner.sql").exists());
    assert!(dir.join("models/second_inner.sql").is_file());

    let second = operation::remove_step(&runner(), &dir, "second_inner")
        .expect("removes second (now sole) inner step even with deduplicated history checkpoint");
    assert_eq!(second, StepRemoval::Removed { left_behind: None });

    let after = Manifest::load(&dir).expect("loads after");
    let names: Vec<&str> = after
        .in_run_order()
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["seed"]);
    assert!(dir.join("models/seed.sql").is_file());
    assert!(!dir.join("models/second_inner.sql").exists());
}

/// Removing a block whose inner step creates a table read by a later step is refused naming
/// that reader, and removing the sole inner step of a `for_each` block is likewise refused
/// when a later step reads the block's `<block>_items` table, leaving the manifest and SQL
/// files unchanged.
#[test]
fn removing_a_block_or_its_sole_step_refuses_when_later_steps_read_it() {
    let empty = std::collections::BTreeSet::new();

    // 1. Hand-written Protocol (in-memory `ProtocolReading` path): removing block `gate`
    //    expands to `make_u` and finds downstream reader `read_u`.
    let gate_dir = protocol(
        "remove_block_read_by_later_step",
        "\
name: block_rm_refused
db: build/p.duckdb
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: make_u
        sql: models/make_u.sql
  - name: read_u
    sql: models/read_u.sql
",
        &[
            (
                "models/make_u.sql",
                "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
            ),
            (
                "models/read_u.sql",
                "CREATE OR REPLACE TABLE downstream AS SELECT * FROM u;\n",
            ),
        ],
    );
    let win_gate = open_window(&gate_dir);
    let gate_model = win_gate.app.protocol_model();
    let gate_scope = gate_model.removal_scope_of("gate", &empty);
    assert!(gate_scope.contains("gate") && gate_scope.contains("make_u"));
    assert_eq!(gate_model.readers_of_set(&gate_scope), vec!["read_u"]);

    // 2. Hand-written Protocol: removing sole inner step `per_item` of `for_each` block
    //    `fetch_each` expands to `fetch_each` and finds downstream reader `read_items`.
    let items_dir = protocol(
        "remove_sole_inner_step_with_items_reader",
        "\
name: for_each_rm_refused
db: build/p.duckdb
steps:
  - name: fetch_each
    for_each:
      values: [a, b]
      key: item
    steps:
      - name: per_item
        sql: models/per_item.sql
  - name: read_items
    sql: models/read_items.sql
",
        &[
            (
                "models/per_item.sql",
                "CREATE OR REPLACE TABLE each_row AS SELECT '{{item}}' AS item;\n",
            ),
            (
                "models/read_items.sql",
                "CREATE OR REPLACE TABLE summary AS SELECT * FROM fetch_each_items;\n",
            ),
        ],
    );
    let win_items = open_window(&items_dir);
    let items_model = win_items.app.protocol_model();
    let sole_scope = items_model.removal_scope_of("per_item", &empty);
    assert!(sole_scope.contains("fetch_each") && sole_scope.contains("per_item"));
    assert_eq!(items_model.readers_of_set(&sole_scope), vec!["read_items"]);

    // 3. Own-files Protocol opened through its standalone CSV (where `d d` removal is live):
    //    pressing `d d` on block `gate` whose inner table is read by `read_u`, or on sole inner
    //    step `per_item` whose `fetch_each_items` is read by `read_items`, raises
    //    `REMOVE_STEP_REFUSED` naming the reader and leaves `arcform.yaml` and SQL untouched.
    let csv_dir = scratch().join("work").join("own_block_rm_csv");
    let _ = std::fs::remove_dir_all(&csv_dir);
    std::fs::create_dir_all(&csv_dir).expect("csv dir");
    let csv_path = csv_dir.join("own_block_rm.csv");
    std::fs::write(&csv_path, "id,val\n1,10\n2,20\n").expect("write csv");

    scenes::scratch();
    let mut win = scenes::Window::open(Boot::empty());
    win.settle();
    win.open_path(&csv_path);
    let own_dir = win
        .app
        .own_protocol()
        .expect("standalone CSV opens as an own-files Protocol")
        .dir
        .clone();
    let base_manifest =
        std::fs::read_to_string(own_dir.join("arcform.yaml")).expect("read generated manifest");
    let mut doc: serde_yaml::Value = serde_yaml::from_str(&base_manifest).expect("parse yaml");
    let extra_steps: serde_yaml::Sequence = serde_yaml::from_str(
        "\
- name: gate
  only_if: \"SELECT true\"
  steps:
    - name: make_u
      sql: models/03_make_u.sql
- name: read_u
  sql: models/04_read_u.sql
- name: fetch_each
  for_each:
    values: [a, b]
    key: item
  steps:
    - name: per_item
      sql: models/05_per_item.sql
- name: read_items
  sql: models/06_read_items.sql
",
    )
    .expect("parse extra steps");
    doc.get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .expect("manifest steps sequence")
        .extend(extra_steps);
    let augmented_manifest = serde_yaml::to_string(&doc).expect("serialise manifest");
    std::fs::write(own_dir.join("arcform.yaml"), &augmented_manifest).expect("write manifest");
    std::fs::write(
        own_dir.join("models/03_make_u.sql"),
        "CREATE OR REPLACE TABLE \"make_u\" AS\nSELECT * FROM own_block_rm;\n",
    )
    .expect("write make_u");
    std::fs::write(
        own_dir.join("models/04_read_u.sql"),
        "CREATE OR REPLACE TABLE \"read_u\" AS\nSELECT * FROM make_u;\n",
    )
    .expect("write read_u");
    std::fs::write(
        own_dir.join("models/05_per_item.sql"),
        "CREATE OR REPLACE TABLE \"per_item\" AS\nSELECT * FROM own_block_rm;\n",
    )
    .expect("write per_item");
    std::fs::write(
        own_dir.join("models/06_read_items.sql"),
        "CREATE OR REPLACE TABLE \"read_items\" AS\nSELECT * FROM fetch_each_items;\n",
    )
    .expect("write read_items");

    // Reopen the standalone CSV so the window loads the own-files Protocol with the blocks.
    let mut win = scenes::Window::open(Boot::empty());
    win.settle();
    win.open_path(&csv_path);
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    let own_before = std::fs::read_to_string(own_dir.join("arcform.yaml")).expect("read yaml");
    let click_step = |win: &mut scenes::Window, step: &str| {
        let row = win
            .app
            .spine_rows()
            .iter()
            .find(|r| r.matches_step(step))
            .cloned()
            .unwrap_or_else(|| panic!("no spine row for {step}"));
        win.click(row.rect.center());
        win.settle();
    };

    click_step(&mut win, "gate");
    win.press("d d");
    let gate_banner = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == brightfield_shell::window::REMOVE_STEP_REFUSED)
        .unwrap_or_else(|| {
            panic!(
                "removing block gate must be refused (selected={:?}, removable={:?}, source={}, notifs={:?})",
                win.app.protocol_model().selected_step(),
                win.app.protocol_model().removable_step(),
                win.app.protocol_model().source().is_some(),
                win.app
                    .notifications()
                    .iter()
                    .map(|n| (&n.title, &n.body))
                    .collect::<Vec<_>>()
            )
        })
        .body
        .clone()
        .unwrap_or_default();
    assert!(
        gate_banner.contains("read_u"),
        "refusal banner must name downstream reader read_u: {gate_banner}"
    );

    click_step(&mut win, "per_item");
    win.press("d d");
    let items_banner = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == brightfield_shell::window::REMOVE_STEP_REFUSED)
        .expect("removing sole inner step per_item must be refused")
        .body
        .clone()
        .unwrap_or_default();
    assert!(
        items_banner.contains("read_items"),
        "refusal banner must name downstream reader read_items: {items_banner}"
    );
    assert_eq!(
        std::fs::read_to_string(own_dir.join("arcform.yaml")).expect("read yaml after"),
        own_before
    );
    assert!(own_dir.join("models/03_make_u.sql").is_file());
    assert!(own_dir.join("models/05_per_item.sql").is_file());

    // 4. Putting back a reader when both inner steps of a two-step `for_each` block are
    //    drafted for removal: the remaining removals together delete the block and its
    //    `<block>_items` table, so putting back the reader raises `PUT_BACK_REFUSED`.
    let putback_csv_dir = scratch().join("work").join("own_block_putback_csv");
    let _ = std::fs::remove_dir_all(&putback_csv_dir);
    std::fs::create_dir_all(&putback_csv_dir).expect("putback csv dir");
    let putback_csv = putback_csv_dir.join("own_putback.csv");
    std::fs::write(&putback_csv, "id,val\n1,10\n2,20\n").expect("write putback csv");

    let mut win_pb = scenes::Window::open(Boot::empty());
    win_pb.settle();
    win_pb.open_path(&putback_csv);
    let pb_dir = win_pb
        .app
        .own_protocol()
        .expect("putback CSV opens as own-files Protocol")
        .dir
        .clone();
    let pb_base =
        std::fs::read_to_string(pb_dir.join("arcform.yaml")).expect("read putback manifest");
    let mut pb_doc: serde_yaml::Value = serde_yaml::from_str(&pb_base).expect("parse pb yaml");
    let pb_extra: serde_yaml::Sequence = serde_yaml::from_str(
        "\
- name: fetch_pair
  for_each:
    values: [a, b]
    key: item
  steps:
    - name: first_part
      sql: models/03_first_part.sql
    - name: second_part
      sql: models/04_second_part.sql
- name: read_pair_items
  sql: models/05_read_pair_items.sql
",
    )
    .expect("parse pb extra");
    pb_doc
        .get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .expect("pb steps")
        .extend(pb_extra);
    std::fs::write(
        pb_dir.join("arcform.yaml"),
        serde_yaml::to_string(&pb_doc).expect("serialise pb yaml"),
    )
    .expect("write pb manifest");
    std::fs::write(
        pb_dir.join("models/03_first_part.sql"),
        "CREATE OR REPLACE TABLE \"first_part\" AS\nSELECT * FROM own_putback;\n",
    )
    .expect("write first_part");
    std::fs::write(
        pb_dir.join("models/04_second_part.sql"),
        "CREATE OR REPLACE TABLE \"second_part\" AS\nSELECT * FROM own_putback;\n",
    )
    .expect("write second_part");
    std::fs::write(
        pb_dir.join("models/05_read_pair_items.sql"),
        "CREATE OR REPLACE TABLE \"read_pair_items\" AS\nSELECT * FROM fetch_pair_items;\n",
    )
    .expect("write read_pair_items");

    let mut win_pb = scenes::Window::open(Boot::empty());
    win_pb.settle();
    win_pb.open_path(&putback_csv);
    if win_pb.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win_pb.app.open_queue().ask_verb("cycle-spine-width");
        win_pb.settle();
    }
    // Remove reader first, then both inner steps of `fetch_pair`.
    for step in ["read_pair_items", "first_part", "second_part"] {
        click_step(&mut win_pb, step);
        win_pb.press("d d");
        assert!(
            win_pb.app.protocol_model().is_removing(step),
            "{step} should be drafted for removal"
        );
    }
    // Trying to put `read_pair_items` back while both inner steps are still removing must fail.
    click_step(&mut win_pb, "read_pair_items");
    win_pb.press("d d");
    let pb_banner = win_pb
        .app
        .notifications()
        .iter()
        .find(|n| n.title == brightfield_shell::window::PUT_BACK_REFUSED)
        .expect("putting back reader while both inner steps delete the block must be refused")
        .body
        .clone()
        .unwrap_or_default();
    assert!(
        pb_banner.contains("first_part") && pb_banner.contains("second_part"),
        "put-back refusal should name the inner removals: {pb_banner}"
    );
    assert!(
        win_pb.app.protocol_model().is_removing("read_pair_items"),
        "reader must remain drafted for removal after refused put-back"
    );
}

/// Reopening an own-files Protocol whose manifest keeps a block or wait step that the pinned
/// arc cannot execute yet carries on over the last run's tables instead of failing the open,
/// while a genuine SQL failure still reports an error.
#[test]
fn reopening_an_own_files_protocol_with_a_kept_block_succeeds_over_its_tables() {
    let block_dir = protocol(
        "reopen_own_files_kept_block",
        "name: own_block\ndb: build/p.duckdb\nsteps:\n  - name: gate\n    only_if: \"SELECT true\"\n    steps:\n      - name: make_t\n        sql: models/make_t.sql\n",
        &[(
            "models/make_t.sql",
            "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n",
        )],
    );
    assert_eq!(
        brightfield_shell::own_files::run_preview_for_open(&block_dir, &runner()),
        Ok(None),
        "kept block must not fail reopening an own-files Protocol"
    );

    let wait_dir = protocol(
        "reopen_own_files_wait",
        "name: own_wait\ndb: build/p.duckdb\nsteps:\n  - name: pause\n    wait:\n      for:\n        file: ready.flag\n      at_most_sec: 10\n",
        &[],
    );
    assert_eq!(
        brightfield_shell::own_files::run_preview_for_open(&wait_dir, &runner()),
        Ok(None),
        "wait step must not fail reopening an own-files Protocol"
    );

    let broken_dir = protocol(
        "reopen_own_files_real_failure",
        "name: own_broken\ndb: build/p.duckdb\nsteps:\n  - name: bad\n    sql: models/bad.sql\n",
        &[("models/bad.sql", "SELECT * FROM nonexistent_table_xyz;\n")],
    );
    assert!(
        brightfield_shell::own_files::run_preview_for_open(&broken_dir, &runner()).is_err(),
        "genuine SQL failure must still fail the open"
    );
}

/// Share's plan records a `wait.for.url` address as a remote reference source with no blocker.
#[test]
fn share_plan_lists_a_wait_url_as_a_remote_source() {
    let dir = protocol(
        "share_wait_url",
        "name: wait_url\ndb: build/p.duckdb\nsteps:\n  - name: poll\n    wait:\n      for:\n        url: https://example.org/status\n      at_most_sec: 10\n",
        &[],
    );
    let plan = share_protocol::plan(&dir).expect("share plan");
    assert_eq!(plan.blocker(), None, "remote wait URL is not a blocker");
    assert!(
        plan.sources.iter().any(|s| {
            s.label == "https://example.org/status" && s.fate == share_protocol::Fate::Reference
        }),
        "expected https://example.org/status as a remote reference in {:?}",
        plan.sources
    );
}

/// Opening a data-file Protocol or one-source own-files Protocol that also holds a `wait:` step
/// succeeds and lists the load, generated step, and wait step without refusing the folder.
#[test]
fn generated_and_own_files_protocols_with_a_wait_open_listing_each_step() {
    // 1. Data-file Protocol with a generated filter step plus a `wait:` step opens cleanly
    //    through arc's reading route with all steps present.
    let dir = protocol(
        "generated_with_wait",
        "\
name: data_wait
engine: duckdb
steps:
  - name: load_items
    sql: models/01_load.sql
  - name: filter_items
    sql: models/02_filter.sql
  - name: pause
    wait:
      for:
        sec: 1
",
        &[
            ("items.csv", "id,val\n1,10\n2,20\n"),
            (
                "models/01_load.sql",
                "CREATE OR REPLACE TABLE items AS SELECT * FROM read_csv_auto('items.csv');\n",
            ),
            (
                "models/02_filter.sql",
                "-- generated: arc 0.3.0\n-- operation: {\"operation\":\"filter-rows\",\"values\":{\"table\":\"items\",\"where\":\"val > 10\"}}\nCREATE OR REPLACE TABLE filter_items AS\nSELECT * FROM items WHERE val > 10;\n",
            ),
        ],
    );
    brightfield_shell::trust::Store::current()
        .trust(&dir)
        .expect("trust");
    let spec = dir.join("arcform.yaml");
    let boot = Boot::open(&spec.to_string_lossy(), Flow::Vertical, None)
        .expect("generated Protocol with wait opens cleanly");
    let model = ProtocolModel::new(boot.protocol, Flow::Vertical);
    let step_names: Vec<String> = model
        .spine()
        .into_iter()
        .filter_map(|row| row.step_id().map(str::to_owned))
        .collect();
    for expected in ["load_items", "filter_items", "pause"] {
        assert!(
            step_names.iter().any(|s| s == expected),
            "expected {expected} in spine {step_names:?}"
        );
    }

    // 2. One-source own-files Protocol with a `wait:` step opens via `generated_protocol_of_one_source`
    //    without erroring on the wait step having no model file.
    let own_dir = protocol(
        "one_source_with_wait",
        "\
name: own_wait
db: build/p.duckdb
steps:
  - name: load_items
    sql: models/01_load.sql
  - name: silver_items
    sql: models/02_silver.sql
  - name: pause
    wait:
      for:
        sec: 1
",
        &[
            ("items.csv", "id,val\n1,10\n2,20\n"),
            (
                "models/01_load.sql",
                "CREATE OR REPLACE TABLE raw_items AS SELECT * FROM read_csv_auto('items.csv');\n",
            ),
            (
                "models/02_silver.sql",
                "CREATE OR REPLACE TABLE items AS SELECT * FROM raw_items;\n",
            ),
        ],
    );
    let source = brightfield_shell::data_file::open(&own_dir.join("items.csv").to_string_lossy())
        .expect("opens items.csv")
        .protocol;
    let made_with: std::collections::HashSet<String> =
        ["load_items".to_string(), "silver_items".to_string()]
            .into_iter()
            .collect();
    let manifest_text = std::fs::read_to_string(own_dir.join("arcform.yaml")).expect("reads yaml");
    let generated = brightfield_shell::generated::generated_protocol_of_one_source(
        &manifest_text,
        &own_dir,
        &source,
        &source.name,
        &made_with,
    )
    .expect("one-source Protocol with wait must not error");
    assert!(generated.is_some(), "returns GeneratedProtocol");
}

/// Share's plan treats `sklearn_linear`'s `model` table and `sklearn_mlp`'s `model` folder as
/// outputs rather than missing source files, and records new operators' output files as produced
/// so downstream readers do not treat them as sources.
#[test]
fn share_plan_handles_new_operator_models_and_outputs() {
    let dir = protocol(
        "share_new_operators",
        "\
name: ml_share
db: build/p.duckdb
steps:
  - name: train_lin
    op: sklearn_linear@1
    with:
      table: features
      target_column: label
      features: [x]
      algorithm: softmax_regression
      model: species_model
  - name: train_mlp
    op: sklearn_mlp@1
    with:
      train: data/train.parquet
      label: label
      model: build/mlp_model
      out: build/mlp_preds.parquet
  - name: fit_hmm
    op: hmmlearn@1
    with:
      input: data/train.parquet
      order_by: id
      values: [x]
      states: 2
      out: build/states.parquet
      parameters: build/hmm_params.parquet
      log_likelihoods: build/hmm_ll.parquet
  - name: reduce
    op: reduce_columns@1
    with:
      input: data/train.parquet
      columns: [x, y]
      method: pca
      components: 1
      out: build/reduced.parquet
      fit: build/pca_fit.json
  - name: read_outputs
    sql: models/read_outputs.sql
",
        &[
            ("data/train.parquet", "placeholder"),
            (
                "models/read_outputs.sql",
                "CREATE OR REPLACE TABLE combined AS\n\
                 SELECT * FROM read_parquet('build/hmm_params.parquet')\n\
                 UNION ALL SELECT * FROM read_parquet('build/hmm_ll.parquet');\n",
            ),
        ],
    );
    let plan = share_protocol::plan(&dir).expect("share plan reads");
    assert_eq!(
        plan.blocker(),
        None,
        "sklearn_linear/sklearn_mlp/hmmlearn/reduce_columns outputs must not block Share: {:?}",
        plan.sources
    );
    let labels: Vec<&str> = plan.sources.iter().map(|s| s.label.as_str()).collect();
    assert!(
        labels.contains(&"data/train.parquet"),
        "genuine input stays listed: {labels:?}"
    );
    for produced in [
        "species_model",
        "build/mlp_model",
        "build/hmm_params.parquet",
        "build/hmm_ll.parquet",
        "build/pca_fit.json",
    ] {
        assert!(
            !labels.iter().any(|l| l.contains(produced)),
            "produced target {produced} must not appear as a source: {labels:?}"
        );
    }
}

/// Trying to open Edit step on an operator step inside a block refuses before opening a form and
/// names the enclosing block.
#[test]
fn editing_an_operator_step_inside_a_block_refuses_before_opening_a_form() {
    let dir = protocol(
        "edit_op_in_block",
        "\
name: block_edit
db: build/p.duckdb
steps:
  - name: fetch_each
    for_each:
      values: [a, b]
      key: item
    steps:
      - name: fetch_item
        op: http_fetch@1
        with:
          url: \"https://example.org/{{item}}.csv\"
          out: \"build/{{item}}.csv\"
",
        &[],
    );
    let mut win = open_window(&dir);
    let ctx = win.ctx.clone();
    let started = win.app.start_edit_operator_step("fetch_item", &ctx);
    assert!(!started, "must refuse editing an operator inside a block");
    assert!(
        win.app.open_overlay().is_none(),
        "must not open a form when refusing an inner operator edit"
    );
    let status = win
        .app
        .operation_said()
        .expect("refusal written to operation status band");
    assert!(
        status.contains("fetch_each") && status.contains("arcform.yaml"),
        "refusal should name the enclosing block and manifest: {status}"
    );
}

/// A one-source own-files Protocol whose recorded step reads a `for_each` block's `<block>_items`
/// table opens via `generated_protocol_of_one_source` without erroring on an unknown table.
#[test]
fn one_source_protocol_with_a_for_each_items_table_opens_without_error() {
    let own_dir = protocol(
        "one_source_for_each_items",
        "\
name: own_list
db: build/p.duckdb
steps:
  - name: load_items
    sql: models/01_load.sql
  - name: silver_items
    sql: models/02_silver.sql
  - name: load_each
    for_each:
      values: [a, b]
      key: ticker
    steps:
      - name: per_item
        sql: models/03_per_item.sql
  - name: read_items_table
    sql: models/04_summary.sql
",
        &[
            ("items.csv", "id,val\n1,10\n2,20\n"),
            (
                "models/01_load.sql",
                "CREATE OR REPLACE TABLE raw_items AS SELECT * FROM read_csv_auto('items.csv');\n",
            ),
            (
                "models/02_silver.sql",
                "CREATE OR REPLACE TABLE items AS SELECT * FROM raw_items;\n",
            ),
            (
                "models/03_per_item.sql",
                "CREATE OR REPLACE TABLE \"per_item\" AS\nSELECT * FROM items;\n",
            ),
            (
                "models/04_summary.sql",
                "CREATE OR REPLACE TABLE \"read_items_table\" AS\nSELECT * FROM load_each_items;\n",
            ),
        ],
    );
    let source = brightfield_shell::data_file::open(&own_dir.join("items.csv").to_string_lossy())
        .expect("opens items.csv")
        .protocol;
    let made_with: std::collections::HashSet<String> =
        ["load_items".to_string(), "silver_items".to_string()]
            .into_iter()
            .collect();
    let manifest_text = std::fs::read_to_string(own_dir.join("arcform.yaml")).expect("reads yaml");
    let generated = brightfield_shell::generated::generated_protocol_of_one_source(
        &manifest_text,
        &own_dir,
        &source,
        &source.name,
        &made_with,
    )
    .expect("for_each block's <block>_items table is known to generated_protocol_of_one_source");
    assert!(generated.is_some());
}

/// Share's plan treats `ydf`'s `model:` folder as produced so a downstream `ydf_apply` reading it
/// does not block Share, while a standalone `ydf_apply` reading an existing model folder still
/// classifies it as a source.
#[test]
fn share_plan_treats_ydf_model_as_produced_and_ydf_apply_model_as_input() {
    let dir = protocol(
        "share_ydf_pair",
        "\
name: ydf_share
db: build/p.duckdb
steps:
  - name: train_forest
    op: ydf@1
    with:
      train: data/train.parquet
      label: target
      model: build/forest
      out: build/train_preds.parquet
  - name: score_forest
    op: ydf_apply@1
    with:
      model: build/forest
      score: data/score.parquet
      out: build/scored.parquet
",
        &[
            ("data/train.parquet", "placeholder"),
            ("data/score.parquet", "placeholder"),
        ],
    );
    let plan = share_protocol::plan(&dir).expect("share plan reads");
    assert_eq!(
        plan.blocker(),
        None,
        "ydf model produced before ydf_apply must not block Share: {:?}",
        plan.sources
    );
    let labels: Vec<&str> = plan.sources.iter().map(|s| s.label.as_str()).collect();
    assert!(
        labels.contains(&"data/train.parquet") && labels.contains(&"data/score.parquet"),
        "ydf train and ydf_apply score inputs must both be listed as sources: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l.contains("build/forest")),
        "produced ydf model folder must not appear as a source: {labels:?}"
    );
}

/// Previewing a node made by an inner step checks its enclosing block's `only_if:` condition for
/// server connections and returns `PreviewPlan::ReadsServer` when that condition queries a server.
#[test]
fn preview_plan_for_an_inner_step_checks_its_enclosing_blocks_server_condition() {
    let dir = protocol(
        "preview_inner_block_server_cond",
        "\
name: block_srv
db: build/p.duckdb
connections:
  pg:
    type: postgres
    host: localhost
    database: app
steps:
  - name: gate
    only_if: \"SELECT count(*) > 0 FROM pg.flags\"
    steps:
      - name: make_u
        sql: models/make_u.sql
  - name: unrelated
    sql: models/unrelated.sql
",
        &[
            (
                "models/make_u.sql",
                "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
            ),
            (
                "models/unrelated.sql",
                "CREATE OR REPLACE TABLE w AS SELECT 2 AS id;\n",
            ),
        ],
    );
    let manifest = Manifest::load(&dir).expect("manifest loads");
    // Pass the inner step name in `Upstream`, as `upstream_of` builds it from the asset graph.
    let inner_needs = Upstream::new(["make_u".to_string()], []);
    assert_eq!(
        node_preview::preview_plan(&dir, &manifest, &inner_needs),
        PreviewPlan::ReadsServer {
            connection: "pg".to_string(),
        },
        "previewing an inner step whose enclosing block's condition reads a server must report ReadsServer"
    );
    // An unrelated local step previews in an isolated scratch copy (dropping the unneeded block)
    // without naming `pg`.
    let unrelated_needs = Upstream::new(["unrelated".to_string()], []);
    assert_eq!(
        node_preview::preview_plan(&dir, &manifest, &unrelated_needs),
        PreviewPlan::Isolated,
        "unrelated local step drops the unneeded block in an isolated preview"
    );

    // For a Protocol with a purely local block and an independent SQL step, the independent step
    // plans as `Isolated` and `sample_run` succeeds by dropping the unneeded block.
    let local_dir = protocol(
        "preview_local_block_unrelated_step",
        "\
name: local_block_iso
db: build/p.duckdb
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: make_u
        sql: models/make_u.sql
  - name: independent
    sql: models/independent.sql
",
        &[
            (
                "models/make_u.sql",
                "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
            ),
            (
                "models/independent.sql",
                "CREATE OR REPLACE TABLE w AS SELECT 2 AS id;\n",
            ),
        ],
    );
    let local_manifest = Manifest::load(&local_dir).expect("local manifest loads");
    let indep_needs = Upstream::new(["independent".to_string()], []);
    assert_eq!(
        node_preview::preview_plan(&local_dir, &local_manifest, &indep_needs),
        PreviewPlan::Isolated,
        "independent step beside a local-only block must plan as Isolated"
    );
    let sample_scratch = scratch().join("work").join("local_block_iso_sample");
    let _ = std::fs::remove_dir_all(&sample_scratch);
    std::fs::create_dir_all(&sample_scratch).expect("sample scratch dir");
    let sample_dir = node_preview::sample_run(&local_dir, &runner(), &sample_scratch, &indep_needs)
        .expect("isolated sample_run succeeds after dropping the unneeded local block");
    let sample_db = sample_dir.join("build/p.duckdb");
    assert!(
        sample_db.is_file(),
        "sample database written at {}",
        sample_db.display()
    );

    // For a Protocol with an on-disk top-level `http_fetch` under `build/` plus an unrelated
    // local block, an isolated preview copies the on-disk file and sends zero HTTP requests.
    let server = CountingServer::start();
    let on_disk_dir = protocol(
        "preview_isolated_on_disk_fetch",
        &format!(
            "\
name: on_disk_fetch_iso
db: build/p.duckdb
steps:
  - name: fetch_data
    op: http_fetch@1
    with:
      url: \"{}/data.csv\"
      out: build/data.csv
  - name: read_data
    sql: models/read_data.sql
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: make_u
        sql: models/make_u.sql
",
            server.addr
        ),
        &[
            ("build/data.csv", "id,val\n1,42\n"),
            (
                "models/read_data.sql",
                "CREATE OR REPLACE TABLE loaded AS SELECT * FROM read_csv('build/data.csv');\n",
            ),
            (
                "models/make_u.sql",
                "CREATE OR REPLACE TABLE u AS SELECT 1 AS id;\n",
            ),
        ],
    );
    let on_disk_manifest = Manifest::load(&on_disk_dir).expect("on-disk manifest loads");
    let read_needs = Upstream::new(
        ["fetch_data".to_string(), "read_data".to_string()],
        ["build/data.csv".to_string()],
    );
    assert_eq!(
        node_preview::preview_plan(&on_disk_dir, &on_disk_manifest, &read_needs),
        PreviewPlan::Isolated,
        "reader of on-disk fetch beside unneeded block plans as Isolated"
    );
    let iso_scratch = scratch().join("work").join("on_disk_fetch_iso_sample");
    let _ = std::fs::remove_dir_all(&iso_scratch);
    std::fs::create_dir_all(&iso_scratch).expect("iso scratch dir");
    let iso_dir = node_preview::sample_run(&on_disk_dir, &runner(), &iso_scratch, &read_needs)
        .expect("isolated sample_run succeeds using on-disk fetch file");
    assert_eq!(
        server.hits(),
        0,
        "isolated preview must not re-fetch an already on-disk file"
    );
    let iso_db = iso_dir.join("build/p.duckdb");
    let conn = duckdb::Connection::open(&iso_db).expect("opens isolated preview db");
    let val: i64 = conn
        .query_row("SELECT val FROM loaded", [], |row| row.get(0))
        .expect("reads loaded table from isolated preview");
    assert_eq!(val, 42, "isolated preview used the on-disk file");
}

/// Share's plan treats `{{column}}` placeholders inside a `for_each` block as glob patterns:
/// matching local input files travel (with no false missing-file blocker), and per-item fetched
/// outputs on disk are recognised as produced rather than travelling sources when read by a later
/// glob or direct path.
#[test]
fn share_plan_expands_for_each_template_inputs_and_recognises_template_outputs() {
    // 1. A `for_each` step reading author-supplied per-item files (`data/{{quarter}}.zip`).
    let input_dir = protocol(
        "share_for_each_template_inputs",
        "\
name: list_inputs
db: build/p.duckdb
steps:
  - name: unpack_each
    for_each:
      values: [2025q1, 2025q2]
      key: quarter
    steps:
      - name: unpack
        op: archive_extract@1
        with:
          archive: \"data/{{quarter}}.zip\"
          dest: \"build/unpacked/{{quarter}}/\"
          pattern: 'csv$'
  - name: load_all
    sql: models/load_all.sql
",
        &[
            ("data/2025q1.zip", "zip1"),
            ("data/2025q2.zip", "zip2"),
            (
                "models/load_all.sql",
                "CREATE OR REPLACE TABLE all_rows AS SELECT * FROM read_csv('build/unpacked/*/rows.csv');\n",
            ),
        ],
    );
    let input_plan = share_protocol::plan(&input_dir).expect("share plan reads");
    assert_eq!(
        input_plan.blocker(),
        None,
        "matching per-item template inputs and produced template outputs must not block Share: {:?}",
        input_plan.sources
    );
    let input_labels: Vec<&str> = input_plan
        .sources
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert!(
        input_labels.contains(&"data/2025q1.zip") && input_labels.contains(&"data/2025q2.zip"),
        "expected both per-item input zips to travel: {input_labels:?}"
    );

    // 2. A `for_each` step fetching to `build/prices/{{ticker}}.csv` with fetched files already
    //    on disk and a later SQL step reading `build/prices/*.csv` and `build/prices/AAPL.csv`.
    let output_dir = protocol(
        "share_for_each_template_outputs",
        "\
name: list_outputs
db: build/p.duckdb
steps:
  - name: fetch_each
    for_each:
      values: [AAPL, MSFT]
      key: ticker
    steps:
      - name: fetch
        op: http_fetch@1
        with:
          url: \"https://example.org/{{ticker}}.csv\"
          out: \"build/prices/{{ticker}}.csv\"
  - name: load_prices
    sql: models/load_prices.sql
  - name: load_aapl
    sql: models/load_aapl.sql
",
        &[
            ("build/prices/AAPL.csv", "p\n100\n"),
            ("build/prices/MSFT.csv", "p\n200\n"),
            (
                "models/load_prices.sql",
                "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('build/prices/*.csv');\n",
            ),
            (
                "models/load_aapl.sql",
                "CREATE OR REPLACE TABLE aapl AS SELECT * FROM read_csv('build/prices/AAPL.csv');\n",
            ),
        ],
    );
    let output_plan = share_protocol::plan(&output_dir).expect("share plan reads");
    assert_eq!(
        output_plan.blocker(),
        None,
        "fetched per-item outputs must not block Share: {:?}",
        output_plan.sources
    );
    let output_labels: Vec<&str> = output_plan
        .sources
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert!(
        !output_labels
            .iter()
            .any(|l| l.contains("AAPL.csv") || l.contains("MSFT.csv")),
        "per-item fetched files on disk must be recognised as produced, not travelling sources: {output_labels:?}"
    );

    // 3. A `for_each` SQL step reading per-item input CSVs (`data/{{ticker}}.csv`) and writing
    //    per-item output CSVs (`build/companies/{{ticker}}.csv`) read later by name and by glob.
    let sql_dir = protocol(
        "share_for_each_sql_templates",
        "\
name: list_sql
db: build/p.duckdb
steps:
  - name: transform_each
    for_each:
      values: [AAPL, MSFT]
      key: ticker
    steps:
      - name: copy_item
        sql: models/copy_item.sql
  - name: load_glob
    sql: models/load_glob.sql
  - name: load_direct
    sql: models/load_direct.sql
",
        &[
            ("data/AAPL.csv", "p\n100\n"),
            ("data/MSFT.csv", "p\n200\n"),
            ("build/companies/AAPL.csv", "p\n100\n"),
            ("build/companies/MSFT.csv", "p\n200\n"),
            (
                "models/copy_item.sql",
                "COPY (SELECT * FROM read_csv('data/{{ticker}}.csv')) TO 'build/companies/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
            ),
            (
                "models/load_glob.sql",
                "CREATE OR REPLACE TABLE all_co AS SELECT * FROM read_csv('build/companies/*.csv');\n",
            ),
            (
                "models/load_direct.sql",
                "CREATE OR REPLACE TABLE aapl_co AS SELECT * FROM read_csv('build/companies/AAPL.csv');\n",
            ),
        ],
    );
    let sql_plan = share_protocol::plan(&sql_dir).expect("share plan reads for_each SQL");
    assert_eq!(
        sql_plan.blocker(),
        None,
        "for_each SQL template inputs and outputs must not block Share: {:?}",
        sql_plan.sources
    );
    let sql_labels: Vec<&str> = sql_plan.sources.iter().map(|s| s.label.as_str()).collect();
    assert!(
        sql_labels.contains(&"data/AAPL.csv") && sql_labels.contains(&"data/MSFT.csv"),
        "expected per-item SQL input CSVs to travel: {sql_labels:?}"
    );
    assert!(
        !sql_labels.iter().any(|l| l.contains("build/companies")),
        "per-item SQL output CSVs must be recognised as produced, not travelling sources: {sql_labels:?}"
    );

    // 4. Inline `for_each.values` holding nested relative paths (`read_csv('{{path}}')`):
    //    substitutes each concrete value instead of turning `{{path}}` into a top-level `*`.
    let nested_dir = protocol(
        "share_for_each_nested_path_values",
        "\
name: for_each_nested_paths
db: build/p.duckdb
steps:
  - name: each_file
    for_each:
      values: [data/a.csv, data/b.csv]
      key: path
    steps:
      - name: read_item
        sql: models/read_item.sql
",
        &[
            ("data/a.csv", "v\n1\n"),
            ("data/b.csv", "v\n2\n"),
            (
                "models/read_item.sql",
                "CREATE OR REPLACE TABLE item_rows AS SELECT * FROM read_csv('{{path}}');\n",
            ),
        ],
    );
    let nested_plan = share_protocol::plan(&nested_dir).expect("share plan reads nested values");
    assert_eq!(
        nested_plan.blocker(),
        None,
        "inline path values must resolve cleanly: {:?}",
        nested_plan.sources
    );
    let nested_labels: Vec<&str> = nested_plan
        .sources
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert!(
        nested_labels.contains(&"data/a.csv") && nested_labels.contains(&"data/b.csv"),
        "expected both concrete inline paths as sources: {nested_labels:?}"
    );
    assert!(
        !nested_labels.iter().any(|l| l.contains("arcform.yaml")),
        "must not expand bare placeholder across top-level files: {nested_labels:?}"
    );

    // 5. Bare placeholder source backed by a file (not inline values): refused instead of
    //    expanding `*` against unrelated top-level files like `arcform.yaml`.
    let bare_dir = protocol(
        "share_for_each_bare_placeholder_refused",
        "\
name: for_each_bare_refused
db: build/p.duckdb
steps:
  - name: each_file
    for_each:
      file: paths.txt
      key: path
    steps:
      - name: read_item
        sql: models/read_item.sql
",
        &[
            ("paths.txt", "data/a.csv\n"),
            ("data/a.csv", "v\n1\n"),
            (
                "models/read_item.sql",
                "CREATE OR REPLACE TABLE item_rows AS SELECT * FROM read_csv('{{path}}');\n",
            ),
        ],
    );
    let bare_plan = share_protocol::plan(&bare_dir).expect("share plan reads bare placeholder");
    let blocker = bare_plan
        .blocker()
        .expect("bare placeholder without inline values must block Share");
    assert!(
        blocker.contains("bare placeholder"),
        "expected bare-placeholder refusal, got: {blocker}"
    );

    // 6. Sibling seed file beside inline `for_each.values` outputs: `data/sectors.csv` still
    //    travels while produced `data/AAPL.csv` and `data/MSFT.csv` do not.
    let sibling_dir = protocol(
        "share_for_each_inline_output_keeps_sibling_seed",
        "\
name: for_each_sibling_seed
db: build/p.duckdb
steps:
  - name: fetch_tickers
    for_each:
      values: [AAPL, MSFT]
      key: ticker
    steps:
      - name: fetch_one
        op: http_fetch@1
        with:
          url: \"https://example.org/{{ticker}}.csv\"
          out: \"data/{{ticker}}.csv\"
  - name: load_all
    sql: models/load_all.sql
",
        &[
            ("data/AAPL.csv", "p\n100\n"),
            ("data/MSFT.csv", "p\n200\n"),
            ("data/sectors.csv", "ticker,sector\nAAPL,Tech\n"),
            (
                "models/load_all.sql",
                "CREATE OR REPLACE TABLE combined AS\n\
                 SELECT * FROM read_csv('data/sectors.csv')\n\
                 UNION ALL SELECT * FROM read_csv('data/*.csv');\n",
            ),
        ],
    );
    let sibling_plan =
        share_protocol::plan(&sibling_dir).expect("share plan reads inline outputs with sibling");
    assert_eq!(
        sibling_plan.blocker(),
        None,
        "inline outputs plus sibling seed must not block Share: {:?}",
        sibling_plan.sources
    );
    let sibling_labels: Vec<&str> = sibling_plan
        .sources
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert!(
        sibling_labels.contains(&"data/sectors.csv"),
        "sibling seed file beside inline for_each outputs must travel: {sibling_labels:?}"
    );
    assert!(
        !sibling_labels.contains(&"data/AAPL.csv") && !sibling_labels.contains(&"data/MSFT.csv"),
        "produced inline for_each outputs must not travel as sources: {sibling_labels:?}"
    );

    // 7. Two `for_each` blocks with different inline `values:` sharing one SQL template file:
    //    both blocks' inputs travel and both blocks' outputs are recognised as produced.
    let shared_sql_dir = protocol(
        "share_for_each_two_blocks_shared_sql",
        "\
name: for_each_shared_sql
db: build/p.duckdb
steps:
  - name: us
    for_each:
      values: [AAPL]
      key: ticker
    steps:
      - name: export_us
        sql: models/export.sql
  - name: uk
    for_each:
      values: [VOD]
      key: ticker
    steps:
      - name: export_uk
        sql: models/export.sql
  - name: load_uk
    sql: models/load_uk.sql
",
        &[
            ("data/AAPL.csv", "p\n100\n"),
            ("data/VOD.csv", "p\n200\n"),
            ("build/VOD.csv", "p\n200\n"),
            (
                "models/export.sql",
                "COPY (SELECT * FROM read_csv('data/{{ticker}}.csv')) TO 'build/{{ticker}}.csv' (HEADER, FORMAT CSV);\n",
            ),
            (
                "models/load_uk.sql",
                "CREATE OR REPLACE TABLE uk_co AS SELECT * FROM read_csv('build/VOD.csv');\n",
            ),
        ],
    );
    let shared_plan =
        share_protocol::plan(&shared_sql_dir).expect("share plan reads shared template SQL");
    assert_eq!(
        shared_plan.blocker(),
        None,
        "shared SQL template across two for_each blocks must not block Share: {:?}",
        shared_plan.sources
    );
    let shared_labels: Vec<&str> = shared_plan
        .sources
        .iter()
        .map(|s| s.label.as_str())
        .collect();
    assert!(
        shared_labels.contains(&"data/AAPL.csv") && shared_labels.contains(&"data/VOD.csv"),
        "inputs from both for_each blocks sharing one SQL file must travel: {shared_labels:?}"
    );
    assert!(
        !shared_labels.iter().any(|l| l.contains("build/VOD.csv")),
        "output produced by second for_each block must not appear as a source: {shared_labels:?}"
    );

    // 8. Outside templated path with inline `for_each.values` (existing files outside the
    //    Protocol folder): refused as a blocker with an empty `to_bring_in` list, because
    //    `bring_in` cannot rewrite a `{{ticker}}` template literal.
    let outside_root = scratch()
        .join("work")
        .join("share_for_each_outside_inline_template");
    let _ = std::fs::remove_dir_all(&outside_root);
    let external_dir = outside_root.join("external_prices");
    std::fs::create_dir_all(&external_dir).expect("external dir");
    std::fs::write(external_dir.join("AAPL.csv"), "p\n100\n").expect("write external AAPL");
    std::fs::write(external_dir.join("MSFT.csv"), "p\n200\n").expect("write external MSFT");
    let proto_dir = outside_root.join("protocol");
    std::fs::create_dir_all(proto_dir.join("models")).expect("proto models dir");
    std::fs::write(
        proto_dir.join("arcform.yaml"),
        "\
name: for_each_outside_template
db: build/p.duckdb
steps:
  - name: each_ticker
    for_each:
      values: [AAPL, MSFT]
      key: ticker
    steps:
      - name: read_ext
        sql: models/read_ext.sql
",
    )
    .expect("write manifest");
    std::fs::write(
        proto_dir.join("models/read_ext.sql"),
        "CREATE OR REPLACE TABLE ext_rows AS SELECT * FROM read_csv('../external_prices/{{ticker}}.csv');\n",
    )
    .expect("write sql");
    let outside_plan = share_protocol::plan(&proto_dir).expect("share plan reads outside template");
    let outside_blocker = outside_plan
        .blocker()
        .expect("outside inline template must block Share");
    assert!(
        outside_blocker.contains("outside the Protocol's folder"),
        "expected outside-folder blocker, got: {outside_blocker}"
    );
    assert!(
        outside_plan.to_bring_in().is_empty(),
        "outside inline template must not offer unrewritable bring-in entries: {:?}",
        outside_plan.to_bring_in()
    );
}

/// A SQL step inside a block opens read-only in `StepPane` (since `arc sql rewrite` refuses
/// steps inside blocks) and records its enclosing block so the top bar explains where to edit it.
#[test]
fn inner_block_sql_step_opens_read_only_in_step_pane() {
    let dir = protocol(
        "step_pane_inner_read_only",
        "\
name: block_sql_ro
db: build/p.duckdb
steps:
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: make_t
        sql: models/make_t.sql
  - name: top_step
    sql: models/top_step.sql
",
        &[
            (
                "models/make_t.sql",
                "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n",
            ),
            (
                "models/top_step.sql",
                "CREATE OR REPLACE TABLE top_t AS SELECT * FROM t;\n",
            ),
        ],
    );
    let mut win = open_window(&dir);
    let click_step = |win: &mut scenes::Window, step: &str| {
        let row = win
            .app
            .spine_rows()
            .iter()
            .find(|r| r.matches_step(step))
            .cloned()
            .unwrap_or_else(|| panic!("no spine row for {step}"));
        let target = row.step_rect.unwrap_or(row.rect);
        win.click(target.center());
        win.settle();
    };
    click_step(&mut win, "make_t");
    let inner_buf = win
        .app
        .step_sql_buffer("make_t")
        .expect("inner step buffer loaded");
    assert!(
        !inner_buf.writable,
        "SQL step inside a block must open read-only"
    );
    assert_eq!(inner_buf.in_block.as_deref(), Some("gate"));

    // A top-level SQL step in the same Protocol remains writable.
    click_step(&mut win, "top_step");
    let top_buf = win
        .app
        .step_sql_buffer("top_step")
        .expect("top-level step buffer loaded");
    assert!(top_buf.writable, "top-level SQL step remains writable");
    assert_eq!(top_buf.in_block, None);
}

/// Trying to open Edit step on a file-writing step inside a block refuses before opening a form
/// and names the enclosing block.
#[test]
fn editing_a_sink_step_inside_a_block_refuses_before_opening_a_form() {
    let dir = protocol(
        "edit_sink_in_block",
        "\
name: block_sink_edit
db: build/p.duckdb
steps:
  - name: seed
    sql: models/seed.sql
  - name: gate
    only_if: \"SELECT true\"
    steps:
      - name: export_rows
        sql: models/export_rows.sql
",
        &[
            (
                "models/seed.sql",
                "CREATE OR REPLACE TABLE seed AS SELECT 1 AS id;\n",
            ),
            (
                "models/export_rows.sql",
                "-- generated: arc 0.3.0\n-- operation: {\"operation\":\"write-file\",\"values\":{\"table\":\"seed\",\"path\":\"exports/seed.csv\"}}\nCOPY (SELECT * FROM seed) TO 'exports/seed.csv' (HEADER, FORMAT CSV);\n",
            ),
        ],
    );
    let mut win = open_window(&dir);
    let ctx = win.ctx.clone();
    let started = win.app.start_edit_sink_step("export_rows", &ctx);
    assert!(!started, "must refuse editing a sink step inside a block");
    assert!(
        win.app.open_overlay().is_none(),
        "must not open a form when refusing an inner sink edit"
    );
    let status = win
        .app
        .operation_said()
        .expect("refusal written to operation status band");
    assert!(
        status.contains("gate") && status.contains("arcform.yaml"),
        "refusal should name the enclosing block and manifest: {status}"
    );
}

/// A hand-written `b6/1` run log is adopted, with a step skipped by `condition_no`
/// (or `upstream_skipped`) read as not run rather than up to date; and editing an
/// inner step's SQL on disk marks the run out of date.
#[test]
fn b6_log_is_adopted_condition_no_is_not_up_to_date_and_inner_sql_edit_marks_stale() {
    let prices_sql = "CREATE OR REPLACE TABLE prices AS SELECT 1 AS p;\n";
    let report_sql = "CREATE OR REPLACE TABLE report AS SELECT * FROM prices;\n";
    let manifest_text = "name: cond_run\ndb: build/p.duckdb\nsteps:\n  - name: if_prices\n    only_if: \"SELECT true\"\n    steps:\n      - name: prices\n        sql: models/prices.sql\n  - name: report\n    sql: models/report.sql\n";
    let dir = protocol(
        "b6_adopt_and_stale",
        manifest_text,
        &[
            ("models/prices.sql", prices_sql),
            ("models/report.sql", report_sql),
        ],
    );
    let manifest_sha = format!("{:x}", Sha256::digest(manifest_text.as_bytes()));
    let runs_dir = dir.join("build/.arcform/runs");
    std::fs::create_dir_all(&runs_dir).expect("runs dir");

    // 1. Hand-written b6/1 run log where `if_prices` evaluated to false.
    let skipped_log = serde_json::json!({
        "contract_version": "b6/1",
        "run": {
            "run_id": "20261228-000001",
            "protocol": {
                "name": "cond_run",
                "manifest_sha256": manifest_sha
            },
            "outcome": "success",
            "checks": { "passed": 0, "warned": 0, "failed": 0, "not_run": 0 }
        },
        "assets": [
            {
                "id": "table:prices",
                "kind": "table",
                "name": "prices",
                "produced_by": "prices",
                "consumed_by": ["report"],
                "from_earlier_run": "2026-12-27T10:00:00Z"
            },
            {
                "id": "table:report",
                "kind": "table",
                "name": "report",
                "produced_by": "report",
                "consumed_by": []
            }
        ],
        "steps": [
            {
                "name": "if_prices",
                "kind": "block",
                "status": { "state": "success" },
                "block_info": {
                    "condition": { "sql_text": "SELECT true", "answer": false }
                }
            },
            {
                "name": "prices",
                "kind": "sql",
                "block": "if_prices",
                "sql": { "model_path": "models/prices.sql", "sql_text": prices_sql },
                "status": { "state": "skipped", "skip_reason": "condition_no" }
            },
            {
                "name": "report",
                "kind": "sql",
                "sql": { "model_path": "models/report.sql", "sql_text": report_sql },
                "status": { "state": "skipped", "skip_reason": "upstream_skipped" }
            }
        ]
    });
    std::fs::write(
        runs_dir.join("20261228-000001.json"),
        serde_json::to_string_pretty(&skipped_log).unwrap(),
    )
    .expect("write b6 log");

    let inputs =
        load_protocol_through_arc(&dir, brightfield_shell::run::reading_duckdb().as_deref())
            .expect("loads with b6 log");
    assert!(inputs.run.is_some(), "b6/1 run log must be adopted");
    let prices_view = inputs.steps.get("prices").expect("prices step recorded");
    assert_eq!(
        prices_view.skip_reason_kind(),
        Some(SkipReason::ConditionNo)
    );
    let report_view = inputs.steps.get("report").expect("report step recorded");
    assert_eq!(
        report_view.skip_reason_kind(),
        Some(SkipReason::UpstreamSkipped)
    );

    let model = ProtocolModel::new(inputs, Flow::Vertical);
    assert_eq!(
        model.step_run_state("prices"),
        RunState::NeverRun,
        "condition_no must read as not run, never up to date"
    );
    assert_eq!(
        model.step_run_state("report"),
        RunState::NeverRun,
        "upstream_skipped must read as not run, never up to date"
    );
    for row in model.sheet().rows() {
        if row.name == "prices" || row.name == "report" {
            assert_ne!(
                row.status,
                brightfield_protocol::UP_TO_DATE,
                "{} must not read up to date",
                row.name
            );
        }
    }

    // 2. Write a newer b6/1 run log where `prices` succeeded, verify Fresh, then edit inner SQL.
    let ok_log = serde_json::json!({
        "contract_version": "b6/1",
        "run": {
            "run_id": "20261228-000002",
            "protocol": {
                "name": "cond_run",
                "manifest_sha256": manifest_sha
            },
            "started_at": "2026-12-28T00:00:00Z",
            "finished_at": "2026-12-28T00:00:01Z",
            "outcome": "success"
        },
        "assets": [
            {
                "id": "table:prices",
                "kind": "table",
                "name": "prices",
                "produced_by": "prices",
                "consumed_by": ["report"]
            },
            {
                "id": "table:report",
                "kind": "table",
                "name": "report",
                "produced_by": "report",
                "consumed_by": []
            }
        ],
        "steps": [
            {
                "name": "if_prices",
                "kind": "block",
                "status": { "state": "success" },
                "block_info": {
                    "condition": { "sql_text": "SELECT true", "answer": true }
                }
            },
            {
                "name": "prices",
                "kind": "sql",
                "block": "if_prices",
                "sql": { "model_path": "models/prices.sql", "sql_text": prices_sql },
                "status": { "state": "success" }
            },
            {
                "name": "report",
                "kind": "sql",
                "sql": { "model_path": "models/report.sql", "sql_text": report_sql },
                "status": { "state": "success" }
            }
        ]
    });
    std::fs::write(
        runs_dir.join("20261228-000002.json"),
        serde_json::to_string_pretty(&ok_log).unwrap(),
    )
    .expect("write ok b6 log");

    let fresh_inputs =
        load_protocol_through_arc(&dir, brightfield_shell::run::reading_duckdb().as_deref())
            .expect("loads ok b6 log");
    let fresh_model = ProtocolModel::new(fresh_inputs, Flow::Vertical);
    assert_eq!(fresh_model.step_run_state("prices"), RunState::Fresh);
    assert_eq!(fresh_model.step_run_state("report"), RunState::Fresh);

    // Before editing the inner step's SQL, Share sees the run as fresh (Save is available).
    let mut win = open_window(&dir);
    win.choose(brightfield_shell::window::SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));
    let fresh_drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew before edit")
        .clone();
    assert_eq!(
        fresh_drawn.save_unavailable, None,
        "fresh b6/1 run lets Share save before the inner SQL is edited"
    );
    win.press("escape");

    // Edit the inner step's SQL on disk -> both Share's disk check and `load_model_sources` +
    // `mark_stale_edits` detect the inner step edit and mark the run out of date.
    std::fs::write(
        dir.join("models/prices.sql"),
        "CREATE OR REPLACE TABLE prices AS SELECT 2 AS p;\n",
    )
    .expect("edit inner sql");

    win.choose(brightfield_shell::window::SHARE_PROTOCOL);
    assert_eq!(win.app.open_overlay(), Some("share-protocol"));
    let stale_drawn = win
        .app
        .share_dialog_drawn()
        .expect("share dialog drew after edit")
        .clone();
    assert_eq!(
        stale_drawn.save_unavailable.as_deref(),
        Some("Run the Protocol to share it."),
        "editing an inner step's SQL on disk marks the run out of date for Share"
    );

    let manifest = Manifest::load(&dir).expect("manifest loads");
    let disk_sql: std::collections::BTreeMap<String, String> =
        brightfield_protocol::graph::load_model_sources(&manifest, &dir)
            .into_iter()
            .filter_map(|(k, v)| v.ok().map(|s| (k, s)))
            .collect();
    assert!(
        disk_sql.contains_key("prices"),
        "load_model_sources must include inner steps"
    );
    let mut stale_inputs =
        load_protocol_through_arc(&dir, brightfield_shell::run::reading_duckdb().as_deref())
            .expect("reloads after inner SQL edit");
    stale_inputs.mark_stale_edits(&disk_sql);
    let stale_model = ProtocolModel::new(stale_inputs, Flow::Vertical);
    assert_eq!(
        stale_model.step_run_state("prices"),
        RunState::StaleOwnEdit,
        "editing an inner step's SQL marks it out of date"
    );
    assert_eq!(
        stale_model.step_run_state("report"),
        RunState::StaleUpstream,
        "downstream step of an edited inner step is dragged stale"
    );
}

/// Two conditional blocks making the same table do not raise `SecondCreator`.
#[test]
fn two_conditional_blocks_creating_one_table_carry_no_second_creator_mark() {
    let dir = protocol(
        "two_cond_creators",
        "name: branches\nengine: duckdb\nsteps:\n  - name: from_api\n    only_if: \"SELECT true\"\n    steps:\n      - name: make_api\n        sql: models/make_api.sql\n  - name: from_file\n    only_if: \"SELECT false\"\n    steps:\n      - name: make_file\n        sql: models/make_file.sql\n",
        &[
            (
                "models/make_api.sql",
                "CREATE OR REPLACE TABLE t AS SELECT 1 AS id;\n",
            ),
            (
                "models/make_file.sql",
                "CREATE OR REPLACE TABLE t AS SELECT 2 AS id;\n",
            ),
        ],
    );
    let manifest = Manifest::load(&dir).expect("loads");
    let reading =
        arc::spec::read_protocol(&dir, &arc::spec::ReadOptions::default()).expect("arc reads");
    let marks = brightfield_protocol::marks::step_marks_for(&reading, Some(&manifest));
    assert!(
        marks.is_empty(),
        "two distinct conditional blocks making one table must not raise SecondCreator: {marks:?}"
    );
}

// ---------------------------------------------------------------------------
// Guard (`every_read_of_the_top_level_list_says_why`): each read of
// `top_level_steps` / `top_level_steps_mut` in `crates/*/src` explains why with
// a `// top level: ` comment on its line or one of the three above.
// ---------------------------------------------------------------------------

const TOP_LEVEL_WHY: &str = "// top level: ";

fn opens_tests(lines: &[&str], at: usize) -> bool {
    let line = lines[at].trim();
    (line.starts_with("#[cfg(test)]") || line.starts_with("#[cfg(all(test"))
        && lines
            .get(at + 1)
            .is_some_and(|next| next.trim_start().starts_with("mod "))
}

fn unexplained_reads(file: &str, source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let tests_start = (0..lines.len())
        .position(|at| opens_tests(&lines, at))
        .unwrap_or(lines.len());
    let is_read = |line: &str| {
        let code = line.trim_start();
        if code.starts_with("//") {
            return false;
        }
        ["top_level_steps(", "top_level_steps_mut("]
            .iter()
            .any(|call| {
                code.match_indices(call)
                    .any(|(at, _)| !code[..at].trim_end().ends_with("fn"))
            })
    };
    (0..tests_start)
        .filter(|at| is_read(lines[*at]))
        .filter(|at| {
            !lines[at.saturating_sub(3)..=*at]
                .iter()
                .any(|line| line.contains(TOP_LEVEL_WHY))
        })
        .map(|at| format!("{file}:{}", at + 1))
        .collect()
}

fn test_modules(path: &Path, source: &str) -> Vec<PathBuf> {
    let lines: Vec<&str> = source.lines().collect();
    let stem = path.file_stem().unwrap().to_string_lossy();
    let folder = if ["mod", "lib", "main"].contains(&stem.as_ref()) {
        path.parent().unwrap().to_path_buf()
    } else {
        path.with_extension("")
    };
    (0..lines.len())
        .filter(|at| opens_tests(&lines, *at))
        .filter_map(|at| {
            lines[at + 1]
                .trim()
                .strip_prefix("mod ")?
                .strip_suffix(';')
                .map(str::trim)
        })
        .flat_map(|name| [folder.join(format!("{name}.rs")), folder.join(name)])
        .collect()
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn the_guard_catches_an_unexplained_read() {
    let one_line_bad = "fn f(m: &Manifest) { let _ = m.top_level_steps(); }\n";
    assert_eq!(unexplained_reads("a.rs", one_line_bad), vec!["a.rs:1"]);

    let one_line_ok =
        "// top level: inspects flat shape\nfn f(m: &Manifest) { let _ = m.top_level_steps(); }\n";
    assert!(unexplained_reads("a.rs", one_line_ok).is_empty());

    let split_bad =
        "fn f(m: &Manifest) {\n    let _ = m\n        .top_level_steps()\n        .len();\n}\n";
    assert_eq!(unexplained_reads("b.rs", split_bad), vec!["b.rs:3"]);

    let split_ok = "fn f(m: &Manifest) {\n    // top level: inspects flat shape\n    let _ = m\n        .top_level_steps()\n        .len();\n}\n";
    assert!(unexplained_reads("b.rs", split_ok).is_empty());
}

#[test]
fn every_read_of_the_top_level_list_says_why() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let crates_dir = workspace_root.join("crates");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates_dir)
        .expect("crates dir")
        .flatten()
    {
        let src = entry.path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    files.sort();
    assert!(
        files.len() > 50,
        "workspace crate sources not found under {}",
        crates_dir.display()
    );
    let sources: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|path| {
            let source = std::fs::read_to_string(&path).unwrap();
            (path, source)
        })
        .collect();
    let tests: Vec<PathBuf> = sources
        .iter()
        .flat_map(|(path, source)| test_modules(path, source))
        .collect();
    let mut unexplained = Vec::new();
    for (path, source) in &sources {
        if tests.iter().any(|test| path.starts_with(test)) {
            continue;
        }
        let rel = path
            .strip_prefix(workspace_root)
            .unwrap()
            .display()
            .to_string();
        unexplained.extend(unexplained_reads(&rel, source));
    }
    assert!(
        unexplained.is_empty(),
        "reads of `top_level_steps` / `top_level_steps_mut` without a `{TOP_LEVEL_WHY}` comment:\n{}",
        unexplained.join("\n")
    );
}
