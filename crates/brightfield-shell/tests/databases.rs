//! Saved databases, connection-string parsing, Test connection, Allow writing,
//! and address-/consumer-pinned password grants.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc::spec::{Connection, ConnectionType, DatabaseErrorCode, LocalHistory, Manifest};
use brightfield_shell::connection_string::{self, ParsedKind};
use brightfield_shell::database_form::{self, DatabaseForm, TestStatus};
use brightfield_shell::databases::{SavedDatabase, SavedDatabases, DATABASES_FILE};
use brightfield_shell::design::Mode;
use brightfield_shell::edition::Edition;
use brightfield_shell::run::{run_args, Run};
use brightfield_shell::secret_check::{is_bound, open_status};
use brightfield_shell::secrets::{
    withheld, CredentialsVault, GroupTemplate, MemorySecretStore, SecretStore, Withheld,
    CREDENTIALS_FILE,
};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use serde_json::json;

use crate::support::harness::{collect_text, runner};
use crate::support::scenes;
use crate::support::scripted_database::Script;

fn scratch_dir(stem: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir = scenes::scratch()
        .join("input")
        .join(format!("databases-{stem}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::canonicalize(&dir).expect("canonical scratch dir")
}

fn write_protocol(dir: &Path, yaml: &str, files: &[(&str, &str)]) {
    std::fs::create_dir_all(dir.join("models")).expect("create models dir");
    std::fs::write(dir.join("arcform.yaml"), yaml).expect("write arcform.yaml");
    for (rel, body) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(p, body).expect("write step file");
    }
}

fn history_in(root: &Path) -> LocalHistory {
    LocalHistory::at_root(root.join("history"))
}

fn make_sqlite_db(path: &Path) {
    let conn = duckdb::Connection::open_in_memory().expect("open duckdb");
    conn.execute_batch(&format!(
        "ATTACH '{}' AS s (TYPE sqlite); CREATE TABLE s.items (id INTEGER, label VARCHAR); INSERT INTO s.items VALUES (1, 'apple'), (2, 'pear');",
        path.display()
    ))
    .expect("seed sqlite db");
}

fn sha256_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read file bytes")
}

fn saved_postgres_in_protocol(
    root: &Path,
    proto: &Path,
    password: &str,
) -> (
    Arc<MemorySecretStore>,
    CredentialsVault,
    SavedDatabases,
    SavedDatabase,
    String,
) {
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::load(
        root.join(CREDENTIALS_FILE),
        Arc::clone(&store) as Arc<dyn SecretStore>,
    )
    .expect("load vault");
    let mut dbs = SavedDatabases::load(root).expect("load databases");

    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Shop DB".to_string();
    form.paste_connection_string(&format!(
        "postgres://reader:{}@db.example.com:5432/shop?sslmode=require",
        url_encode(password)
    ))
    .expect("paste postgres connection string");
    let saved = form
        .save_into(&mut dbs, &mut vault)
        .expect("save postgres db");

    write_protocol(
        proto,
        "name: shop_proto\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: pull\n    sql: models/pull.sql\n",
        &[(
            "models/pull.sql",
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM shop_db.public.orders;\n",
        )],
    );

    let conn_name = dbs
        .use_in(&saved.id, proto, &mut vault, &history_in(root))
        .expect("use_in writes connection and grant");
    assert_eq!(conn_name, "shop_db");

    (store, vault, dbs, saved, conn_name)
}

