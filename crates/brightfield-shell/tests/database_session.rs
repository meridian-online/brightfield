//! End-to-end and scripted tests for [`brightfield_shell::database_session`].
//!
//! Run with:
//! `cargo nextest run -p brightfield-shell --test shell database_session::`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc::spec::{DatabaseError, DatabaseErrorCode, Limits, QueryIn, TableKind, TableRef};
use brightfield_shell::database_session::{
    sweep_orphaned_samples_in, Answer, DatabaseSession, Opening, Request, RequestId, Sent,
    SessionState, SAMPLES_DIR_PREFIX,
};
use brightfield_shell::run::Runner;
use brightfield_shell::secrets::SecretBinding;
use serde_json::json;

use crate::support::scripted_database::{sqlite_connection, Script};

const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

fn poll_until_answers(
    session: &mut DatabaseSession,
    want: usize,
) -> Vec<(RequestId, Result<Answer, DatabaseError>)> {
    let mut got = Vec::new();
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while got.len() < want && Instant::now() < deadline {
        got.extend(session.poll());
        if got.len() < want {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(
        got.len() >= want,
        "timed out waiting for {want} answer(s); got {} (state: {:?})",
        got.len(),
        session.state()
    );
    got
}

fn poll_until_state(session: &mut DatabaseSession, pred: impl Fn(&SessionState) -> bool) {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while Instant::now() < deadline {
        let _ = session.poll();
        if pred(session.state()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "timed out waiting for session state; last state: {:?}",
        session.state()
    );
}

fn make_sqlite_db(path: &Path, setup_sql: &str) {
    let conn = duckdb::Connection::open_in_memory().expect("open in-memory duckdb");
    let escaped = path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "INSTALL sqlite; LOAD sqlite; ATTACH '{escaped}' AS sq (TYPE sqlite); {setup_sql} DETACH sq;"
    ))
    .expect("create sqlite database");
}

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("chmod +x script");
    path
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn real_runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

#[test]
fn answers_are_matched_to_their_requests() {
    let script = Script::new()
        .answer(
            "tables",
            json!([
                {
                    "schema": "public",
                    "name": "orders",
                    "kind": "table",
                    "columns": ["id", "amount"],
                    "estimated_rows": 4200,
                    "estimated_bytes": 16384
                }
            ]),
        )
        .answer(
            "describe",
            json!({
                "schema": "public",
                "name": "orders",
                "columns": [
                    { "name": "id", "type": "INTEGER", "nullable": false, "as_text": false, "stats": null },
                    { "name": "amount", "type": "DOUBLE", "nullable": true, "as_text": false, "stats": null }
                ],
                "primary_key": ["id"],
                "unique_keys": [],
                "foreign_keys": [],
                "referenced_by": [],
                "triggers": [],
                "transactional": true
            }),
        )
        .answer(
            "sample",
            json!({
                "files": [
                    {
                        "table": "public.orders",
                        "path": "/tmp/orders.parquet",
                        "rows": 100,
                        "parents_of": null,
                        "columns": [],
                        "references": []
                    }
                ],
                "method": "reservoir",
                "stopped_by": null
            }),
        )
        .answer(
            "query",
            json!({
                "files": [
                    {
                        "table": "query",
                        "path": "/tmp/query.parquet",
                        "rows": 3,
                        "parents_of": null,
                        "columns": [],
                        "references": []
                    }
                ],
                "method": "limit",
                "stopped_by": null
            }),
        )
        .answer("estimate", json!({ "bytes": 123_456 }))
        .fail("describe", DatabaseErrorCode::NotFound, "table missing does not exist");

    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_for_cb = Arc::clone(&wakes);
    let mut session = script.session_with_wake(move || {
        wakes_for_cb.fetch_add(1, Ordering::Relaxed);
    });

    let id_tables = session.ask(Request::Tables);
    let id_describe = session.ask(Request::Describe(TableRef::new(Some("public"), "orders")));
    let id_sample = session.ask(Request::Sample {
        table: TableRef::new(Some("public"), "orders"),
        with: vec![TableRef::new(Some("public"), "customers")],
        limits: Limits {
            rows: 500,
            seconds: 15,
            bytes: 2_000_000,
        },
    });
    let id_query = session.ask(Request::Query {
        sql: "SELECT 1 AS x".to_string(),
        r#in: QueryIn::Database,
    });
    let id_estimate = session.ask(Request::Estimate("SELECT * FROM public.orders".to_string()));
    let id_missing = session.ask(Request::Describe(TableRef::new(Some("public"), "missing")));

    let answers = poll_until_answers(&mut session, 6);
    assert_eq!(session.state(), &SessionState::Ready);
    assert!(wakes.load(Ordering::Relaxed) >= 6);

    let by_id: BTreeMap<RequestId, Result<Answer, DatabaseError>> = answers.into_iter().collect();
    match by_id.get(&id_tables).expect("tables answer") {
        Ok(Answer::Tables(entries)) => {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].name, "orders");
            assert_eq!(entries[0].kind, TableKind::Table);
            assert_eq!(entries[0].estimated_rows, Some(4200));
        }
        other => panic!("unexpected tables answer: {other:?}"),
    }
    match by_id.get(&id_describe).expect("describe answer") {
        Ok(Answer::Described(desc)) => {
            assert_eq!(desc.name, "orders");
            assert_eq!(desc.columns.len(), 2);
            assert_eq!(desc.primary_key, vec!["id".to_string()]);
        }
        other => panic!("unexpected describe answer: {other:?}"),
    }
    match by_id.get(&id_sample).expect("sample answer") {
        Ok(Answer::Sampled(sample)) => {
            assert_eq!(sample.method, "reservoir");
            assert_eq!(sample.files.len(), 1);
            assert_eq!(sample.files[0].rows, 100);
        }
        other => panic!("unexpected sample answer: {other:?}"),
    }
    match by_id.get(&id_query).expect("query answer") {
        Ok(Answer::Sampled(sample)) => {
            assert_eq!(sample.files[0].rows, 3);
        }
        other => panic!("unexpected query answer: {other:?}"),
    }
    match by_id.get(&id_estimate).expect("estimate answer") {
        Ok(Answer::Estimated(bytes)) => assert_eq!(*bytes, Some(123_456)),
        other => panic!("unexpected estimate answer: {other:?}"),
    }
    match by_id.get(&id_missing).expect("missing answer") {
        Err(err) => {
            assert_eq!(err.code, DatabaseErrorCode::NotFound);
            assert!(err.message.contains("missing"), "{}", err.message);
        }
        other => panic!("unexpected missing answer: {other:?}"),
    }

    let asked = script.asked();
    assert_eq!(asked.len(), 6);
    assert_eq!(asked[0]["do"], "tables");
    assert_eq!(asked[1]["table"], "public.orders");
    assert_eq!(asked[2]["with"], json!(["public.customers"]));
    assert_eq!(asked[2]["rows"], 500);
    assert_eq!(asked[3]["in"], "database");
    assert_eq!(asked[4]["do"], "estimate");
}

