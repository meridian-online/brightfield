//! **Previews never reach a database server or write to a database.**
//!
//! Opening a Protocol, adding a source, or moving to an unrun table runs the
//! Protocol as a preview. A preview leaves out every server connection and
//! every step or hook that reaches one or writes to any database (local SQLite
//! and DuckDB files included), marks kept local connections read-only, and
//! checks whether secrets are needed against the manifest that is left.

use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use brightfield_shell::own_files;
use brightfield_shell::preview_writes;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::Boot;
use sha2::{Digest, Sha256};

use crate::support::harness::runner;
use crate::support::scenes;

/// A local TCP listener that counts accepted connections and closes each
/// straight away. No database protocol is spoken; each connection increments
/// `hits`.
struct CountingServer {
    port: u16,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl CountingServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("local addr").port();
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("counting-db-server".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if !stop_bg.load(Ordering::Relaxed) {
                                hits_bg.fetch_add(1, Ordering::SeqCst);
                            }
                            drop(stream);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            })
            .expect("spawn counting server");
        Self {
            port,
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
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// A fresh Protocol folder under the suite's scratch root. Validates that
/// `arc::spec::Manifest::load` accepts the written manifest so no test can pass
/// or fail vacuously on a YAML typo.
fn protocol_dir(stem: &str, manifest: &str, files: &[(&str, &str)]) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch().join("input").join(format!(
        "preview-conn-{stem}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).expect("create models dir");
    std::fs::write(dir.join("arcform.yaml"), manifest).expect("write manifest");
    for (rel, text) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(&path, text).expect("write model file");
    }
    arc::spec::Manifest::load(&dir)
        .unwrap_or_else(|e| panic!("fixture {stem} manifest must load: {e}\n{manifest}"));
    dir
}

fn sha256_file(path: &Path) -> String {
    let bytes = std::fs::read(path).expect("read file for sha256");
    let digest = Sha256::digest(&bytes);
    format!("{digest:x}")
}

fn query_i64(db: &Path, sql: &str) -> Option<i64> {
    let conn = duckdb::Connection::open(db).ok()?;
    conn.query_row(sql, [], |row| row.get(0)).ok()
}

fn make_sqlite_db(path: &Path, setup_sql: &str) {
    let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
    let escaped = path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "INSTALL sqlite; LOAD sqlite; ATTACH '{escaped}' AS sq (TYPE sqlite); {setup_sql} DETACH sq;"
    ))
    .expect("create sqlite database");
}