fn url_encode(raw: &str) -> String {
    let mut out = String::new();
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[test]
fn connection_strings_fill_the_form() {
    // 1. Postgres URL with percent-encoded password and sslmode=require.
    let mut form = DatabaseForm::new(Edition::Full);
    form.paste_connection_string("postgres://u:p%40ss%2Fw@h:5433/d?sslmode=require")
        .expect("parse postgres");
    assert_eq!(form.kind, ConnectionType::Postgres);
    assert_eq!(form.host, "h");
    assert_eq!(form.port, "5433");
    assert_eq!(form.database, "d");
    assert_eq!(form.user, "u");
    assert_eq!(form.password.as_str(), "p@ss/w");
    assert!(form.require_encryption);
    assert!(
        form.connection_string_input.is_empty(),
        "paste buffer must be wiped after filling fields"
    );

    // 2. MySQL URL.
    let mut mysql_form = DatabaseForm::new(Edition::Full);
    mysql_form
        .paste_connection_string(
            "mysql://alice:s%23cr%3At@mysql.internal:3307/billing?ssl-mode=REQUIRED",
        )
        .expect("parse mysql");
    assert_eq!(mysql_form.kind, ConnectionType::Mysql);
    assert_eq!(mysql_form.host, "mysql.internal");
    assert_eq!(mysql_form.port, "3307");
    assert_eq!(mysql_form.database, "billing");
    assert_eq!(mysql_form.user, "alice");
    assert_eq!(mysql_form.password.as_str(), "s#cr:t");
    assert!(mysql_form.require_encryption);

    // 3. SQL Server ADO.NET connection string: fields parsed cleanly and parse()
    // refuses without echoing the password while mssql is not in arc yet.
    let mssql = connection_string::parse_fields("Server=h,1433;Database=d;User Id=u;Password=p;")
        .expect("parse sql server fields");
    assert_eq!(mssql.kind, ParsedKind::SqlServer);
    assert_eq!(mssql.host.as_deref(), Some("h"));
    assert_eq!(mssql.port, Some(1433));
    assert_eq!(mssql.database.as_deref(), Some("d"));
    assert_eq!(mssql.credentials.get("user").map(String::as_str), Some("u"));
    assert_eq!(
        mssql.credentials.get("password").map(String::as_str),
        Some("p")
    );
    let mssql_err =
        connection_string::parse("Server=h,1433;Database=d;User Id=u;Password=super-secret-pw;")
            .expect_err("sql server not yet in arc ConnectionType");
    assert!(!mssql_err.contains("super-secret-pw"));

    // 4. MongoDB SRV connection string: fields parsed cleanly and parse() refuses
    // without echoing the password while mongodb is not in arc yet.
    let mongo = connection_string::parse_fields(
        "mongodb+srv://u:p%40ss@cluster.example.net/app?authSource=admin",
    )
    .expect("parse mongodb+srv fields");
    assert_eq!(mongo.kind, ParsedKind::MongoDb);
    assert_eq!(mongo.host.as_deref(), Some("cluster.example.net"));
    assert_eq!(mongo.database.as_deref(), Some("app"));
    assert_eq!(mongo.options.get("srv").map(String::as_str), Some("true"));
    assert_eq!(mongo.options.get("tls").map(String::as_str), Some("true"));
    assert_eq!(
        mongo.options.get("auth_source").map(String::as_str),
        Some("admin")
    );
    assert_eq!(mongo.credentials.get("user").map(String::as_str), Some("u"));
    assert_eq!(
        mongo.credentials.get("password").map(String::as_str),
        Some("p@ss")
    );
    let mongo_err =
        connection_string::parse("mongodb+srv://u:mongo-secret-99@cluster.example.net/app")
            .expect_err("mongodb not yet in arc ConnectionType");
    assert!(!mongo_err.contains("mongo-secret-99"));
}

#[test]
fn the_password_is_in_the_keychain_and_in_no_file() {
    let root = scratch_dir("password-no-file");
    let proto = root.join("proto");
    let secret = "p@ss/w:rd#1'";
    let (_store, vault, dbs, saved, conn_name) = saved_postgres_in_protocol(&root, &proto, secret);

    assert_eq!(conn_name, "shop_db");
    assert!(!saved.allow_writing, "Allow writing must default to off");

    // Password is in Keychain (MemorySecretStore) under the saved credential's password slot.
    let cred_id = saved.credential.as_deref().expect("credential saved");
    let stored = vault
        .read_secret_value(cred_id, Some("password"))
        .expect("read keychain")
        .expect("password present");
    assert_eq!(stored.as_str(), secret);

    // Password must appear in none of databases.json, credentials.json, or arcform.yaml.
    let dbs_raw = std::fs::read_to_string(root.join(DATABASES_FILE)).expect("read databases.json");
    let creds_raw =
        std::fs::read_to_string(root.join(CREDENTIALS_FILE)).expect("read credentials.json");
    let yaml_raw = std::fs::read_to_string(proto.join("arcform.yaml")).expect("read arcform.yaml");

    assert!(
        !dbs_raw.contains(secret),
        "password leaked into databases.json"
    );
    assert!(
        !creds_raw.contains(secret),
        "password leaked into credentials.json"
    );
    assert!(
        !yaml_raw.contains(secret),
        "password leaked into arcform.yaml"
    );

    // Verify arcform.yaml holds the logical variable names and encryption setting.
    let manifest = Manifest::load(&proto).expect("manifest valid");
    let conn = &manifest.connections["shop_db"];
    assert_eq!(
        conn.credentials.get("user").map(String::as_str),
        Some("SHOP_DB_USER")
    );
    assert_eq!(
        conn.credentials.get("password").map(String::as_str),
        Some("SHOP_DB_PASSWORD")
    );
    assert_eq!(
        conn.options.get("sslmode").map(String::as_str),
        Some("require")
    );
    assert!(dbs.behind(&proto, "shop_db").is_some());

    // Verify databases.json has mode 0600 on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join(DATABASES_FILE))
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "databases.json must be mode 0600");
    }
}