#[cfg(unix)]
#[test]
fn dropping_a_session_ends_arc_and_deletes_the_samples() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sqlite_path = dir.path().join("shop.sqlite");
    make_sqlite_db(
        &sqlite_path,
        "CREATE TABLE sq.orders (id INTEGER, amount DOUBLE); \
         INSERT INTO sq.orders VALUES (1, 10.5), (2, 20.0);",
    );

    let pid_file = dir.path().join("arc.pid");
    let wrapper = write_executable_script(
        dir.path(),
        "arc-wrapper.sh",
        &format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec \"{}\" \"$@\"\n",
            pid_file.display(),
            real_runner().program().display()
        ),
    );

    let mut connections = BTreeMap::new();
    connections.insert("shop".to_string(), sqlite_connection(&sqlite_path));
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&Runner::at(wrapper), opening, || {});
    let samples_dir = session.samples_dir().to_path_buf();
    assert!(samples_dir.is_dir(), "session created its samples dir");

    let sample_id = session.ask(Request::Sample {
        table: TableRef::new(Some("main"), "orders"),
        with: Vec::new(),
        limits: Limits::default(),
    });
    let answers = poll_until_answers(&mut session, 1);
    assert_eq!(answers[0].0, sample_id);
    let sample = match &answers[0].1 {
        Ok(Answer::Sampled(sample)) => sample.clone(),
        other => panic!("expected sample answer, got {other:?}"),
    };
    assert_eq!(sample.files.len(), 1);
    assert!(
        sample.files[0].path.starts_with(&samples_dir),
        "sample file {} should live under {}",
        sample.files[0].path.display(),
        samples_dir.display()
    );
    assert!(
        sample.files[0].path.is_file(),
        "sample parquet exists before drop"
    );

    let child_pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid file written")
        .trim()
        .parse()
        .expect("numeric pid");
    assert!(
        process_exists(child_pid),
        "arc child {child_pid} should be alive before drop"
    );

    drop(session);

    assert!(
        !samples_dir.exists(),
        "samples dir {} should be removed on drop",
        samples_dir.display()
    );
    assert!(
        !sample.files[0].path.exists(),
        "sample parquet should be removed on drop"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while process_exists(child_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !process_exists(child_pid),
        "arc child {child_pid} should have exited after drop"
    );
}

