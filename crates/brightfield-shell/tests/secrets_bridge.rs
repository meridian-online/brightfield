//! End-to-end and bridge tests for Brightfield's local credential vault, explicit
//! per-Protocol secret bindings, managed-edition secret extension gating, and
//! zero-disk-residue `Run::begin_with_secrets` injection over `--secrets-stdin`.
//!
//! Every test uses [`MemorySecretStore`] and never touches the developer's macOS Keychain.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use arc::spec::Manifest;
use brightfield_shell::beyond_edition::{beyond_edition, sentence, Reason};
use brightfield_shell::edition::Edition;
use brightfield_shell::run::{runs_dir, Run};
use brightfield_shell::secrets::{
    CredentialKind, CredentialUpdate, CredentialsVault, GroupTemplate, MemorySecretStore,
    SecretStore,
};
use zeroize::Zeroizing;

use crate::support::harness::runner;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct ScopedEnv {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl ScopedEnv {
    fn lock() -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self {
            _lock: lock,
            saved: Vec::new(),
        }
    }

    fn record(&mut self, key: &str) {
        if !self.saved.iter().any(|(k, _)| k == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
    }

    fn set(&mut self, key: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.record(key);
        std::env::set_var(key, value);
    }

    fn remove(&mut self, key: &str) {
        self.record(key);
        std::env::remove_var(key);
    }
}

impl Drop for ScopedEnv {
    fn drop(&mut self) {
        for (key, value) in self.saved.iter().rev() {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

/// Local HTTP server that records incoming request headers so a test can verify an
/// injected secret actually crossed the wire into `http_fetch@1`.
struct AuthCaptureServer {
    base_url: String,
    captured_requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl AuthCaptureServer {
    fn start(response_body: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local auth capture server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let captured_requests = Arc::new(Mutex::new(Vec::new()));
        let stop_flag = Arc::clone(&stop);
        let log = Arc::clone(&captured_requests);
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        handle_request(stream, &log, &response_body);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            captured_requests,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, route: &str) -> String {
        format!("{}{route}", self.base_url)
    }

    fn requests(&self) -> Vec<String> {
        self.captured_requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for AuthCaptureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_request(mut stream: TcpStream, log: &Arc<Mutex<Vec<String>>>, body: &[u8]) {
    let mut buf = [0u8; 4096];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    if n == 0 {
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
    log.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(req);
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn write_protocol(dir: &Path, yaml: &str, files: &[(&str, &str)]) {
    std::fs::create_dir_all(dir).expect("create protocol dir");
    std::fs::write(dir.join("arcform.yaml"), yaml).expect("write arcform.yaml");
    for (rel, body) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).expect("create parent dir");
        std::fs::write(path, body).expect("write fixture file");
    }
}

fn collect_all_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn credentials_json_never_persists_secret_values() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index_path = tmp.path().join("credentials.json");
    let proto_dir = tmp.path().join("proto");
    std::fs::create_dir_all(&proto_dir).expect("proto dir");

    let store = Arc::new(MemorySecretStore::new());
    let mut vault =
        CredentialsVault::load(index_path.clone(), store.clone()).expect("load empty vault");

    let single_secret = "sk-live-single-plaintext-value-847291";
    let r2_key_id = "AKIA-TEST-KEY-ID-551290";
    let r2_secret = "wJalrXUtnFEMI-SECRET-VALUE-991042";

    let single = vault
        .add_single(
            "OpenAI personal",
            Some("OPENAI_API_KEY".to_string()),
            single_secret,
        )
        .expect("add single");

    let mut group_slots = BTreeMap::new();
    group_slots.insert("key_id".to_string(), r2_key_id.to_string());
    group_slots.insert("secret".to_string(), r2_secret.to_string());
    let group = vault
        .add_group("Work R2", GroupTemplate::S3R2, &group_slots)
        .expect("add group");

    vault
        .bind_protocol_var(&proto_dir, "OPENAI_API_KEY", &single.id, None)
        .expect("bind single");
    vault
        .bind_protocol_var(
            &proto_dir,
            "R2_SECRET_ACCESS_KEY",
            &group.id,
            Some("secret".to_string()),
        )
        .expect("bind group slot");

    let raw_json = std::fs::read_to_string(&index_path).expect("read credentials.json");
    for secret in [single_secret, r2_key_id, r2_secret] {
        assert!(
            !raw_json.contains(secret),
            "credentials.json must never contain plaintext secret values:\n{raw_json}"
        );
    }

    // Opaque item IDs must be stored in SecretStore, not labels or env var names.
    match &single.kind {
        CredentialKind::Single { item_id, .. } => {
            assert_ne!(item_id, &single.label);
            assert_ne!(item_id, "OPENAI_API_KEY");
            assert_eq!(
                store.get(item_id).expect("read single"),
                Some(single_secret.to_string())
            );
        }
        CredentialKind::Group { .. } => panic!("expected Single entry"),
    }
    match &group.kind {
        CredentialKind::Group { slots, .. } => {
            assert_eq!(
                store.get(&slots["key_id"]).expect("read key_id"),
                Some(r2_key_id.to_string())
            );
            assert_eq!(
                store.get(&slots["secret"]).expect("read secret"),
                Some(r2_secret.to_string())
            );
        }
        CredentialKind::Single { .. } => panic!("expected Group entry"),
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&index_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "credentials.json must be mode 0600 on Unix, got {mode:#o}"
        );
    }

    // Reloading from disk preserves metadata and bindings; updating and deleting clean up properly.
    let mut reloaded = CredentialsVault::load(index_path.clone(), store.clone()).expect("reload");
    assert_eq!(reloaded.index().entries.len(), 2);
    assert_eq!(reloaded.index().protocol_bindings.len(), 1);

    let updated = reloaded
        .update(
            &single.id,
            CredentialUpdate {
                label: Some("OpenAI rotated".to_string()),
                single_value: Some(Zeroizing::new("sk-live-rotated-value-112233".to_string())),
                ..CredentialUpdate::default()
            },
        )
        .expect("update single");
    assert_eq!(updated.label, "OpenAI rotated");
    let raw_after_update = std::fs::read_to_string(&index_path).expect("read after update");
    assert!(!raw_after_update.contains("sk-live-rotated-value-112233"));

    assert!(reloaded.delete(&single.id).expect("delete single"));
    assert!(reloaded.delete(&group.id).expect("delete group"));
    assert!(reloaded.index().entries.is_empty());
    assert!(
        reloaded.index().protocol_bindings.is_empty(),
        "deleting credentials must prune all dangling protocol bindings"
    );
    assert!(
        store.is_empty(),
        "deleting credentials must remove all underlying Keychain items"
    );
}

#[test]
fn explicit_wins_unbound_protocol_receives_no_keychain_secrets() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let index_path = tmp.path().join("credentials.json");
    let proto_dir = tmp.path().join("third_party_proto");
    write_protocol(
        &proto_dir,
        "name: third_party\nengine: duckdb\nsteps:\n  - name: call_api\n    command: echo ok\n    secrets: [OPENAI_API_KEY]\n",
        &[],
    );
    let manifest = Manifest::load(&proto_dir).expect("manifest loads");

    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::load(index_path, store.clone()).expect("load vault");
    let entry = vault
        .add_single(
            "Personal OpenAI",
            Some("OPENAI_API_KEY".to_string()),
            "sk-should-never-auto-inject-778899",
        )
        .expect("save secret");
    store.reset_get_count();

    // Explicit-wins invariant: matching variable name alone must inject nothing and never read Keychain.
    let databases = brightfield_shell::databases::SavedDatabases::in_memory();
    let unbound = vault
        .resolve_bound_secrets_for_run(&proto_dir, &manifest, &databases)
        .expect("resolve unbound");
    assert!(
        unbound.is_empty(),
        "unbound Protocol must receive zero Keychain secrets, got {unbound:?}"
    );
    assert_eq!(
        store.get_count(),
        0,
        "unbound Protocol must perform zero SecretStore::get reads"
    );

    // Explicitly binding grants only that Protocol access to the chosen item.
    vault
        .bind_protocol_var(&proto_dir, "OPENAI_API_KEY", &entry.id, None)
        .expect("bind OPENAI_API_KEY");
    let bound = vault
        .resolve_bound_secrets_for_run(&proto_dir, &manifest, &databases)
        .expect("resolve bound");
    assert_eq!(
        bound.get("OPENAI_API_KEY").map(String::as_str),
        Some("sk-should-never-auto-inject-778899")
    );
    assert_eq!(store.get_count(), 1);

    // Revoking the binding immediately stops injection again.
    assert!(vault
        .unbind_protocol_var(&proto_dir, "OPENAI_API_KEY")
        .expect("unbind"));
    store.reset_get_count();
    let after_unbind = vault
        .resolve_bound_secrets_for_run(&proto_dir, &manifest, &databases)
        .expect("resolve after unbind");
    assert!(after_unbind.is_empty());
    assert_eq!(store.get_count(), 0);
}

#[test]
fn beyond_edition_store_allows_httpfs_secrets_and_restricts_ai_and_azure() {
    let tmp = tempfile::tempdir().expect("tempdir");

    // Store edition allows all httpfs-backed top-level secrets (`s3`, `r2`, `gcs`, `http`, `huggingface`, `bearer`).
    let httpfs_dir = tmp.path().join("httpfs_secrets");
    write_protocol(
        &httpfs_dir,
        r#"name: httpfs_ok
engine: duckdb
secrets:
  my_s3:
    type: s3
    region: ap-southeast-2
    env:
      key_id: AWS_ACCESS_KEY_ID
      secret: AWS_SECRET_ACCESS_KEY
  my_r2:
    type: r2
    account_id: acct123
    env:
      key_id: R2_KEY_ID
      secret: R2_SECRET
  my_http:
    type: http
    env:
      bearer_token: HTTP_TOKEN
  my_bearer:
    type: bearer
    env:
      token: BEARER_TOKEN
steps:
  - name: query
    sql: models/query.sql
    secrets: [my_s3, my_r2, my_http, my_bearer]
"#,
        &[("models/query.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let httpfs_manifest = Manifest::load(&httpfs_dir).expect("httpfs manifest loads");
    assert_eq!(
        beyond_edition(&httpfs_dir, &httpfs_manifest, Edition::Managed),
        None,
        "Store edition must allow httpfs-backed secrets (s3, r2, http, bearer)"
    );

    // Store edition restricts `ai` secrets (requires unbundled community `ai` extension).
    let ai_dir = tmp.path().join("ai_secret");
    write_protocol(
        &ai_dir,
        r#"name: ai_proto
engine: duckdb
secrets:
  openai:
    type: ai
    provider: openai
    env:
      api_key: OPENAI_API_KEY
steps:
  - name: ask
    sql: models/ask.sql
    secrets: [openai]
"#,
        &[("models/ask.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let ai_manifest = Manifest::load(&ai_dir).expect("ai manifest loads");
    let ai_beyond = beyond_edition(&ai_dir, &ai_manifest, Edition::Managed)
        .expect("Store edition must restrict ai secrets");
    assert_eq!(ai_beyond.step, "ask");
    assert_eq!(ai_beyond.reason, Reason::Extension("ai".to_string()));
    assert_eq!(
        beyond_edition(&ai_dir, &ai_manifest, Edition::Full),
        None,
        "Full edition allows ai secrets"
    );

    // Store edition restricts `azure` secrets (requires unbundled `azure` extension),
    // including when declared at top-level even before a step references it.
    let azure_dir = tmp.path().join("azure_secret");
    write_protocol(
        &azure_dir,
        r#"name: azure_proto
engine: duckdb
secrets:
  blob:
    type: azure
    env:
      connection_string: AZURE_STORAGE_CONNECTION_STRING
steps:
  - name: pull_blob
    sql: models/pull_blob.sql
    secrets: [blob]
"#,
        &[("models/pull_blob.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let azure_manifest = Manifest::load(&azure_dir).expect("azure manifest loads");
    let azure_beyond = beyond_edition(&azure_dir, &azure_manifest, Edition::Managed)
        .expect("Store edition must restrict azure secrets");
    assert_eq!(azure_beyond.step, "pull_blob");
    assert_eq!(azure_beyond.reason, Reason::Extension("azure".to_string()));
    assert_eq!(
        beyond_edition(&azure_dir, &azure_manifest, Edition::Full),
        None,
        "Full edition allows azure secrets"
    );

    // Top-level unreferenced `azure` secret is still caught in Store edition.
    let unref_azure_dir = tmp.path().join("unref_azure_secret");
    write_protocol(
        &unref_azure_dir,
        r#"name: unref_azure
engine: duckdb
secrets:
  blob:
    type: azure
    env:
      connection_string: AZURE_STORAGE_CONNECTION_STRING
steps:
  - name: plain
    sql: models/plain.sql
"#,
        &[("models/plain.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let unref_manifest = Manifest::load(&unref_azure_dir).expect("unref azure loads");
    let unref_beyond = beyond_edition(&unref_azure_dir, &unref_manifest, Edition::Managed)
        .expect("Store edition must restrict unreferenced top-level azure secrets");
    assert_eq!(
        unref_beyond.reason,
        Reason::SecretExtension {
            name: "blob".to_string(),
            extension: "azure".to_string(),
        }
    );
    assert_eq!(
        sentence(&unref_beyond),
        "The secret blob needs the DuckDB extension azure, which this edition cannot load."
    );
}

#[test]
fn beyond_edition_store_restricts_unbundled_step_extensions_and_connections() {
    let tmp = tempfile::tempdir().expect("tempdir");

    // Step declaring an unbundled extension (`extensions: [snowflake]`) is beyond Store edition,
    // while built-in extensions (`spatial`, `httpfs`, `postgres`, `mysql`) are allowed.
    let ext_ok_dir = tmp.path().join("ext_builtin");
    write_protocol(
        &ext_ok_dir,
        "name: ext_ok\nengine: duckdb\nsteps:\n  - name: geo\n    sql: models/geo.sql\n    extensions: [spatial, httpfs, postgres, mysql]\n",
        &[("models/geo.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let ext_ok_manifest = Manifest::load(&ext_ok_dir).expect("builtin extensions manifest loads");
    assert_eq!(
        beyond_edition(&ext_ok_dir, &ext_ok_manifest, Edition::Managed),
        None
    );

    let ext_sf_dir = tmp.path().join("ext_snowflake");
    write_protocol(
        &ext_sf_dir,
        "name: ext_sf\nengine: duckdb\nsteps:\n  - name: pull\n    sql: models/pull.sql\n    extensions: [snowflake]\n",
        &[("models/pull.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let ext_sf_manifest = Manifest::load(&ext_sf_dir).expect("snowflake extension manifest loads");
    let ext_sf_beyond = beyond_edition(&ext_sf_dir, &ext_sf_manifest, Edition::Managed)
        .expect("Store edition must restrict step extensions: [snowflake]");
    assert_eq!(ext_sf_beyond.step, "pull");
    assert_eq!(
        ext_sf_beyond.reason,
        Reason::Extension("snowflake".to_string())
    );
    assert_eq!(
        beyond_edition(&ext_sf_dir, &ext_sf_manifest, Edition::Full),
        None
    );

    // Step bound to a Snowflake connection (even with credentials unset in env) is beyond Store.
    let conn_sf_dir = tmp.path().join("conn_snowflake");
    write_protocol(
        &conn_sf_dir,
        r#"name: conn_sf
engine: duckdb
connections:
  warehouse:
    type: snowflake
    host: acme.snowflakecomputing.com
    database: analytics
    credentials:
      user: SF_USER
      password: SF_PASSWORD
steps:
  - name: query_sf
    sql: models/query_sf.sql
    connection: warehouse
"#,
        &[("models/query_sf.sql", "SELECT 1 AS x;\n")],
    );
    let conn_sf_manifest = Manifest::load(&conn_sf_dir).expect("snowflake connection loads");
    let conn_sf_beyond = beyond_edition(&conn_sf_dir, &conn_sf_manifest, Edition::Managed)
        .expect("Store edition must restrict snowflake connection");
    assert_eq!(conn_sf_beyond.step, "query_sf");
    assert_eq!(
        conn_sf_beyond.reason,
        Reason::Extension("snowflake".to_string())
    );
    assert_eq!(
        beyond_edition(&conn_sf_dir, &conn_sf_manifest, Edition::Full),
        None
    );

    // Unreferenced top-level Snowflake connection and non-DuckDB `engine: snowflake` are also beyond Store.
    let unref_sf_dir = tmp.path().join("unref_conn_snowflake");
    write_protocol(
        &unref_sf_dir,
        r#"name: unref_sf
engine: duckdb
connections:
  warehouse:
    type: snowflake
    host: acme.snowflakecomputing.com
steps:
  - name: local
    sql: models/local.sql
"#,
        &[("models/local.sql", "CREATE TABLE t AS SELECT 1 AS x;\n")],
    );
    let unref_sf_manifest = Manifest::load(&unref_sf_dir).expect("unref snowflake loads");
    let unref_sf_beyond = beyond_edition(&unref_sf_dir, &unref_sf_manifest, Edition::Managed)
        .expect("Store edition must restrict unreferenced top-level snowflake connection");
    assert_eq!(unref_sf_beyond.step, "connections.warehouse");
    assert_eq!(
        unref_sf_beyond.reason,
        Reason::ConnectionExtension {
            name: "warehouse".to_string(),
            extension: "snowflake".to_string(),
        }
    );
    assert_eq!(
        sentence(&unref_sf_beyond),
        "The connection warehouse needs the DuckDB extension snowflake, which this edition cannot load."
    );

    let engine_sf_dir = tmp.path().join("engine_snowflake");
    write_protocol(
        &engine_sf_dir,
        "name: engine_sf\nengine: snowflake\nsteps:\n  - name: query\n    sql: models/query.sql\n",
        &[("models/query.sql", "SELECT 1 AS x;\n")],
    );
    let engine_sf_manifest = Manifest::load(&engine_sf_dir).expect("engine snowflake loads");
    let engine_sf_beyond = beyond_edition(&engine_sf_dir, &engine_sf_manifest, Edition::Managed)
        .expect("Store edition must restrict engine: snowflake");
    assert_eq!(engine_sf_beyond.step, "query");
    assert_eq!(
        engine_sf_beyond.reason,
        Reason::Extension("snowflake".to_string())
    );
    assert_eq!(
        beyond_edition(&engine_sf_dir, &engine_sf_manifest, Edition::Full),
        None
    );

    // Built-in connection types (`sqlite`, `duckdb`, `ducklake`, `postgres`, `mysql`) remain allowed in Store edition.
    let conn_builtin_dir = tmp.path().join("conn_builtin");
    write_protocol(
        &conn_builtin_dir,
        r#"name: conn_builtin
engine: duckdb
connections:
  crm:
    type: sqlite
    path: data/crm.sqlite
  app_db:
    type: postgres
    host: db.example.internal
    database: app
    credentials:
      user: PG_USER
      password: PG_PASSWORD
  shop_db:
    type: mysql
    host: mysql.example.internal
    database: shop
    credentials:
      user: MYSQL_USER
      password: MYSQL_PASSWORD
steps:
  - name: read_crm
    sql: models/read_crm.sql
    connection: crm
  - name: read_pg
    sql: models/read_pg.sql
    connection: app_db
  - name: read_my
    sql: models/read_my.sql
    connection: shop_db
"#,
        &[
            ("models/read_crm.sql", "SELECT 1 AS x;\n"),
            ("models/read_pg.sql", "SELECT 1 AS x;\n"),
            ("models/read_my.sql", "SELECT 1 AS x;\n"),
        ],
    );
    let conn_builtin_manifest =
        Manifest::load(&conn_builtin_dir).expect("built-in connections load");
    assert_eq!(
        beyond_edition(&conn_builtin_dir, &conn_builtin_manifest, Edition::Managed),
        None
    );
}

#[test]
fn run_begin_with_secrets_pipes_over_stdin_without_temp_files_and_scrubs_log() {
    let mut env = ScopedEnv::lock();
    let root = tempfile::tempdir().expect("tempdir");
    let home = root.path().join("home");
    let proto_dir = root.path().join("proto");
    let db_dir = root.path().join("db");
    let fetch_cache = root.path().join("fetch-cache");
    let history_dir = root.path().join("history");
    std::fs::create_dir_all(&home).unwrap();
    env.set("HOME", &home);
    env.set("ARCFORM_DB_DIR", &db_dir);
    env.set("ARCFORM_FETCH_CACHE", &fetch_cache);
    env.set("ARCFORM_HISTORY_DIR", &history_dir);
    env.remove("BRIDGE_API_TOKEN");

    let secret_value = "bf-bridge-secret-token-739184625";
    let server = AuthCaptureServer::start(b"id,value\n1,ok\n".to_vec());
    let endpoint = server.url("/protected.csv");

    let manifest_yaml = format!(
        r#"name: secrets_stdin_bridge
engine: duckdb
steps:
  - name: fetch_protected
    op: http_fetch@1
    with:
      url: "{endpoint}"
      out: build/protected.csv
      headers_env:
        Authorization:
          env: BRIDGE_API_TOKEN
          prefix: "Bearer "
  - name: echo_secret
    command: 'test -n "$BRIDGE_API_TOKEN" && printf "leaked=%s\n" "$BRIDGE_API_TOKEN"'
    secrets: [BRIDGE_API_TOKEN]
    depends_on: [fetch_protected]
"#
    );
    write_protocol(&proto_dir, &manifest_yaml, &[]);
    let manifest = Manifest::load(&proto_dir).expect("manifest loads");

    // Store secret in MemorySecretStore, explicitly bind to this Protocol, and resolve for run.
    let store = Arc::new(MemorySecretStore::new());
    let mut vault =
        CredentialsVault::load(root.path().join("credentials.json"), store).expect("load vault");
    let entry = vault
        .add_single("Bridge API", Some("BRIDGE_API_TOKEN".into()), secret_value)
        .expect("add secret");
    vault
        .bind_protocol_var(&proto_dir, "BRIDGE_API_TOKEN", &entry.id, None)
        .expect("bind");
    let resolved = vault
        .resolve_bound_secrets_for_run(
            &proto_dir,
            &manifest,
            &brightfield_shell::databases::SavedDatabases::in_memory(),
        )
        .expect("resolve");
    assert_eq!(resolved.len(), 1);

    let finished = Run::begin_with_secrets(&runner(), &proto_dir, resolved, || {}).wait();
    assert!(
        finished.succeeded,
        "Run::begin_with_secrets must succeed (exit 0):\n{}",
        finished.log
    );
    assert!(
        finished.record.is_some(),
        "successful run must produce a run record:\n{}",
        finished.log
    );

    // 1. Verify the secret genuinely reached the step over --secrets-stdin -> HTTP header.
    let requests = server.requests();
    assert_eq!(
        requests.len(),
        1,
        "expected exactly one HTTP request, got {requests:?}"
    );
    let auth_header_present = requests[0]
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&format!("authorization: Bearer {secret_value}")));
    assert!(
        auth_header_present,
        "http_fetch must receive the injected Bearer token from --secrets-stdin:\n{}",
        requests[0]
    );

    // 2. Verify zero secret bytes survive in Finished.log (and that echo_secret's output was scrubbed).
    assert!(
        !finished.log.contains(secret_value),
        "Finished.log must not contain raw secret bytes:\n{}",
        finished.log
    );

    // 3. Verify zero secret bytes survive in any run record or stream under build/.arcform/runs/.
    let run_files = collect_all_files(&runs_dir(&proto_dir));
    assert!(
        !run_files.is_empty(),
        "expected at least one run record under build/.arcform/runs/"
    );
    for file in &run_files {
        let content = std::fs::read_to_string(file).expect("read run artefact");
        assert!(
            !content.contains(secret_value),
            "run artefact {} must not contain raw secret bytes",
            file.display()
        );
    }

    // 4. Verify zero temp secret files were left behind anywhere in the Protocol directory,
    // and zero files anywhere in the Protocol directory contain raw secret bytes.
    let all_proto_files: BTreeSet<PathBuf> = collect_all_files(&proto_dir)
        .into_iter()
        .map(|p| p.strip_prefix(&proto_dir).unwrap().to_path_buf())
        .collect();
    for rel in &all_proto_files {
        let rel_str = rel.to_string_lossy();
        let allowed = rel_str == "arcform.yaml"
            || rel_str == "build/protected.csv"
            || rel_str == "build/protected.csv.arcmeta"
            || rel_str == "build/.arcform/brightfield-run.lock"
            || rel_str.starts_with("build/.arcform/runs/");
        assert!(
            allowed,
            "unexpected file (possible temp secret residue) in Protocol folder: {rel_str} (all files: {all_proto_files:?})"
        );
        let content = std::fs::read_to_string(proto_dir.join(rel)).expect("read protocol file");
        assert!(
            !content.contains(secret_value),
            "protocol file {rel_str} must not contain raw secret bytes"
        );
        assert!(
            !rel_str.ends_with("brightfield-run.lock") || content.is_empty(),
            "the file a run locks must hold nothing"
        );
    }
}

#[test]
fn run_begin_with_empty_secrets_runs_without_secrets_stdin() {
    let mut env = ScopedEnv::lock();
    let root = tempfile::tempdir().expect("tempdir");
    let home = root.path().join("home");
    let proto_dir = root.path().join("proto");
    let db_dir = root.path().join("db");
    let history_dir = root.path().join("history");
    std::fs::create_dir_all(&home).unwrap();
    env.set("HOME", &home);
    env.set("ARCFORM_DB_DIR", &db_dir);
    env.set("ARCFORM_HISTORY_DIR", &history_dir);

    write_protocol(
        &proto_dir,
        "name: no_secrets\nengine: duckdb\nsteps:\n  - name: ok\n    command: echo plain\n",
        &[],
    );

    let finished = Run::begin_with_secrets(&runner(), &proto_dir, BTreeMap::new(), || {}).wait();
    assert!(
        finished.succeeded,
        "Run::begin_with_secrets with an empty map must succeed:\n{}",
        finished.log
    );
    assert!(finished.record.is_some());
}