fn make_duckdb_file(path: &Path, setup_sql: &str) {
    let conn = duckdb::Connection::open(path).expect("open duckdb file");
    conn.execute_batch(setup_sql).expect("populate duckdb file");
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

fn draws(win: &scenes::Window, needle: &str) -> bool {
    win.drawn.iter().any(|(_, t)| t.contains(needle))
}

const PATIENCE: Duration = Duration::from_secs(180);

fn until(win: &mut scenes::Window, what: &str, done: impl Fn(&scenes::Window) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(win) {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen inside {PATIENCE:?}: drew {:?}; said {}",
            win.drawn.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            win.said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.settle();
    }
}

#[test]
fn opening_a_protocol_contacts_no_server() {
    let server = CountingServer::start();
    let port = server.port;
    let manifest = format!(
        r#"name: shop_preview
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
    read_only: false
hooks:
  on_init:
    name: warm_shop
    sql: models/hook_shop.sql
steps:
  - name: local_ok
    sql: models/local_ok.sql
  - name: pull_orders
    connection: shop_db
    sql: models/pull_orders.sql
  - name: sql_reads_shop
    sql: models/sql_reads_shop.sql
  - name: sql_writes_shop
    sql: models/sql_writes_shop.sql
  - name: op_reads_shop
    op: standardise_contact@1
    with:
      input: shop_db.contacts
      output: clean_contacts
      name_column: full_name
  - name: check_shop
    connection: shop_db
    check: models/check_shop.sql
    risk: "orders missing in shop_db"
"#
    );
    let dir = protocol_dir(
        "contacts-no-server",
        &manifest,
        &[
            (
                "models/hook_shop.sql",
                "SELECT count(*) FROM shop_db.public.orders;\n",
            ),
            (
                "models/local_ok.sql",
                "CREATE OR REPLACE TABLE local_ok AS SELECT 42 AS n;\n",
            ),
            (
                "models/pull_orders.sql",
                "CREATE TABLE orders AS SELECT id FROM public.orders;\n",
            ),
            (
                "models/sql_reads_shop.sql",
                "CREATE OR REPLACE TABLE from_shop AS SELECT * FROM shop_db.public.orders;\n",
            ),
            (
                "models/sql_writes_shop.sql",
                "CREATE TABLE shop_db.public.out AS SELECT * FROM local_ok;\n",
            ),
            (
                "models/check_shop.sql",
                "SELECT 1 FROM public.orders WHERE id IS NULL;\n",
            ),
        ],
    );

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "preview should succeed on local steps without contacting server: {}",
        finished.log
    );
    assert_eq!(server.hits(), 0, "preview must never contact the server");
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT n FROM local_ok"),
        Some(42),
        "local step still ran in preview"
    );

    // A Protocol whose top-level engine: is a server also contacts no server.
    let engine_manifest = format!(
        r#"name: pg_engine
engine: postgres
db: local.duckdb
connections:
  postgres:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
steps:
  - name: pull_all
    sql: models/pull_all.sql
"#
    );
    let engine_dir = protocol_dir(
        "engine-server",
        &engine_manifest,
        &[("models/pull_all.sql", "SELECT 1 AS n;\n")],
    );
    let engine_finished = preview_writes::run(&engine_dir, &runner());
    assert!(
        engine_finished.succeeded,
        "server-engine preview should finish without contacting server: {}",
        engine_finished.log
    );
    assert_eq!(
        server.hits(),
        0,
        "server-engine preview must never contact the server"
    );
}

#[test]
fn sql_arc_cannot_read_contacts_no_server() {
    let server = CountingServer::start();
    let port = server.port;
    let manifest = format!(
        r#"name: sneaky_sql
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
steps:
  - name: sneaky
    sql: models/sneaky.sql
"#
    );
    let dir = protocol_dir(
        "unread-sql",
        &manifest,
        &[(
            "models/sneaky.sql",
            "CREATE OR REPLACE TABLE sneaky AS SELECT * FROM query('SELECT * FROM shop' || '_db.public.t');\n",
        )],
    );

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        !finished.succeeded,
        "step naming a stripped server through query() should fail to find shop_db"
    );
    assert_eq!(
        server.hits(),
        0,
        "server connection must be absent from the preview manifest so zero connections occur"
    );
}