#[cfg(unix)]
#[test]
fn samples_left_by_a_crash_are_deleted_at_the_next_launch() {
    // Spawn and reap a trivial child to obtain a guaranteed-dead PID.
    let mut short = Command::new("/usr/bin/true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn /usr/bin/true");
    let dead_pid = short.id();
    let _ = short.wait();
    assert!(
        !process_exists(dead_pid),
        "reaped pid {dead_pid} should be gone"
    );

    let root = tempfile::tempdir().expect("tempdir");
    let orphaned = root.path().join(format!(
        "{SAMPLES_DIR_PREFIX}{dead_pid}-1-0123456789abcdef0123456789abcdef"
    ));
    std::fs::create_dir_all(orphaned.join("req-1")).expect("create orphan folder");
    std::fs::write(orphaned.join("req-1/orders.parquet"), b"stale-sample-rows")
        .expect("write orphan sample");

    let live = root.path().join(format!(
        "{SAMPLES_DIR_PREFIX}{}-2-fedcba9876543210fedcba9876543210",
        std::process::id()
    ));
    std::fs::create_dir_all(&live).expect("create live folder");
    std::fs::write(live.join("keep.parquet"), b"live-rows").expect("write live sample");

    let similar_unrelated = root
        .path()
        .join(format!("{SAMPLES_DIR_PREFIX}{dead_pid}-backup"));
    std::fs::create_dir_all(&similar_unrelated).expect("create similarly prefixed folder");
    std::fs::write(similar_unrelated.join("keep.txt"), b"do not delete")
        .expect("write backup file");

    let unrelated = root.path().join("other-temp-folder");
    std::fs::create_dir_all(&unrelated).expect("create unrelated folder");

    let removed = sweep_orphaned_samples_in(root.path());
    assert_eq!(removed, 1);
    assert!(
        !orphaned.exists(),
        "crashed process sample folder should be removed"
    );
    assert!(live.is_dir(), "live process sample folder should stay");
    assert!(
        similar_unrelated.is_dir(),
        "similarly prefixed non-session folder must not be deleted"
    );
    assert!(unrelated.is_dir(), "unrelated folder should stay");
}

#[cfg(unix)]
#[test]
fn a_child_that_dies_is_reported_once_with_its_reason() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = "p@ss/w:rd#1'";
    let script_path = write_executable_script(
        dir.path(),
        "dying-arc.sh",
        &format!(
            "#!/bin/sh\n\
             IFS= read -r _opening\n\
             printf '{{\"ready\":true}}\\n'\n\
             IFS= read -r _req\n\
             cat >&2 <<'__BF_ERR__'\n\
             fatal storage fault with {secret}\n\
             __BF_ERR__\n\
             exit 7\n"
        ),
    );

    let mut connections = BTreeMap::new();
    connections.insert(
        "shop".to_string(),
        sqlite_connection(&dir.path().join("s.sqlite")),
    );
    let mut secrets = BTreeMap::new();
    secrets.insert(
        "SHOP_PASSWORD".to_string(),
        Sent {
            value: secret.to_string(),
            from: SecretBinding {
                entry_id: "entry-1".to_string(),
                slot: Some("password".to_string()),
                grant: None,
            },
        },
    );
    let opening = Opening {
        connections,
        secrets,
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&Runner::at(script_path), opening, || {});
    let req_id = session.ask(Request::Tables);

    let first = poll_until_answers(&mut session, 1);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, req_id);
    let err = match &first[0].1 {
        Err(err) => err.clone(),
        Ok(other) => panic!("expected failure when child died, got {other:?}"),
    };
    assert_eq!(err.code, DatabaseErrorCode::Failed);
    assert!(
        err.message.contains("fatal storage fault"),
        "error should carry child's stderr reason: {}",
        err.message
    );
    assert!(
        !err.message.contains(secret),
        "error must scrub secret value: {}",
        err.message
    );
    assert_eq!(session.state(), &SessionState::Ended(Some(err)));

    // Polling again must not report the death a second time.
    std::thread::sleep(Duration::from_millis(40));
    assert!(
        session.poll().is_empty(),
        "child death must be reported only once"
    );
}