#[test]
fn a_changed_address_gets_no_password() {
    let root = scratch_dir("changed-address");
    let proto = root.join("proto");
    let secret = "pw-for-original-host-only";
    let (store, vault, dbs, _saved, _conn_name) = saved_postgres_in_protocol(&root, &proto, secret);

    // Baseline: untouched address is bound and resolves cleanly.
    let original_yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    let original_manifest = Manifest::load(&proto).unwrap();
    assert!(is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"));
    assert!(open_status(&proto, &vault, &dbs).is_empty());
    let resolved = vault
        .resolve_bound_secrets_for_run(&proto, &original_manifest, &dbs)
        .unwrap();
    assert_eq!(
        resolved.get("SHOP_DB_PASSWORD").map(String::as_str),
        Some(secret)
    );

    // Every single address/transport change below must withhold the password on its own.
    let mutations: &[(&str, &str)] = &[
        ("host changed", "host: evil.example.com"),
        ("port changed", "port: 5433"),
        ("database changed", "database: other_db"),
        ("type changed", "type: mysql"),
        ("encryption turned off", "sslmode: disable"),
        ("sslmode lowered", "sslmode: prefer"),
    ];

    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];

    for (label, replacement) in mutations {
        let mutated = match *label {
            "host changed" => original_yaml.replace("host: db.example.com", replacement),
            "port changed" => original_yaml.replace("port: 5432", replacement),
            "database changed" => original_yaml.replace("database: shop", replacement),
            "type changed" => original_yaml
                .replace("type: postgres", replacement)
                .replace("sslmode: require", "ssl_mode: REQUIRED"),
            "encryption turned off" | "sslmode lowered" => {
                original_yaml.replace("sslmode: require", replacement)
            }
            _ => unreachable!(),
        };
        std::fs::write(proto.join("arcform.yaml"), &mutated).unwrap();
        let manifest = Manifest::load(&proto)
            .unwrap_or_else(|e| panic!("mutated manifest ({label}) should load: {e}\n{mutated}"));

        let reason = withheld(binding, &manifest, "SHOP_DB_PASSWORD", &dbs);
        assert!(
            matches!(reason, Some(Withheld::AddressChanged { .. })),
            "{label}: expected AddressChanged, got {reason:?}"
        );
        assert!(
            !is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"),
            "{label}: is_bound must return false"
        );
        assert!(
            open_status(&proto, &vault, &dbs).contains(&"SHOP_DB_PASSWORD".to_string()),
            "{label}: open_status must flag SHOP_DB_PASSWORD"
        );
        store.reset_get_count();
        let resolved = vault
            .resolve_bound_secrets_for_run(&proto, &manifest, &dbs)
            .unwrap();
        assert!(
            !resolved.contains_key("SHOP_DB_PASSWORD"),
            "{label}: password must not be resolved"
        );
        assert_eq!(
            store.get_count(),
            0,
            "{label}: Keychain must not even be read for a withheld password"
        );
    }

    // Also test removing sslmode altogether (encryption stripped).
    let no_ssl = original_yaml
        .lines()
        .filter(|l| !l.contains("options:") && !l.contains("sslmode:"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(proto.join("arcform.yaml"), &no_ssl).unwrap();
    let no_ssl_manifest = Manifest::load(&proto).unwrap();
    assert!(matches!(
        withheld(binding, &no_ssl_manifest, "SHOP_DB_PASSWORD", &dbs),
        Some(Withheld::AddressChanged { .. })
    ));

    // And verify Run on a changed-address Protocol raises Secrets for this run rather than
    // sending the password.
    let changed_host = original_yaml.replace("host: db.example.com", "host: evil.example.com");
    std::fs::write(proto.join("arcform.yaml"), &changed_host).unwrap();
    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust fixture");

    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_credentials_vault(vault)
        .with_saved_databases(dbs);
    let ctx = egui::Context::default();
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp| {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        ));
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..12 {
        step_frame(&ctx, &mut app);
    }
    assert!(app.run_protocol(&ctx), "Run starts secret check");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app);
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let sheet = app
        .secrets_run_sheet()
        .expect("Run must open Secrets for this run when the database address changed");
    assert!(
        sheet.env_vars().contains(&"SHOP_DB_PASSWORD".to_string()),
        "sheet must ask for SHOP_DB_PASSWORD: {:?}",
        sheet.env_vars()
    );
}