#[test]
fn a_preview_writes_nothing_to_a_local_database() {
    let manifest = r#"name: local_write
engine: duckdb
db: local.duckdb
connections:
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
steps:
  - name: local_source
    sql: models/local_source.sql
  - name: push_summary
    sql: models/push_summary.sql
"#;
    let dir = protocol_dir(
        "local-sqlite-write",
        manifest,
        &[
            (
                "models/local_source.sql",
                "CREATE OR REPLACE TABLE local_items AS SELECT 1 AS id UNION ALL SELECT 2 AS id;\n",
            ),
            (
                "models/push_summary.sql",
                "CREATE TABLE app.summary AS SELECT count(*) AS n FROM local_items;\n",
            ),
        ],
    );
    let sqlite_path = dir.join("app.sqlite");
    make_sqlite_db(
        &sqlite_path,
        "CREATE TABLE sq.items (id INTEGER); INSERT INTO sq.items VALUES (1), (2);",
    );
    let before = sha256_file(&sqlite_path);

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "preview should run local_source while skipping the write to app.summary: {}",
        finished.log
    );
    assert_eq!(
        query_i64(
            &dir.join("local.duckdb"),
            "SELECT count(*) FROM local_items"
        ),
        Some(2),
        "local step still ran in preview"
    );
    assert_eq!(
        sha256_file(&sqlite_path),
        before,
        "preview must leave the local SQLite database byte-identical"
    );

    // Even SQL that writes via a dynamic call (not caught by `written_to`)
    // cannot modify the file because `without_servers` marks local connections
    // read-only.
    let sneaky_dir = protocol_dir(
        "local-sqlite-sneaky-write",
        r#"name: local_sneaky_write
engine: duckdb
db: local.duckdb
connections:
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
steps:
  - name: sneaky_write
    sql: models/sneaky_write.sql
"#,
        &[(
            "models/sneaky_write.sql",
            "CALL sqlite_execute('app', 'CREATE TABLE evil (id INTEGER)');\n",
        )],
    );
    let sneaky_sqlite = sneaky_dir.join("app.sqlite");
    make_sqlite_db(
        &sneaky_sqlite,
        "CREATE TABLE sq.items (id INTEGER); INSERT INTO sq.items VALUES (1), (2);",
    );
    let sneaky_before = sha256_file(&sneaky_sqlite);
    let sneaky_finished = preview_writes::run(&sneaky_dir, &runner());
    assert_eq!(
        sha256_file(&sneaky_sqlite),
        sneaky_before,
        "read-only attachment must keep the local SQLite database byte-identical"
    );
    assert!(
        !sneaky_finished.succeeded,
        "sqlite_execute write against a read-only preview SQLite connection must fail: {}",
        sneaky_finished.log
    );
}

#[test]
fn steps_after_a_server_step_preview_over_landed_rows() {
    let server = CountingServer::start();
    let port = server.port;
    let manifest = format!(
        r#"name: landed_downstream
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
steps:
  - name: pull_orders
    connection: shop_db
    sql: models/pull_orders.sql
    produces:
      - orders
  - name: totals
    sql: models/totals.sql
    produces:
      - order_totals
"#
    );
    let dir = protocol_dir(
        "landed-rows",
        &manifest,
        &[
            (
                "models/pull_orders.sql",
                "CREATE TABLE orders AS SELECT id, amount FROM public.orders;\n",
            ),
            (
                "models/totals.sql",
                "CREATE OR REPLACE TABLE order_totals AS SELECT sum(amount) AS total FROM orders;\n",
            ),
        ],
    );
    // Simulate rows already landed in local.duckdb by an earlier Run.
    make_duckdb_file(
        &dir.join("local.duckdb"),
        "CREATE TABLE orders (id INTEGER, amount INTEGER); \
         INSERT INTO orders VALUES (1, 100), (2, 250);",
    );

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "downstream step should preview over landed rows: {}",
        finished.log
    );
    assert_eq!(server.hits(), 0, "preview must not contact shop_db");
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT total FROM order_totals"),
        Some(350),
        "downstream step computed totals from the landed orders table"
    );

    // Confirm `preview_plan` also allows running `totals` when `orders` has
    // landed, and defers with `ReadsServer("shop_db")` when it has not.
    let loaded = arc::spec::Manifest::load(&dir).expect("manifest loads");
    let upstream = brightfield_shell::node_preview::Upstream::new(
        ["pull_orders".to_string(), "totals".to_string()],
        Vec::new(),
    );
    assert_eq!(
        brightfield_shell::node_preview::preview_plan(&dir, &loaded, &upstream),
        brightfield_shell::node_preview::PreviewPlan::Run
    );
    let unlanded_dir = protocol_dir(
        "unlanded-rows",
        &manifest,
        &[
            (
                "models/pull_orders.sql",
                "CREATE TABLE orders AS SELECT id, amount FROM public.orders;\n",
            ),
            (
                "models/totals.sql",
                "CREATE OR REPLACE TABLE order_totals AS SELECT sum(amount) AS total FROM orders;\n",
            ),
        ],
    );
    assert_eq!(
        brightfield_shell::node_preview::preview_plan(&unlanded_dir, &loaded, &upstream),
        brightfield_shell::node_preview::PreviewPlan::ReadsServer {
            connection: "shop_db".to_string(),
        }
    );
}