#[cfg(unix)]
#[test]
fn a_session_that_ended_when_idle_opens_again_on_the_next_request() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spawns_file = dir.path().join("spawns.log");
    let script_path = write_executable_script(
        dir.path(),
        "idle-exit-arc.sh",
        &format!(
            "#!/bin/sh\n\
             echo spawned >> \"{}\"\n\
             IFS= read -r _opening\n\
             printf '{{\"ready\":true}}\\n'\n\
             IFS= read -r req\n\
             id=$(printf '%s\\n' \"$req\" | sed -n 's/.*\"id\":\\([0-9][0-9]*\\).*/\\1/p')\n\
             printf '{{\"id\":%s,\"ok\":[]}}\\n' \"$id\"\n\
             exit 0\n",
            spawns_file.display()
        ),
    );

    let mut connections = BTreeMap::new();
    connections.insert(
        "shop".to_string(),
        sqlite_connection(&dir.path().join("s.sqlite")),
    );
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&Runner::at(script_path), opening, || {});

    // First request succeeds, then the child exits 0 as on an idle timeout.
    let id1 = session.ask(Request::Tables);
    let first = poll_until_answers(&mut session, 1);
    assert_eq!(first[0].0, id1);
    assert!(matches!(first[0].1, Ok(Answer::Tables(ref rows)) if rows.is_empty()));

    poll_until_state(&mut session, |s| matches!(s, SessionState::Ended(None)));
    assert_eq!(session.state(), &SessionState::Ended(None));

    // Next request automatically opens a fresh child and answers cleanly.
    let id2 = session.ask(Request::Tables);
    assert_ne!(id1, id2);
    let second = poll_until_answers(&mut session, 1);
    assert_eq!(second[0].0, id2);
    assert!(matches!(second[0].1, Ok(Answer::Tables(ref rows)) if rows.is_empty()));

    let spawn_count = std::fs::read_to_string(&spawns_file)
        .expect("spawns log exists")
        .lines()
        .count();
    assert_eq!(spawn_count, 2, "session should have spawned twice");
}

#[cfg(unix)]
#[test]
fn no_secret_is_in_the_childs_arguments_or_environment() {
    let dir = tempfile::tempdir().expect("tempdir");
    let args_file = dir.path().join("argv.txt");
    let env_file = dir.path().join("env.txt");
    let stdin_file = dir.path().join("stdin.txt");
    let secret = "p@ss/w:rd#1'";
    let leaked_parent_val = "parent-env-should-not-leak";

    // Put a decoy value in the parent process's environment under the same
    // variable name to verify the child strips it and reads only stdin.
    std::env::set_var("SHOP_DB_PASSWORD", leaked_parent_val);

    let script_path = write_executable_script(
        dir.path(),
        "inspect-arc.sh",
        &format!(
            "#!/bin/sh\n\
             printf '%s\\n' \"$@\" > \"{}\"\n\
             env > \"{}\"\n\
             IFS= read -r opening\n\
             printf '%s\\n' \"$opening\" > \"{}\"\n\
             printf '{{\"ready\":true}}\\n'\n\
             IFS= read -r req\n\
             id=$(printf '%s\\n' \"$req\" | sed -n 's/.*\"id\":\\([0-9][0-9]*\\).*/\\1/p')\n\
             printf '{{\"id\":%s,\"ok\":[]}}\\n' \"$id\"\n",
            args_file.display(),
            env_file.display(),
            stdin_file.display()
        ),
    );

    let mut connections = BTreeMap::new();
    connections.insert(
        "shop".to_string(),
        sqlite_connection(&dir.path().join("s.sqlite")),
    );
    let mut secrets = BTreeMap::new();
    secrets.insert(
        "SHOP_DB_PASSWORD".to_string(),
        Sent {
            value: secret.to_string(),
            from: SecretBinding {
                entry_id: "entry-1".to_string(),
                slot: Some("password".to_string()),
                grant: None,
            },
        },
    );
    let opening = Opening {
        connections,
        secrets,
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&Runner::at(script_path), opening, || {});
    let req_id = session.ask(Request::Tables);
    let answers = poll_until_answers(&mut session, 1);
    assert_eq!(answers[0].0, req_id);
    assert!(answers[0].1.is_ok());

    let argv = std::fs::read_to_string(&args_file).expect("argv recorded");
    let env_dump = std::fs::read_to_string(&env_file).expect("env recorded");
    let opening_line = std::fs::read_to_string(&stdin_file).expect("opening line recorded");

    assert!(!argv.contains(secret), "secret leaked into argv: {argv}");
    assert!(!env_dump.contains(secret), "secret leaked into env");
    assert!(
        !env_dump.contains("SHOP_DB_PASSWORD="),
        "secret variable name should be removed from child env"
    );
    assert!(
        !env_dump.contains(leaked_parent_val),
        "parent env secret should not reach child"
    );
    let parsed_opening: serde_json::Value =
        serde_json::from_str(opening_line.trim()).expect("opening line is valid JSON");
    assert_eq!(parsed_opening["secrets"]["SHOP_DB_PASSWORD"], secret);
}