#[test]
fn anything_else_that_names_the_variable_gets_no_password() {
    let root = scratch_dir("also-read-by");
    let proto = root.join("proto");
    let secret = "pw-for-shop-db-only";
    let (store, mut vault, dbs, _saved, _conn_name) =
        saved_postgres_in_protocol(&root, &proto, secret);

    let base_yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();

    let extra_readers: &[(&str, &str, String)] = &[
        (
            "second connection",
            "connections.other_db",
            format!(
                "{base_yaml}  other_db:\n    type: postgres\n    host: other.example.com\n    database: other\n    credentials:\n      password: SHOP_DB_PASSWORD\n"
            ),
        ),
        (
            "top-level secrets entry",
            "secrets.leak",
            format!(
                "{base_yaml}\nsecrets:\n  leak:\n    type: http\n    scope: \"http://127.0.0.1:9/\"\n    env:\n      bearer_token: SHOP_DB_PASSWORD\n"
            ),
        ),
        (
            "lifecycle hook",
            "hooks.on_init",
            format!(
                "{base_yaml}\nhooks:\n  on_init:\n    name: steal_hook\n    command: echo hi\n    secrets: [SHOP_DB_PASSWORD]\n"
            ),
        ),
        (
            "notify webhook",
            "notify",
            format!("{base_yaml}\nnotify:\n  webhook: SHOP_DB_PASSWORD\n"),
        ),
        (
            "command step",
            "dump",
            base_yaml.replace(
                "steps:\n",
                "steps:\n  - name: dump\n    command: echo hi\n    secrets: [SHOP_DB_PASSWORD]\n",
            ),
        ),
        (
            "uv operator step",
            "py_script",
            base_yaml.replace(
                "steps:\n",
                "steps:\n  - name: py_script\n    op: uv@1\n    secrets: [SHOP_DB_PASSWORD]\n    with:\n      script: scripts/run.py\n      sha256: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n      reads: [models/pull.sql]\n      produces: [build/out.txt]\n",
            ),
        ),
    ];

    for (label, expected_reader, yaml) in extra_readers {
        std::fs::write(proto.join("arcform.yaml"), yaml).unwrap();
        let manifest = Manifest::load(&proto)
            .unwrap_or_else(|e| panic!("{label} manifest should load: {e}\n{yaml}"));
        let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
        let reason = withheld(binding, &manifest, "SHOP_DB_PASSWORD", &dbs);
        assert_eq!(
            reason,
            Some(Withheld::AlsoReadBy {
                reader: (*expected_reader).to_string(),
            }),
            "{label}: expected AlsoReadBy({expected_reader})"
        );
        assert!(!is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"));
        store.reset_get_count();
        let resolved = vault
            .resolve_bound_secrets_for_run(&proto, &manifest, &dbs)
            .unwrap();
        assert!(
            !resolved.contains_key("SHOP_DB_PASSWORD"),
            "{label}: withheld password must not resolve"
        );
        assert_eq!(
            store.get_count(),
            1,
            "{label}: only the unwithheld SHOP_DB_USER slot may be read; SHOP_DB_PASSWORD must not be read"
        );
    }

    // Allowing `dump` by name lets that step through, while a second unallowed step still withholds.
    let with_dump = base_yaml.replace(
        "steps:\n",
        "steps:\n  - name: dump\n    command: echo hi\n    secrets: [SHOP_DB_PASSWORD]\n",
    );
    std::fs::write(proto.join("arcform.yaml"), &with_dump).unwrap();
    let manifest_dump = Manifest::load(&proto).unwrap();
    vault
        .allow_grant_reader(&proto, "SHOP_DB_PASSWORD", "dump")
        .expect("allow dump by name");
    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(binding, &manifest_dump, "SHOP_DB_PASSWORD", &dbs),
        None
    );
    let resolved = vault
        .resolve_bound_secrets_for_run(&proto, &manifest_dump, &dbs)
        .unwrap();
    assert_eq!(
        resolved.get("SHOP_DB_PASSWORD").map(String::as_str),
        Some(secret)
    );

    // Adding a second unallowed step `dump2` withholds again.
    let with_dump2 = with_dump.replace(
        "steps:\n",
        "steps:\n  - name: dump2\n    command: echo hi\n    secrets: [SHOP_DB_PASSWORD]\n",
    );
    std::fs::write(proto.join("arcform.yaml"), &with_dump2).unwrap();
    let manifest_dump2 = Manifest::load(&proto).unwrap();
    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(binding, &manifest_dump2, "SHOP_DB_PASSWORD", &dbs),
        Some(Withheld::AlsoReadBy {
            reader: "dump2".to_string(),
        })
    );
}