#[test]
fn a_file_can_be_added_beside_a_database_with_a_password() {
    let server = CountingServer::start();
    let port = server.port;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let parent = scenes::scratch()
        .join("input")
        .join(format!("add-beside-db-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).expect("create parent");

    let mut protocol = own_files::create_empty(&parent).expect("create empty protocol");
    std::fs::create_dir_all(protocol.dir.join("models")).expect("create models dir");
    std::fs::write(
        protocol.dir.join("models/pull_orders.sql"),
        "CREATE TABLE orders AS SELECT id FROM public.orders;\n",
    )
    .expect("write pull_orders.sql");

    // Put a password-bearing server connection and a step using it into arcform.yaml.
    let manifest_path = protocol.dir.join("arcform.yaml");
    let mut raw: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&manifest_path).expect("read manifest"))
            .expect("parse manifest");
    let map = raw.as_mapping_mut().expect("manifest mapping");
    let conn_yaml: serde_yaml::Value = serde_yaml::from_str(&format!(
        r#"shop_db:
  type: postgres
  host: 127.0.0.1
  port: {port}
  database: shop
  credentials:
    user: BF_PREVIEW_CONN_UNSET_USER
    password: BF_PREVIEW_CONN_UNSET_PASSWORD
"#
    ))
    .expect("parse connection yaml");
    map.insert("connections".into(), conn_yaml);
    let step_yaml: serde_yaml::Value = serde_yaml::from_str(
        r#"- name: pull_orders
  connection: shop_db
  sql: models/pull_orders.sql
  produces:
    - orders
"#,
    )
    .expect("parse step yaml");
    map.insert("steps".into(), step_yaml);
    std::fs::write(
        &manifest_path,
        serde_yaml::to_string(&raw).expect("serialise manifest"),
    )
    .expect("write updated manifest");
    arc::spec::Manifest::load(&protocol.dir).expect("updated manifest must load");

    let csv_path = parent.join("customers.csv");
    std::fs::write(&csv_path, "id,name\n1,Alice\n2,Bob\n").expect("write csv");

    let added = own_files::add_sources_with(
        &mut protocol,
        &[csv_path],
        &[],
        &runner(),
        &brightfield_shell::discovery::StandIn,
    );
    assert!(
        added.is_ok(),
        "adding a CSV beside a password-protected database must succeed: {:?}",
        added.err()
    );
    assert_eq!(server.hits(), 0, "adding a file must not contact shop_db");
    let db = arc::spec::protocol_db_path(&protocol.dir).expect("protocol db path");
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM raw_customers"),
        Some(2),
        "added CSV table was loaded by the preview"
    );
}

#[test]
fn the_pane_names_the_database_and_says_to_click_run() {
    let server = CountingServer::start();
    let port = server.port;
    let manifest = format!(
        r#"name: prices
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
steps:
  - name: load
    sql: models/load.sql
    depends_on:
      - './prices.csv'
    produces:
      - prices
  - name: pull_orders
    connection: shop_db
    sql: models/pull_orders.sql
    produces:
      - orders
"#
    );
    let models = [
        (
            "models/load.sql",
            "CREATE OR REPLACE TABLE prices AS SELECT * FROM read_csv('./prices.csv');\n",
        ),
        (
            "models/pull_orders.sql",
            "CREATE TABLE orders AS SELECT id FROM public.orders;\n",
        ),
    ];
    let dir = protocol_dir(
        "pane-reads-server",
        &manifest,
        &[
            ("prices.csv", "price,beds\n10,1\n20,2\n"),
            models[0],
            models[1],
        ],
    );

    let data = dir.join("prices.csv");
    let mut boot = Boot::data_file(&data.to_string_lossy()).expect("open data file");
    let mut inputs = brightfield_shell::protocol::load_protocol_str(&manifest, &models)
        .unwrap_or_else(|e| panic!("load protocol: {e}"));
    let table = boot.protocol.table.clone().expect("opened table");
    inputs.hold_table(table);
    inputs.columns = std::mem::take(&mut boot.protocol.columns);
    inputs.tiles = std::mem::take(&mut boot.protocol.tiles);
    inputs.source = boot.protocol.source.take();
    boot.protocol = inputs;

    let mut win = scenes::Window::open(boot);
    win.expand_spine();
    click_grid_under(&mut win, "orders");
    until(&mut win, "the Reads shop_db. Click Run. pane", |win| {
        draws(win, "Reads shop_db. Click Run.")
    });
    assert!(!win.app.node_preview_running());
    assert_eq!(server.hits(), 0, "pane check must not contact shop_db");
}