#[test]
fn a_real_sqlite_file_is_listed_through_arc() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sqlite_path = dir.path().join("catalogue.sqlite");
    make_sqlite_db(
        &sqlite_path,
        "CREATE TABLE sq.customers (id INTEGER PRIMARY KEY, email VARCHAR); \
         INSERT INTO sq.customers VALUES (1, 'a@example.com'), (2, 'b@example.com'); \
         CREATE TABLE sq.orders (id INTEGER PRIMARY KEY, customer_id INTEGER, amount DOUBLE); \
         INSERT INTO sq.orders VALUES (10, 1, 25.0), (11, 2, 50.0), (12, 1, 75.5);",
    );

    let mut connections = BTreeMap::new();
    connections.insert("catalogue".to_string(), sqlite_connection(&sqlite_path));
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&real_runner(), opening, || {});
    let tables_id = session.ask(Request::Tables);
    let describe_id = session.ask(Request::Describe(TableRef::new(Some("main"), "orders")));

    let answers = poll_until_answers(&mut session, 2);
    assert_eq!(session.state(), &SessionState::Ready);

    let by_id: BTreeMap<RequestId, Result<Answer, DatabaseError>> = answers.into_iter().collect();
    let entries = match by_id.get(&tables_id).expect("tables answer") {
        Ok(Answer::Tables(entries)) => entries,
        other => panic!("expected tables from real SQLite file, got {other:?}"),
    };
    let orders = entries
        .iter()
        .find(|e| e.name == "orders")
        .unwrap_or_else(|| panic!("orders missing from {entries:?}"));
    assert_eq!(orders.kind, TableKind::Table);
    assert_eq!(orders.estimated_rows, Some(3));
    assert_eq!(orders.columns, vec!["id", "customer_id", "amount"]);

    let customers = entries
        .iter()
        .find(|e| e.name == "customers")
        .unwrap_or_else(|| panic!("customers missing from {entries:?}"));
    assert_eq!(customers.estimated_rows, Some(2));

    let described = match by_id.get(&describe_id).expect("describe answer") {
        Ok(Answer::Described(desc)) => desc,
        other => panic!("expected describe answer, got {other:?}"),
    };
    assert_eq!(described.name, "orders");
    let col_names: Vec<&str> = described.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(col_names, vec!["id", "customer_id", "amount"]);
}

#[test]
fn cancelling_a_running_request_answers_cancelled_and_keeps_the_session_usable() {
    let script = Script::new()
        .delay("sample", Duration::from_secs(5))
        .answer("tables", json!([]));
    let mut session = script.session();
    poll_until_state(&mut session, |s| matches!(s, SessionState::Ready));

    let sample_id = session.ask(Request::Sample {
        table: TableRef::new(Some("main"), "orders"),
        with: Vec::new(),
        limits: Limits::default(),
    });
    std::thread::sleep(Duration::from_millis(30));
    session.cancel(sample_id);

    let first = poll_until_answers(&mut session, 1);
    assert_eq!(first[0].0, sample_id);
    match &first[0].1 {
        Err(err) => assert_eq!(err.code, DatabaseErrorCode::Cancelled),
        Ok(other) => panic!("expected cancelled error, got {other:?}"),
    }

    let tables_id = session.ask(Request::Tables);
    let second = poll_until_answers(&mut session, 1);
    assert_eq!(second[0].0, tables_id);
    assert!(matches!(second[0].1, Ok(Answer::Tables(ref t)) if t.is_empty()));
}