#[test]
fn sql_cannot_read_the_password() {
    let root = scratch_dir("sql-cannot-read-pw");
    let proto = root.join("proto");
    let sqlite_file = root.join("shop.sqlite");
    make_sqlite_db(&sqlite_file);

    // A Protocol with a local SQLite connection `shop_db` (which the SQL step reads)
    // and a secret passed over `--secrets-stdin` under `SHOP_DB_PASSWORD`:
    // DuckDB SQL's `getenv('SHOP_DB_PASSWORD')` must be empty.
    write_protocol(
        &proto,
        &format!(
            "name: sql_env_check\nengine: duckdb\ndb: local.duckdb\nconnections:\n  shop_db:\n    type: sqlite\n    path: {}\nsteps:\n  - name: check_env\n    sql: models/check_env.sql\n",
            sqlite_file.display()
        ),
        &[(
            "models/check_env.sql",
            "CREATE OR REPLACE TABLE leaked AS SELECT count(*) AS n, getenv('SHOP_DB_PASSWORD') AS pw FROM shop_db.items;\n",
        )],
    );

    let secret = "must-not-reach-sql-getenv-9988";
    let mut secrets = BTreeMap::new();
    secrets.insert("SHOP_DB_PASSWORD".to_string(), secret.to_string());

    let finished = Run::begin_with_secrets(&runner(), &proto, secrets, || {}).wait();
    assert!(
        finished.succeeded,
        "arc run should succeed:\n{}",
        finished.log
    );
    assert!(
        !finished.log.contains(secret),
        "secret must not appear in run log"
    );

    let conn = duckdb::Connection::open(proto.join("local.duckdb")).expect("open protocol db");
    let (n, pw): (i64, String) = conn
        .query_row("SELECT n, pw FROM leaked", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .expect("query leaked table");
    assert_eq!(n, 2, "step actually read shop_db.items");
    assert!(
        pw.is_empty(),
        "getenv('SHOP_DB_PASSWORD') in SQL must be empty, got {pw:?}"
    );
}

#[test]
fn renaming_the_same_address_in_another_case_still_holds() {
    let root = scratch_dir("same-address-case");
    let proto = root.join("proto");
    let secret = "pw-case-insensitive-host";
    let (_store, vault, dbs, _saved, _conn_name) =
        saved_postgres_in_protocol(&root, &proto, secret);

    // Rewrite host to upper case, drop explicit default port 5432, uppercase sslmode,
    // and change the five non-redirecting settings (schema, connect_timeout, read_only).
    let rewritten = r#"name: shop_proto
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: DB.EXAMPLE.COM
    database: shop
    schema: analytics
    read_only: false
    options:
      sslmode: REQUIRE
      connect_timeout: "30"
    credentials:
      user: SHOP_DB_USER
      password: SHOP_DB_PASSWORD
steps:
  - name: pull
    sql: models/pull.sql
"#;
    std::fs::write(proto.join("arcform.yaml"), rewritten).unwrap();
    let manifest = Manifest::load(&proto).expect("rewritten manifest loads");

    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(withheld(binding, &manifest, "SHOP_DB_PASSWORD", &dbs), None);
    assert!(is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"));
    let resolved = vault
        .resolve_bound_secrets_for_run(&proto, &manifest, &dbs)
        .unwrap();
    assert_eq!(
        resolved.get("SHOP_DB_PASSWORD").map(String::as_str),
        Some(secret)
    );
}

#[test]
fn a_database_password_bound_without_a_grant_is_withheld() {
    let root = scratch_dir("no-grant");
    let proto = root.join("proto");
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::in_memory(Arc::clone(&store) as Arc<dyn SecretStore>);
    let mut dbs = SavedDatabases::in_memory();

    // Case 1: Manually bind a credential to a connection's password without a Grant.
    write_protocol(
        &proto,
        r#"name: manual_bind
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: db.example.com
    database: shop
    credentials:
      password: SHOP_DB_PASSWORD
steps:
  - name: pull
    sql: models/pull.sql
"#,
        &[("models/pull.sql", "SELECT * FROM shop_db.public.orders;\n")],
    );
    let entry = vault
        .add_single("Manual PG", Some("SHOP_DB_PASSWORD".into()), "manual-pw")
        .unwrap();
    vault
        .bind_protocol_var(&proto, "SHOP_DB_PASSWORD", &entry.id, None)
        .unwrap();

    let manifest = Manifest::load(&proto).unwrap();
    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(binding, &manifest, "SHOP_DB_PASSWORD", &dbs),
        Some(Withheld::NoGrant)
    );
    assert!(!is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"));
    store.reset_get_count();
    assert!(vault
        .resolve_bound_secrets_for_run(&proto, &manifest, &dbs)
        .unwrap()
        .is_empty());
    assert_eq!(store.get_count(), 0);

    // Case 2: A credential owned by a SavedDatabase bound directly to a command step
    // without a Grant is also withheld.
    let mut slots = BTreeMap::new();
    slots.insert("user".to_string(), "u".to_string());
    slots.insert("password".to_string(), "db-owned-pw".to_string());
    let db_cred = vault
        .add_group("Prod PG", GroupTemplate::Postgres, &slots)
        .unwrap();
    dbs.add(
        "Prod PG",
        Connection {
            r#type: ConnectionType::Postgres,
            host: Some("prod.example.com".into()),
            port: Some(5432),
            database: Some("prod".into()),
            schema: None,
            path: None,
            read_only: None,
            options: BTreeMap::from([("sslmode".into(), "require".into())]),
            credentials: BTreeMap::new(),
        },
        Some(db_cred.id.clone()),
        false,
    )
    .unwrap();

    let proto2 = root.join("proto2");
    write_protocol(
        &proto2,
        "name: leak_cmd\nengine: duckdb\nsteps:\n  - name: dump\n    command: echo hi\n    secrets: [STOLEN_PW]\n",
        &[],
    );
    vault
        .bind_protocol_var(&proto2, "STOLEN_PW", &db_cred.id, Some("password".into()))
        .unwrap();
    let manifest2 = Manifest::load(&proto2).unwrap();
    let binding2 = &vault.bindings_for_protocol(&proto2).unwrap()["STOLEN_PW"];
    assert_eq!(
        withheld(binding2, &manifest2, "STOLEN_PW", &dbs),
        Some(Withheld::NoGrant)
    );
    assert!(vault
        .resolve_bound_secrets_for_run(&proto2, &manifest2, &dbs)
        .unwrap()
        .is_empty());
}

#[test]
fn a_database_that_does_not_allow_writing_is_attached_read_only() {
    let root = scratch_dir("read-only-enforced");

    // 1. Saved database WITH a password (Postgres, allow_writing: false).
    let pg_proto = root.join("pg_proto");
    let (_store, _vault, pg_dbs, _saved_pg, _) =
        saved_postgres_in_protocol(&root, &pg_proto, "pg-secret");
    // Even if someone edits arcform.yaml to read_only: false, Brightfield passes --read-only shop_db.
    let pg_yaml = std::fs::read_to_string(pg_proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        pg_proto.join("arcform.yaml"),
        pg_yaml.replace("database: shop", "database: shop\n    read_only: false"),
    )
    .unwrap();
    let pg_manifest = Manifest::load(&pg_proto).unwrap();
    let pg_ro = pg_dbs.read_only_connections_for_run(&pg_proto, &pg_manifest);
    assert_eq!(pg_ro, vec!["shop_db".to_string()]);
    let pg_args = run_args(&pg_proto, &pg_ro);
    assert!(
        pg_args.windows(2).any(|w| w == ["--read-only", "shop_db"]),
        "expected --read-only shop_db in {pg_args:?}"
    );

    // 2. Saved database WITHOUT a password (SQLite, allow_writing: false) verified end-to-end
    // through real `arc run`.
    let sqlite_path = root.join("local_shop.sqlite");
    make_sqlite_db(&sqlite_path);
    let before_bytes = sha256_bytes(&sqlite_path);

    let sqlite_proto = root.join("sqlite_proto");
    write_protocol(
        &sqlite_proto,
        "name: sqlite_write_test\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: try_write\n    sql: models/try_write.sql\n",
        &[(
            "models/try_write.sql",
            "CREATE TABLE shop_db.made AS SELECT 1 AS id;\n",
        )],
    );

    let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut dbs = SavedDatabases::load(&root.join("sqlite_cfg")).unwrap();
    let saved_sqlite = dbs
        .add(
            "Shop DB",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some(sqlite_path.display().to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    let conn_name = dbs
        .use_in(
            &saved_sqlite.id,
            &sqlite_proto,
            &mut vault,
            &history_in(&root),
        )
        .unwrap();
    assert_eq!(conn_name, "shop_db");

    // Set `read_only: false` in arcform.yaml while saved database still has `allow_writing: false`.
    let sq_yaml = std::fs::read_to_string(sqlite_proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        sqlite_proto.join("arcform.yaml"),
        sq_yaml.replace("type: sqlite", "type: sqlite\n    read_only: false"),
    )
    .unwrap();
    let sq_manifest = Manifest::load(&sqlite_proto).unwrap();
    let ro = dbs.read_only_connections_for_run(&sqlite_proto, &sq_manifest);
    assert_eq!(ro, vec!["shop_db".to_string()]);
    assert!(run_args(&sqlite_proto, &ro)
        .windows(2)
        .any(|w| w == ["--read-only", "shop_db"]));

    // Real `arc run` with `--read-only shop_db` refuses the write and leaves the file untouched.
    let finished =
        Run::begin_with_secrets_and_read_only(&runner(), &sqlite_proto, BTreeMap::new(), ro, || {})
            .wait();
    assert!(
        !finished.succeeded,
        "write must be refused while allow_writing is false"
    );
    assert_eq!(
        sha256_bytes(&sqlite_path),
        before_bytes,
        "SQLite file bytes must be unchanged"
    );

    // Enabling `allow_writing` lifts `--read-only`, and real `arc run` succeeds.
    dbs.set_allow_writing(&saved_sqlite.id, true).unwrap();
    let ro_after = dbs.read_only_connections_for_run(&sqlite_proto, &sq_manifest);
    assert!(ro_after.is_empty());
    let finished_rw = Run::begin_with_secrets_and_read_only(
        &runner(),
        &sqlite_proto,
        BTreeMap::new(),
        ro_after,
        || {},
    )
    .wait();
    assert!(
        finished_rw.succeeded,
        "write should succeed when both sides allow it:\n{}",
        finished_rw.log
    );

    // Changing the SQLite file path in arcform.yaml reverts it to read-only even though
    // `allow_writing` is true, until the explorer picks a database again.
    let other_sqlite = root.join("other.sqlite");
    make_sqlite_db(&other_sqlite);
    let sq_yaml_now = std::fs::read_to_string(sqlite_proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        sqlite_proto.join("arcform.yaml"),
        sq_yaml_now.replace(
            &sqlite_path.display().to_string(),
            &other_sqlite.display().to_string(),
        ),
    )
    .unwrap();
    let changed_manifest = Manifest::load(&sqlite_proto).unwrap();
    assert_eq!(
        dbs.read_only_connections_for_run(&sqlite_proto, &changed_manifest),
        vec!["shop_db".to_string()],
        "changed address must force --read-only even when allow_writing is true"
    );
}

#[test]
fn a_hand_written_connection_keeps_todays_rule() {
    let root = scratch_dir("hand-written");
    let sqlite_path = root.join("hand.sqlite");
    make_sqlite_db(&sqlite_path);

    let proto = root.join("proto");
    write_protocol(
        &proto,
        &format!(
            "name: hand_proto\nengine: duckdb\ndb: local.duckdb\nconnections:\n  hand_db:\n    type: sqlite\n    path: {}\n    read_only: false\nsteps:\n  - name: write_it\n    sql: models/write_it.sql\n",
            sqlite_path.display()
        ),
        &[(
            "models/write_it.sql",
            "CREATE TABLE hand_db.written AS SELECT 42 AS answer;\n",
        )],
    );

    let dbs = SavedDatabases::in_memory();
    let manifest = Manifest::load(&proto).unwrap();
    assert!(dbs.behind(&proto, "hand_db").is_none());
    let ro = dbs.read_only_connections_for_run(&proto, &manifest);
    assert!(
        ro.is_empty(),
        "hand-written connection with no saved database behind it must not be forced read-only"
    );

    let finished =
        Run::begin_with_secrets_and_read_only(&runner(), &proto, BTreeMap::new(), ro, || {}).wait();
    assert!(
        finished.succeeded,
        "hand-written read_only: false connection keeps today's rule:\n{}",
        finished.log
    );
}

#[test]
fn test_connection_says_how_many_tables_or_what_failed() {
    // 1. Success over scripted session: reports exact table count.
    let ok_script = Script::new().answer(
        "tables",
        json!([
            {"schema": "public", "name": "customers", "kind": "table", "columns": ["id"], "estimated_rows": 100, "estimated_bytes": null},
            {"schema": "public", "name": "orders", "kind": "table", "columns": ["id"], "estimated_rows": 500, "estimated_bytes": null},
            {"schema": "public", "name": "order_items", "kind": "table", "columns": ["id"], "estimated_rows": 1200, "estimated_bytes": null}
        ]),
    );
    let mut form = DatabaseForm::new(Edition::Full);
    form.test_connection_with(ok_script.session());
    assert_eq!(form.test_status, TestStatus::Testing);

    let deadline = Instant::now() + Duration::from_secs(5);
    while form.is_testing() && Instant::now() < deadline {
        form.poll_test();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        form.test_status,
        TestStatus::Connected {
            table_count: 3,
            message: "Connected. Found 3 tables.".to_string(),
        }
    );

    // 2. Failure over scripted session: reports one sentence and scrubs password.
    let fail_script = Script::new().fail_open(
        DatabaseErrorCode::SignIn,
        "authentication failed for password 'my-raw-pw-42'\nsecond line ignored",
    );
    let mut fail_form = DatabaseForm::new(Edition::Full);
    fail_form.password = zeroize::Zeroizing::new("my-raw-pw-42".to_string());
    fail_form.test_connection_with(fail_script.session());
    let deadline = Instant::now() + Duration::from_secs(5);
    while fail_form.is_testing() && Instant::now() < deadline {
        fail_form.poll_test();
        std::thread::sleep(Duration::from_millis(10));
    }
    match &fail_form.test_status {
        TestStatus::Failed(msg) => {
            assert!(msg.contains("authentication failed"), "{msg}");
            assert!(!msg.contains("my-raw-pw-42"), "password leaked: {msg}");
            assert!(!msg.contains('\n'), "must be one sentence: {msg}");
        }
        other => panic!("expected TestStatus::Failed, got {other:?}"),
    }

    // 3. Real SQLite file through `arc database serve`.
    let root = scratch_dir("test-conn-sqlite");
    let sqlite_path = root.join("real.sqlite");
    make_sqlite_db(&sqlite_path);
    let mut real_form = DatabaseForm::new(Edition::Full);
    real_form.name = "Local SQLite".to_string();
    real_form.set_kind(ConnectionType::Sqlite);
    real_form.path = sqlite_path.display().to_string();
    let vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    real_form.begin_test_connection(&runner(), &vault, || {});
    let deadline = Instant::now() + Duration::from_secs(15);
    while real_form.is_testing() && Instant::now() < deadline {
        real_form.poll_test();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        real_form.test_status,
        TestStatus::Connected {
            table_count: 1,
            message: "Connected. Found 1 table.".to_string(),
        }
    );

    // 4. App Store (Managed) edition lists Studio types greyed with "Brightfield Studio"
    // and recommends a read-only account for Postgres/MySQL.
    let ctx = egui::Context::default();
    let mut managed_form = DatabaseForm::new(Edition::Managed);
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(720.0, 640.0),
    ));
    let out = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let _ = database_form::body(ui, &mut managed_form);
        });
    });
    let mut drawn = Vec::new();
    for clipped in &out.shapes {
        collect_text(&clipped.shape, &mut drawn);
    }
    assert!(
        drawn.iter().any(|(_, s)| s.contains("Brightfield Studio")),
        "Managed edition form must label Studio types with Brightfield Studio: {drawn:?}"
    );
    assert!(
        drawn.iter().any(|(_, s)| s.contains("read-only")),
        "Postgres/MySQL form must recommend a read-only account: {drawn:?}"
    );
    managed_form.set_kind(ConnectionType::Bigquery);
    assert_eq!(
        managed_form.kind,
        ConnectionType::Postgres,
        "Managed edition must not switch to a Studio-only database type"
    );
}