#[test]
fn local_sqlite_and_duckdb_files_preview_as_before() {
    let manifest = r#"name: local_dbs
engine: duckdb
db: local.duckdb
connections:
  crm:
    type: sqlite
    path: crm.sqlite
  ref_db:
    type: duckdb
    path: ref.duckdb
steps:
  - name: load_customers
    connection: crm
    sql: models/load_customers.sql
  - name: joined
    sql: models/joined.sql
"#;
    let dir = protocol_dir(
        "local-sqlite-duckdb",
        manifest,
        &[
            (
                "models/load_customers.sql",
                "CREATE TABLE customers AS SELECT id, region FROM customers;\n",
            ),
            (
                "models/joined.sql",
                "CREATE OR REPLACE TABLE joined AS \
                 SELECT c.id, r.rate \
                 FROM customers c \
                 JOIN ref_db.rates r ON c.region = r.region;\n",
            ),
        ],
    );
    make_sqlite_db(
        &dir.join("crm.sqlite"),
        "CREATE TABLE sq.customers (id INTEGER, region VARCHAR); \
         INSERT INTO sq.customers VALUES (1, 'AU'), (2, 'NZ');",
    );
    make_duckdb_file(
        &dir.join("ref.duckdb"),
        "CREATE TABLE rates (region VARCHAR, rate DOUBLE); \
         INSERT INTO rates VALUES ('AU', 1.5), ('NZ', 1.7);",
    );

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "local SQLite and DuckDB connections should preview as before: {}",
        finished.log
    );
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT count(*) FROM joined"),
        Some(2),
        "joined table produced from local SQLite and DuckDB files"
    );
}

#[test]
fn a_hook_writing_to_a_local_database_is_left_out_of_previews() {
    let dir = protocol_dir(
        "local-sqlite-hook-write",
        r#"name: local_hook_write
engine: duckdb
db: local.duckdb
connections:
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
hooks:
  on_success:
    name: write_audit
    sql: models/audit.sql
steps:
  - name: local_ok
    sql: models/local_ok.sql
"#,
        &[
            ("models/audit.sql", "INSERT INTO app.audit VALUES (1);\n"),
            (
                "models/local_ok.sql",
                "CREATE OR REPLACE TABLE local_ok AS SELECT 7 AS n;\n",
            ),
        ],
    );
    let sqlite_path = dir.join("app.sqlite");
    make_sqlite_db(&sqlite_path, "CREATE TABLE sq.audit (id INTEGER);");
    let before = sha256_file(&sqlite_path);

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "preview should omit a local-DB-writing hook and succeed on local steps: {}",
        finished.log
    );
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT n FROM local_ok"),
        Some(7)
    );
    assert_eq!(
        sha256_file(&sqlite_path),
        before,
        "local SQLite database must stay byte-identical when a hook writes to it"
    );
}