#[test]
fn an_opening_error_fails_queued_requests_once_with_its_code() {
    let script = Script::new().fail_open(DatabaseErrorCode::SignIn, "password rejected");
    let mut session = script.session();
    let req_id = session.ask(Request::Tables);

    let first = poll_until_answers(&mut session, 1);
    assert_eq!(first[0].0, req_id);
    let err = match &first[0].1 {
        Err(err) => err.clone(),
        Ok(other) => panic!("expected sign_in error, got {other:?}"),
    };
    assert_eq!(err.code, DatabaseErrorCode::SignIn);
    assert!(err.message.contains("password rejected"), "{}", err.message);
    assert_eq!(session.state(), &SessionState::Ended(Some(err)));

    std::thread::sleep(Duration::from_millis(40));
    assert!(session.poll().is_empty(), "opening failure reported once");
}

#[test]
fn relative_sqlite_path_resolves_against_the_protocol_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let proto_dir = dir.path().join("shop_proto");
    // Place the Protocol's working database outside the Protocol folder, as arc
    // does by default under `~/.arcform/db/<key>/<name>.duckdb`.
    let external_db_dir = dir.path().join("arcform-db-store/abc123");
    std::fs::create_dir_all(&proto_dir).expect("proto dir");
    std::fs::create_dir_all(&external_db_dir).expect("external db dir");
    std::fs::write(
        proto_dir.join("arcform.yaml"),
        "name: shop_proto\nengine: duckdb\nsteps: []\n",
    )
    .expect("manifest");
    let proto_db = external_db_dir.join("shop_proto.duckdb");
    duckdb::Connection::open(&proto_db).expect("create protocol db");

    make_sqlite_db(
        &proto_dir.join("crm.sqlite"),
        "CREATE TABLE sq.accounts (id INTEGER, name VARCHAR); \
         INSERT INTO sq.accounts VALUES (1, 'Acme'), (2, 'North');",
    );

    let mut connections = BTreeMap::new();
    connections.insert(
        "crm".to_string(),
        sqlite_connection(Path::new("crm.sqlite")),
    );
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: Some(proto_db),
        dir: Some(proto_dir),
    };

    let mut session = DatabaseSession::open(&real_runner(), opening, || {});
    let tables_id = session.ask(Request::Tables);
    let answers = poll_until_answers(&mut session, 1);
    assert_eq!(answers[0].0, tables_id);
    let entries = match &answers[0].1 {
        Ok(Answer::Tables(entries)) => entries,
        other => panic!("expected relative SQLite database to list tables, got {other:?}"),
    };
    let accounts = entries
        .iter()
        .find(|e| e.name == "accounts")
        .unwrap_or_else(|| panic!("accounts missing from {entries:?}"));
    assert_eq!(accounts.estimated_rows, Some(2));
}