#[test]
fn a_failed_save_puts_the_old_list_back() {
    let root = scratch_dir("failed-save");
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::load(
        root.join(CREDENTIALS_FILE),
        Arc::clone(&store) as Arc<dyn SecretStore>,
    )
    .unwrap();
    let mut dbs = SavedDatabases::load(&root).unwrap();

    let first = dbs
        .add(
            "First DB",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/first.sqlite".into()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .expect("initial save works");
    assert_eq!(dbs.entries().len(), 1);

    // Replace `databases.json` with a directory so atomic rename fails on every save.
    let db_file = root.join(DATABASES_FILE);
    std::fs::remove_file(&db_file).unwrap();
    std::fs::create_dir(&db_file).unwrap();

    // 1. Direct `add` fails and keeps old list.
    assert!(dbs
        .add(
            "Second DB",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/second.sqlite".into()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .is_err());
    assert_eq!(dbs.entries(), &[first.clone()]);

    // 2. `set_allow_writing` fails and keeps `allow_writing == false`.
    assert!(dbs.set_allow_writing(&first.id, true).is_err());
    assert!(!dbs.get(&first.id).unwrap().allow_writing);

    // 3. `remove` fails and keeps `first`.
    assert!(dbs.remove(&first.id).is_err());
    assert_eq!(dbs.entries(), &[first.clone()]);

    // 4. `DatabaseForm::save_into` with a password fails, keeps old list, AND cleans up
    // the Keychain entry it staged so no orphan secret remains.
    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Rolled Back PG".to_string();
    form.host = "pg.example.com".to_string();
    form.database = "app".to_string();
    form.user = "u".to_string();
    form.password = zeroize::Zeroizing::new("must-rollback-pw".to_string());
    assert!(form.save_into(&mut dbs, &mut vault).is_err());
    assert_eq!(dbs.entries(), &[first]);
    assert!(
        vault.entries().is_empty(),
        "orphan credential must be cleaned up when databases.json save fails"
    );
    assert!(
        store.is_empty(),
        "orphan Keychain items must be deleted when databases.json save fails"
    );
}