#[test]
fn stand_in_preview_runs_a_kept_sql_hook() {
    let dir = protocol_dir(
        "stand-in-kept-sql-hook",
        r#"name: kept_hook
engine: duckdb
db: local.duckdb
hooks:
  on_init:
    name: init_hook
    sql: models/init.sql
steps:
  - name: build_a
    sql: models/a.sql
  - name: export_a
    sql: models/export.sql
"#,
        &[
            (
                "models/init.sql",
                "CREATE OR REPLACE TABLE hook_ran AS SELECT 42 AS n;\n",
            ),
            (
                "models/a.sql",
                "CREATE OR REPLACE TABLE a AS SELECT n + 1 AS n FROM hook_ran;\n",
            ),
            ("models/export.sql", "COPY a TO 'out.csv' (HEADER);\n"),
        ],
    );

    let finished = preview_writes::run(&dir, &runner());
    assert!(
        finished.succeeded,
        "stand-in preview must run a kept in-folder SQL hook: {}",
        finished.log
    );
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT n FROM hook_ran"),
        Some(42)
    );
    assert_eq!(
        query_i64(&dir.join("local.duckdb"), "SELECT n FROM a"),
        Some(43)
    );
    assert!(
        !dir.join("out.csv").exists(),
        "preview must still leave out the file-writing step"
    );
}

#[test]
fn preview_secret_check_fails_closed_when_database_cannot_be_read() {
    let server = CountingServer::start();
    let port = server.port;
    let dir = protocol_dir(
        "secret-check-fail-closed",
        &format!(
            r#"name: locked_secret
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: {port}
    database: shop
steps:
  - name: pull_orders
    connection: shop_db
    sql: models/pull_orders.sql
  - name: secret_step
    command: echo ok
    secrets: [BF_LOCKED_PREVIEW_TOKEN]
"#
        ),
        &[(
            "models/pull_orders.sql",
            "CREATE TABLE orders AS SELECT 1 AS id;\n",
        )],
    );
    // Corrupt the database file so reading landed relations fails with a
    // transient/database error during `Without::of`.
    std::fs::write(
        dir.join("local.duckdb"),
        "not a duckdb database".repeat(100),
    )
    .expect("write unreadable db");
    assert!(
        brightfield_shell::secret_check::preview_needs_secrets(&runner(), &dir),
        "preview_needs_secrets must fail closed when the Protocol database cannot be inspected"
    );
    assert_eq!(server.hits(), 0);
}

#[test]
fn reload_one_source_succeeds_beside_a_relative_local_sqlite_connection() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let parent = scenes::scratch().join("input").join(format!(
        "reload-local-sqlite-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).expect("create parent");

    let csv_path = parent.join("customers.csv");
    std::fs::write(&csv_path, "id,name\n1,Alice\n").expect("write csv");

    let mut protocol = own_files::create_empty(&parent).expect("create empty protocol");
    own_files::add_sources_with(
        &mut protocol,
        std::slice::from_ref(&csv_path),
        &[],
        &runner(),
        &brightfield_shell::discovery::StandIn,
    )
    .expect("add initial source");

    let sqlite_path = protocol.dir.join("app.sqlite");
    make_sqlite_db(&sqlite_path, "CREATE TABLE sq.items (id INTEGER);");
    let before = sha256_file(&sqlite_path);

    let manifest_path = protocol.dir.join("arcform.yaml");
    let mut raw: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&manifest_path).expect("read manifest"))
            .expect("parse manifest");
    let conn_yaml: serde_yaml::Value = serde_yaml::from_str(
        r#"app:
  type: sqlite
  path: app.sqlite
  read_only: false
"#,
    )
    .expect("parse connection");
    raw.as_mapping_mut()
        .expect("manifest map")
        .insert("connections".into(), conn_yaml);
    std::fs::write(
        &manifest_path,
        serde_yaml::to_string(&raw).expect("serialise manifest"),
    )
    .expect("write manifest");

    // Update the CSV and reload the source.
    std::fs::write(&csv_path, "id,name\n1,Alice\n2,Bob\n").expect("update csv");
    own_files::reload_one_source(&protocol.dir, &runner())
        .expect("reload_one_source must succeed beside a relative local SQLite connection");

    let db = arc::spec::protocol_db_path(&protocol.dir).expect("protocol db path");
    assert_eq!(
        query_i64(&db, "SELECT count(*) FROM raw_customers"),
        Some(2),
        "reloaded CSV reflects updated row count"
    );
    assert_eq!(
        sha256_file(&sqlite_path),
        before,
        "reload must leave the local SQLite database untouched"
    );
}