#[test]
fn ask_on_routes_requests_to_the_named_connection() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sales_path = dir.path().join("sales.sqlite");
    let hr_path = dir.path().join("hr.sqlite");
    make_sqlite_db(
        &sales_path,
        "CREATE TABLE sq.invoices (id INTEGER, total DOUBLE); \
         INSERT INTO sq.invoices VALUES (1, 99.5);",
    );
    make_sqlite_db(
        &hr_path,
        "CREATE TABLE sq.employees (id INTEGER, role VARCHAR); \
         INSERT INTO sq.employees VALUES (1, 'analyst'), (2, 'lead');",
    );

    let mut connections = BTreeMap::new();
    connections.insert("sales".to_string(), sqlite_connection(&sales_path));
    connections.insert("hr".to_string(), sqlite_connection(&hr_path));
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&real_runner(), opening, || {});
    // Queue both targets while still Opening to verify target preservation.
    let sales_tables_id = session.ask_on("sales", Request::Tables);
    let hr_tables_id = session.ask_on("hr", Request::Tables);
    let first_pair = poll_until_answers(&mut session, 2);
    assert_eq!(session.state(), &SessionState::Ready);

    let by_id: BTreeMap<RequestId, Result<Answer, DatabaseError>> =
        first_pair.into_iter().collect();
    match by_id.get(&sales_tables_id).expect("sales tables") {
        Ok(Answer::Tables(entries)) => {
            assert!(
                entries.iter().any(|e| e.name == "invoices"),
                "expected invoices from sales: {entries:?}"
            );
            assert!(
                !entries.iter().any(|e| e.name == "employees"),
                "hr table leaked into sales: {entries:?}"
            );
        }
        other => panic!("unexpected sales answer: {other:?}"),
    }
    match by_id.get(&hr_tables_id).expect("hr tables") {
        Ok(Answer::Tables(entries)) => {
            assert!(
                entries.iter().any(|e| e.name == "employees"),
                "expected employees from hr: {entries:?}"
            );
            assert!(
                !entries.iter().any(|e| e.name == "invoices"),
                "sales table leaked into hr: {entries:?}"
            );
        }
        other => panic!("unexpected hr answer: {other:?}"),
    }

    // Also route a follow-up request once Ready.
    let describe_id = session.ask_on(
        "sales",
        Request::Describe(TableRef::new(Some("main"), "invoices")),
    );
    let third = poll_until_answers(&mut session, 1);
    assert_eq!(third[0].0, describe_id);
    match &third[0].1 {
        Ok(Answer::Described(desc)) => assert_eq!(desc.name, "invoices"),
        other => panic!("unexpected sales describe answer: {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_clean_idle_exit_with_an_in_flight_request_fails_it_once_and_reopens_on_next_ask() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spawns_file = dir.path().join("spawns.log");
    // Spawn 1 reads a request and exits 0 without answering (racing an idle
    // exit); spawn 2 answers normally.
    let script_path = write_executable_script(
        dir.path(),
        "idle-race-arc.sh",
        &format!(
            "#!/bin/sh\n\
             echo spawned >> \"{0}\"\n\
             count=$(wc -l < \"{0}\" | tr -d ' ')\n\
             IFS= read -r _opening\n\
             printf '{{\"ready\":true}}\\n'\n\
             IFS= read -r req\n\
             if [ \"$count\" -eq 1 ]; then\n\
               exit 0\n\
             fi\n\
             id=$(printf '%s\\n' \"$req\" | sed -n 's/.*\"id\":\\([0-9][0-9]*\\).*/\\1/p')\n\
             printf '{{\"id\":%s,\"ok\":[]}}\\n' \"$id\"\n",
            spawns_file.display()
        ),
    );

    let mut connections = BTreeMap::new();
    connections.insert(
        "shop".to_string(),
        sqlite_connection(&dir.path().join("s.sqlite")),
    );
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };

    let mut session = DatabaseSession::open(&Runner::at(script_path), opening, || {});
    poll_until_state(&mut session, |s| matches!(s, SessionState::Ready));

    let id1 = session.ask(Request::Tables);
    let first = poll_until_answers(&mut session, 1);
    assert_eq!(first[0].0, id1);
    assert!(matches!(
        first[0].1,
        Err(DatabaseError {
            code: DatabaseErrorCode::Failed,
            ..
        })
    ));
    // Clean exit stays recoverable for the next request.
    assert_eq!(session.state(), &SessionState::Ended(None));
    assert!(session.poll().is_empty(), "in-flight failure reported once");

    let id2 = session.ask(Request::Tables);
    let second = poll_until_answers(&mut session, 1);
    assert_eq!(second[0].0, id2);
    assert!(matches!(second[0].1, Ok(Answer::Tables(ref rows)) if rows.is_empty()));
    assert_eq!(
        std::fs::read_to_string(&spawns_file)
            .expect("spawns log")
            .lines()
            .count(),
        2
    );
}

#[test]
fn malformed_json_and_null_id_errors_after_ready_fail_outstanding_requests() {
    use std::io::{BufRead as _, BufReader, Write as _};

    // Case 1: invalid JSON after ready fails the in-flight request instead of hanging.
    let (server_in, client_out) = std::io::pipe().expect("stdin pipe");
    let (client_in, mut server_out) = std::io::pipe().expect("stdout pipe");
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server_in);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = writeln!(server_out, r#"{{"ready":true}}"#);
        let _ = server_out.flush();
        line.clear();
        let _ = reader.read_line(&mut line);
        let _ = writeln!(server_out, "not-valid-json");
        let _ = server_out.flush();
        // Keep stdout open briefly so only the parse error (not EOF) drives failure.
        std::thread::sleep(Duration::from_millis(200));
    });

    let mut connections = BTreeMap::new();
    connections.insert("shop".to_string(), sqlite_connection(Path::new("s.sqlite")));
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };
    let mut session = DatabaseSession::over(opening.clone(), client_out, client_in, || {});
    let req_id = session.ask(Request::Tables);
    let got = poll_until_answers(&mut session, 1);
    assert_eq!(got[0].0, req_id);
    match &got[0].1 {
        Err(err) => {
            assert_eq!(err.code, DatabaseErrorCode::Failed);
            assert!(err.message.contains("invalid JSON"), "{}", err.message);
        }
        Ok(other) => panic!("expected invalid JSON failure, got {other:?}"),
    }
    assert!(matches!(session.state(), SessionState::Ended(Some(_))));

    // Case 2: null-id error (as arc emits for oversized >16 MiB lines) fails the in-flight request.
    let (server_in, client_out) = std::io::pipe().expect("stdin pipe");
    let (client_in, mut server_out) = std::io::pipe().expect("stdout pipe");
    std::thread::spawn(move || {
        let mut reader = BufReader::new(server_in);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = writeln!(server_out, r#"{{"ready":true}}"#);
        let _ = server_out.flush();
        line.clear();
        let _ = reader.read_line(&mut line);
        let _ = writeln!(
            server_out,
            r#"{{"id":null,"error":{{"code":"refused","message":"request line exceeds the 16 MiB limit"}}}}"#
        );
        let _ = server_out.flush();
        std::thread::sleep(Duration::from_millis(200));
    });

    let mut session = DatabaseSession::over(opening, client_out, client_in, || {});
    let req_id = session.ask(Request::Tables);
    let got = poll_until_answers(&mut session, 1);
    assert_eq!(got[0].0, req_id);
    match &got[0].1 {
        Err(err) => {
            assert_eq!(err.code, DatabaseErrorCode::Refused);
            assert!(err.message.contains("16 MiB"), "{}", err.message);
        }
        Ok(other) => panic!("expected null-id refusal, got {other:?}"),
    }
}

#[test]
fn cancelling_a_queued_request_after_ready_arrives_cancels_locally_without_sending() {
    use std::io::{BufRead as _, BufReader, Write as _};

    let (server_in, client_out) = std::io::pipe().expect("stdin pipe");
    let (client_in, mut server_out) = std::io::pipe().expect("stdout pipe");
    let received_after_opening = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let received_for_thread = Arc::clone(&received_after_opening);
    let (ready_sent_tx, ready_sent_rx) = std::sync::mpsc::channel::<()>();

    let server_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(server_in);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        // Wait until the test has queued its request before sending `ready`.
        let _ = ready_sent_rx.recv();
        let _ = writeln!(server_out, r#"{{"ready":true}}"#);
        let _ = server_out.flush();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    received_for_thread
                        .lock()
                        .unwrap()
                        .push(line.trim().to_string());
                }
            }
        }
    });

    let mut connections = BTreeMap::new();
    connections.insert("shop".to_string(), sqlite_connection(Path::new("s.sqlite")));
    let opening = Opening {
        connections,
        secrets: BTreeMap::new(),
        protocol: None,
        dir: None,
    };
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_for_cb = Arc::clone(&wakes);
    let mut session = DatabaseSession::over(opening, client_out, client_in, move || {
        wakes_for_cb.fetch_add(1, Ordering::Relaxed);
    });

    // Queue while Opening, then release Ready and wait until the reader thread
    // has enqueued TransportEvent::Ready before calling cancel without poll().
    let req_id = session.ask(Request::Tables);
    ready_sent_tx.send(()).expect("release ready");
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while wakes.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(wakes.load(Ordering::Relaxed) >= 1, "ready event queued");

    session.cancel(req_id);
    let got = poll_until_answers(&mut session, 1);
    assert_eq!(got[0].0, req_id);
    assert!(matches!(
        got[0].1,
        Err(DatabaseError {
            code: DatabaseErrorCode::Cancelled,
            ..
        })
    ));
    assert_eq!(session.state(), &SessionState::Ready);

    drop(session);
    let _ = server_thread.join();
    assert!(
        received_after_opening.lock().unwrap().is_empty(),
        "cancelled pending request must never be sent to server: {:?}",
        received_after_opening.lock().unwrap()
    );
}
