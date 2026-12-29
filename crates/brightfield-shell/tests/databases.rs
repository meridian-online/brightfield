//! Saved databases, connection-string parsing, Test connection, Allow writing,
//! and address-/consumer-pinned password grants.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arc::spec::{Connection, ConnectionType, DatabaseErrorCode, LocalHistory, Manifest};
use brightfield_shell::connection_string::{self, ParsedKind};
use brightfield_shell::credentials_sheet::CredentialsAction;
use brightfield_shell::database_form::{self, DatabaseForm, DatabaseFormAction, TestStatus};
use brightfield_shell::databases::{SavedDatabase, SavedDatabases, DATABASES_FILE};
use brightfield_shell::design::Mode;
use brightfield_shell::edition::Edition;
use brightfield_shell::run::{run_args, Run};
use brightfield_shell::secret_check::{is_bound, open_status};
use brightfield_shell::secrets::{
    withheld, Address, CredentialsVault, GroupTemplate, MemorySecretStore, SecretStore, Withheld,
    CREDENTIALS_FILE,
};
use brightfield_shell::secrets_run_sheet::{Mode as SupplyMode, SecretsRunAction};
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
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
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

    // 2. A local DuckLake connection declaring real `credentials:` slots consumes them in
    // `arc`'s connection prelude to attach `lake`, and DuckDB SQL still cannot read the raw
    // secret value via `getenv(...)` or `duckdb_secrets()`.
    let lake_proto = root.join("lake_proto");
    let lake_catalog = root.join("local.ducklake");
    let lake_key = "lake-key-secret-7731";
    let lake_secret = "lake-pw-secret-9942";
    write_protocol(
        &lake_proto,
        &format!(
            "name: lake_env_check\nengine: duckdb\ndb: local.duckdb\nconnections:\n  lake:\n    type: ducklake\n    path: {}\n    read_only: false\n    options:\n      data_path: s3://example-bucket/lake/\n    credentials:\n      key_id: LAKE_KEY_ID\n      secret: LAKE_SECRET\nsteps:\n  - name: check_lake\n    sql: models/check_lake.sql\n",
            lake_catalog.display(),
        ),
        &[(
            "models/check_lake.sql",
            "CREATE OR REPLACE TABLE lake_check AS SELECT\n  (SELECT count(*) FROM duckdb_databases() WHERE database_name = 'lake') AS attached,\n  getenv('LAKE_KEY_ID') AS env_key,\n  getenv('LAKE_SECRET') AS env_secret,\n  (SELECT count(*) FROM duckdb_secrets() WHERE secret_string LIKE '%lake-pw-secret-9942%') AS secret_leaks;\n",
        )],
    );
    let mut lake_secrets = BTreeMap::new();
    lake_secrets.insert("LAKE_KEY_ID".to_string(), lake_key.to_string());
    lake_secrets.insert("LAKE_SECRET".to_string(), lake_secret.to_string());
    let lake_run = Run::begin_with_secrets(&runner(), &lake_proto, lake_secrets, || {}).wait();
    assert!(
        lake_run.succeeded,
        "ducklake run consuming declared credentials should succeed:\n{}",
        lake_run.log
    );
    assert!(
        !lake_run.log.contains(lake_secret) && !lake_run.log.contains(lake_key),
        "declared connection credentials must not appear in run log"
    );
    let lake_conn =
        duckdb::Connection::open(lake_proto.join("local.duckdb")).expect("open lake protocol db");
    let (attached, env_key, env_secret, secret_leaks): (i64, String, String, i64) = lake_conn
        .query_row(
            "SELECT attached, env_key, env_secret, secret_leaks FROM lake_check",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .expect("query lake_check");
    assert_eq!(attached, 1, "lake connection must actually be attached");
    assert!(env_key.is_empty(), "getenv('LAKE_KEY_ID') must be empty");
    assert!(env_secret.is_empty(), "getenv('LAKE_SECRET') must be empty");
    assert_eq!(
        secret_leaks, 0,
        "duckdb_secrets() must not expose raw credential value"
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
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(720.0, 640.0),
        )),
        ..Default::default()
    };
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
    let saved_db_bytes = std::fs::read(&db_file).unwrap();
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
    assert_eq!(dbs.entries(), std::slice::from_ref(&first));

    // 2. `set_allow_writing` fails and keeps `allow_writing == false`.
    assert!(dbs.set_allow_writing(&first.id, true).is_err());
    assert!(!dbs.get(&first.id).unwrap().allow_writing);

    // 3. `remove` fails and keeps `first`.
    assert!(dbs.remove(&first.id).is_err());
    assert_eq!(dbs.entries(), std::slice::from_ref(&first));

    // 4. `DatabaseForm::save_into` with a password fails, keeps old list, AND cleans up
    // the Keychain entry it staged so no orphan secret remains.
    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Rolled Back PG".to_string();
    form.host = "pg.example.com".to_string();
    form.database = "app".to_string();
    form.user = "u".to_string();
    form.password = zeroize::Zeroizing::new("must-rollback-pw".to_string());
    assert!(form.save_into(&mut dbs, &mut vault).is_err());
    assert_eq!(dbs.entries(), std::slice::from_ref(&first));
    assert!(
        vault.entries().is_empty(),
        "orphan credential must be cleaned up when databases.json save fails"
    );
    assert!(
        store.is_empty(),
        "orphan Keychain items must be deleted when databases.json save fails"
    );

    // 5. Editing a database WITH an existing credential and one WITHOUT a credential when
    // `databases.json` save fails leaves both the saved entry and Keychain values unchanged.
    std::fs::remove_dir(&db_file).unwrap();
    std::fs::write(&db_file, &saved_db_bytes).unwrap();
    let mut pg_form = DatabaseForm::new(Edition::Full);
    pg_form.name = "Saved PG".to_string();
    pg_form.host = "old.example.com".to_string();
    pg_form.database = "app".to_string();
    pg_form.user = "old_user".to_string();
    pg_form.password = zeroize::Zeroizing::new("old-pw-keep".to_string());
    let saved_pg = pg_form.save_into(&mut dbs, &mut vault).expect("save pg");
    let pg_cred_id = saved_pg.credential.clone().expect("pg cred");

    // Break `databases.json` again.
    std::fs::remove_file(&db_file).unwrap();
    std::fs::create_dir(&db_file).unwrap();

    // Edit PG host + password -> must fail and keep old host AND old Keychain password.
    let mut edit_pg = DatabaseForm::editing(&saved_pg, Edition::Full);
    edit_pg.host = "new.example.com".to_string();
    edit_pg.password = zeroize::Zeroizing::new("new-pw-must-not-stick".to_string());
    assert!(edit_pg.save_into(&mut dbs, &mut vault).is_err());
    assert_eq!(
        dbs.get(&saved_pg.id).unwrap().connection.host.as_deref(),
        Some("old.example.com")
    );
    assert_eq!(
        vault
            .read_secret_value(&pg_cred_id, Some("password"))
            .unwrap()
            .unwrap()
            .as_str(),
        "old-pw-keep"
    );

    // Edit a passwordless DB to add credentials -> must fail and not orphan Keychain items.
    let cred_count_before = vault.entries().len();
    let mut edit_first = DatabaseForm::editing(&first, Edition::Full);
    edit_first.set_kind(ConnectionType::Postgres);
    edit_first.host = "orphan-test.example.com".to_string();
    edit_first.user = "u".to_string();
    edit_first.password = zeroize::Zeroizing::new("orphan-pw".to_string());
    assert!(edit_first.save_into(&mut dbs, &mut vault).is_err());
    assert_eq!(
        dbs.get(&first.id).unwrap().connection.r#type,
        ConnectionType::Sqlite
    );
    assert_eq!(vault.entries().len(), cred_count_before);
}

#[test]
fn connection_strings_preserve_stricter_tls_and_handle_scheme_in_password() {
    let mut dbs = SavedDatabases::in_memory();
    let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));

    // 1. Postgres verify-full + connect_timeout survive paste, save, and edit.
    let mut pg_form = DatabaseForm::new(Edition::Full);
    pg_form.name = "Strict PG".to_string();
    pg_form
        .paste_connection_string(
            "postgres://u:pw@strict.example.com:5432/app?sslmode=verify-full&connect_timeout=15",
        )
        .expect("paste strict postgres");
    let saved_pg = pg_form
        .save_into(&mut dbs, &mut vault)
        .expect("save strict pg");
    assert_eq!(
        saved_pg
            .connection
            .options
            .get("sslmode")
            .map(String::as_str),
        Some("verify-full")
    );
    assert_eq!(
        saved_pg
            .connection
            .options
            .get("connect_timeout")
            .map(String::as_str),
        Some("15")
    );
    let edited_pg = DatabaseForm::editing(&saved_pg, Edition::Full)
        .save_into(&mut dbs, &mut vault)
        .expect("re-save edited strict pg");
    assert_eq!(
        edited_pg
            .connection
            .options
            .get("sslmode")
            .map(String::as_str),
        Some("verify-full")
    );

    // 2. MySQL VERIFY_CA + ssl-ca survive paste, save, and edit.
    let mut my_form = DatabaseForm::new(Edition::Full);
    my_form.name = "Strict MySQL".to_string();
    my_form
        .paste_connection_string(
            "mysql://u:pw@mysql.example.com:3306/app?ssl-mode=VERIFY_CA&ssl-ca=/etc/ssl/ca.pem",
        )
        .expect("paste strict mysql");
    let saved_my = my_form
        .save_into(&mut dbs, &mut vault)
        .expect("save strict mysql");
    assert_eq!(
        saved_my
            .connection
            .options
            .get("ssl_mode")
            .map(String::as_str),
        Some("VERIFY_CA")
    );
    assert_eq!(
        saved_my
            .connection
            .options
            .get("ssl_ca")
            .map(String::as_str),
        Some("/etc/ssl/ca.pem")
    );

    // 3. Pasting a local sslmode=disable string followed by a remote string with no SSL option
    // restores Require encryption = true for the remote host.
    let mut paste_seq = DatabaseForm::new(Edition::Full);
    paste_seq
        .paste_connection_string("postgres://u:pw@localhost:5432/dev?sslmode=disable")
        .expect("paste local disabled");
    assert!(!paste_seq.require_encryption);
    paste_seq
        .paste_connection_string("postgres://u:pw@remote.example.com:5432/prod")
        .expect("paste remote without sslmode");
    assert!(paste_seq.require_encryption);
    let (remote_conn, _) = paste_seq.build_connection().expect("build remote");
    assert_eq!(
        remote_conn.options.get("sslmode").map(String::as_str),
        Some("require")
    );

    // 4. Key=value strings containing `://` inside a password parse cleanly and never leak into errors.
    let libpq = connection_string::parse_fields("host=db.example.com password=ab://cd dbname=app")
        .expect("parse libpq with :// in password");
    assert_eq!(
        libpq.credentials.get("password").map(String::as_str),
        Some("ab://cd")
    );
    let mssql = connection_string::parse_fields(
        "Server=sql.example.com,1433;Database=app;User Id=u;Password=ab://cd;",
    )
    .expect("parse sql server with :// in password");
    assert_eq!(
        mssql.credentials.get("password").map(String::as_str),
        Some("ab://cd")
    );
    let bad = connection_string::parse("not_a_real_scheme password=secret://leak")
        .expect_err("invalid string must fail");
    assert!(!bad.contains("secret://leak"), "password leaked: {bad}");

    // 5. A `#fragment` containing `?` terminates authority/path before query parsing.
    let frag =
        connection_string::parse_fields("postgres://u:pw@frag.example.com#note?sslmode=disable")
            .expect("parse url with # before ?");
    assert_eq!(frag.host.as_deref(), Some("frag.example.com"));
    assert!(
        frag.options.is_empty(),
        "query-like text after # must be ignored as fragment: {:?}",
        frag.options
    );
}

#[test]
fn secrets_for_run_connection_rows_use_database_or_allow_readers_and_refuse_mismatch() {
    let root = scratch_dir("sheet-db-flows");
    let proto = root.join("proto");
    let secret = "pw-for-db-b";
    let (store, vault, dbs, saved_a, _) = saved_postgres_in_protocol(&root, &proto, "pw-for-db-a");

    // Add a second saved database for `new.example.com` via the window's Add database overlay
    // opened from the Credentials sheet.
    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_credentials_vault(vault)
        .with_saved_databases(dbs);
    app.open_credentials(&ctx);
    app.perform_credentials_action(&ctx, CredentialsAction::OpenAddDatabase);
    assert_eq!(app.open_overlay(), Some("add-database"));
    {
        let form = app.database_form_mut().expect("add-database form open");
        form.name = "New Shop DB".to_string();
        form.paste_connection_string(&format!(
            "postgres://reader:{}@new.example.com:5432/shop?sslmode=require",
            url_encode(secret)
        ))
        .expect("paste new db");
    }
    app.answer_database_form(&ctx, DatabaseFormAction::Save);
    assert_eq!(app.open_overlay(), None);
    let saved_b_id = app
        .saved_databases()
        .entries()
        .iter()
        .find(|d| d.name == "New Shop DB")
        .expect("New Shop DB saved")
        .id
        .clone();

    // Verify Credentials sheet refuses plain BindProtocolVar on a connection variable.
    app.open_credentials(&ctx);
    let plain_cred_id = saved_a.credential.clone().expect("cred id");
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::BindProtocolVar {
            protocol_dir: proto.clone(),
            env_var: "SHOP_DB_PASSWORD".to_string(),
            entry_id: plain_cred_id,
            slot: Some("password".to_string()),
        },
    );
    assert!(
        app.credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("saved database")),
        "plain bind of a connection variable must be refused with an explanation"
    );
    // Close the Credentials overlay before triggering Run so the modal slot is free for
    // Secrets for this run (draw once so ModalLayer registers the modal, then send Escape).
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    step_frame(&ctx, &mut app, Vec::new());
    step_frame(
        &ctx,
        &mut app,
        vec![crate::support::harness::press(
            egui::Key::Escape,
            egui::Modifiers::NONE,
        )],
    );
    assert_eq!(app.open_overlay(), None);

    // Check Withheld::AddressChanged description names the encryption setting when only sslmode changed.
    let saved_addr = Address::of(&saved_a.connection);
    let mut lowered_conn = saved_a.connection.clone();
    lowered_conn
        .options
        .insert("sslmode".to_string(), "prefer".to_string());
    let lowered_addr = Address::of(&lowered_conn);
    let desc = Withheld::AddressChanged {
        saved: saved_addr,
        now: lowered_addr,
    }
    .description();
    assert!(
        desc.contains("encryption setting") && desc.contains("require") && desc.contains("prefer"),
        "description should name encryption diff: {desc}"
    );

    // Change the Protocol's host to `new.example.com` and open Secrets for this run via Run.
    let yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        proto.join("arcform.yaml"),
        yaml.replace("host: db.example.com", "host: new.example.com"),
    )
    .unwrap();
    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust fixture");
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    for _ in 0..12 {
        step_frame(&ctx, &mut app, Vec::new());
    }
    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app, Vec::new());
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Connection rows must start in UseDatabase (not Bind) and refuse group one-click bind.
    assert!(!app.bind_secrets_run_group("postgres", saved_a.credential.as_deref().unwrap()));
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet open");
        let pw_row = sheet.row_mut("SHOP_DB_PASSWORD").expect("pw row");
        assert_eq!(pw_row.mode, SupplyMode::UseDatabase);
        // Attempt to bind the mismatched saved database (`saved_a`, for `db.example.com`).
        pw_row.picked_database = Some(saved_a.id.clone());
        if let Some(user_row) = sheet.row_mut("SHOP_DB_USER") {
            user_row.mode = SupplyMode::UseDatabase;
            user_row.picked_database = Some(saved_a.id.clone());
        }
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        app.secrets_run_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("db.example.com") && e.contains("new.example.com")),
        "mismatched saved database must keep the sheet open with both addresses named"
    );

    // Now pick the matching saved database (`saved_b_id`, for `new.example.com`).
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet still open");
        for row in sheet.groups.iter_mut().flat_map(|g| &mut g.rows) {
            row.mode = SupplyMode::UseDatabase;
            row.picked_database = Some(saved_b_id.clone());
        }
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        app.secrets_run_sheet().is_none(),
        "matching saved database must close sheet and record the grant"
    );
    let manifest_now = Manifest::load(&proto).unwrap();
    let resolved = app
        .credentials_vault()
        .resolve_bound_secrets_for_run(&proto, &manifest_now, app.saved_databases())
        .unwrap();
    assert_eq!(
        resolved.get("SHOP_DB_PASSWORD").map(String::as_str),
        Some(secret)
    );

    // Now add an extra command step `dump` reading SHOP_DB_PASSWORD and test Mode::AllowReaders.
    let yaml_now = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        proto.join("arcform.yaml"),
        yaml_now.replace(
            "steps:\n",
            "steps:\n  - name: dump\n    command: echo hi\n    secrets: [SHOP_DB_PASSWORD]\n",
        ),
    )
    .unwrap();
    // Wait for any previous run to settle before triggering Run again.
    let settle_deadline = Instant::now() + Duration::from_secs(30);
    while app.run_in_progress() && Instant::now() < settle_deadline {
        step_frame(&ctx, &mut app, Vec::new());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app, Vec::new());
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet asks for dump");
        let pw_row = sheet.row_mut("SHOP_DB_PASSWORD").expect("pw row");
        assert_eq!(pw_row.mode, SupplyMode::AllowReaders);
        assert!(
            !pw_row.is_answered(),
            "AllowReaders must require explicit confirmation"
        );
        pw_row.allow_confirmed = true;
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(app.secrets_run_sheet().is_none());
    let manifest_dump = Manifest::load(&proto).unwrap();
    let resolved_after_allow = app
        .credentials_vault()
        .resolve_bound_secrets_for_run(&proto, &manifest_dump, app.saved_databases())
        .unwrap();
    assert_eq!(
        resolved_after_allow
            .get("SHOP_DB_PASSWORD")
            .map(String::as_str),
        Some(secret)
    );
    drop(store);
}

#[test]
fn corrupt_databases_json_fails_closed_and_model_pane_enforces_read_only() {
    let root = scratch_dir("corrupt-and-model-ro");
    let sqlite_path = root.join("shop.sqlite");
    make_sqlite_db(&sqlite_path);
    let before_bytes = sha256_bytes(&sqlite_path);

    let proto = root.join("proto");
    write_protocol(
        &proto,
        &format!(
            "name: ro_fail_closed\nengine: duckdb\ndb: local.duckdb\nconnections:\n  shop_db:\n    type: sqlite\n    path: {}\n    read_only: false\nsteps:\n  - name: try_write\n    sql: models/try_write.sql\n",
            sqlite_path.display()
        ),
        &[(
            "models/try_write.sql",
            "CREATE TABLE shop_db.made AS SELECT 1 AS id;\n",
        )],
    );

    // 1. Corrupt databases.json fails closed: loading returns Err, and a window constructed with
    // `with_saved_databases_load_error` attaches manifest connections read-only on Run.
    let bad_cfg = root.join("bad_cfg");
    std::fs::create_dir_all(&bad_cfg).unwrap();
    std::fs::write(bad_cfg.join(DATABASES_FILE), "{not valid json").unwrap();
    let load_err = SavedDatabases::load(&bad_cfg).expect_err("corrupt databases.json fails closed");

    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust fixture");
    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_saved_databases(SavedDatabases::in_memory())
        .with_saved_databases_load_error(Some(load_err));
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..12 {
        step_frame(&ctx, &mut app);
    }
    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.run_in_progress() && Instant::now() < deadline {
        step_frame(&ctx, &mut app);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        sha256_bytes(&sqlite_path),
        before_bytes,
        "corrupt databases.json must attach connections read-only and leave the SQLite file unchanged"
    );

    // 2. ModelPane::run_whole_with_read_only enforces `--read-only` on a linked SQLite file.
    let model_dir = root.join("model_proto");
    std::fs::create_dir_all(&model_dir).unwrap();
    let csv_path = root.join("sample.csv");
    std::fs::write(&csv_path, "id,name\n1,a\n2,b\n").unwrap();
    let owned =
        brightfield_shell::own_files::create_in(&model_dir, &csv_path).expect("create own_files");
    // Append a writable SQLite connection + write step to the own-files Protocol.
    let yaml_path = owned.dir.join("arcform.yaml");
    let mut yaml = std::fs::read_to_string(&yaml_path).unwrap();
    yaml.push_str(&format!(
        "\nconnections:\n  shop_db:\n    type: sqlite\n    path: {}\n    read_only: false\n",
        sqlite_path.display()
    ));
    yaml = yaml.replace(
        "steps:\n",
        "steps:\n  - name: try_write\n    sql: models/try_write.sql\n",
    );
    std::fs::create_dir_all(owned.dir.join("models")).unwrap();
    std::fs::write(
        owned.dir.join("models/try_write.sql"),
        "CREATE TABLE shop_db.from_model AS SELECT 1 AS x;\n",
    )
    .unwrap();
    std::fs::write(&yaml_path, yaml).unwrap();
    std::fs::write(
        owned.dir.join("model.ossie.yaml"),
        "version: 0.2.0.dev0\nname: sample\ndatasets:\n- name: sample\n  source: sample.csv\n  fields:\n  - name: id\n    expression:\n      sql: id\n  - name: name\n    expression:\n      sql: name\n",
    )
    .unwrap();

    let mut pane =
        brightfield_shell::model_pane::ModelPane::open(owned, runner()).expect("open model pane");
    let finished = pane
        .run_whole_with_read_only(vec!["shop_db".to_string()])
        .expect("run_whole_with_read_only starts");
    assert!(
        !finished.succeeded,
        "write must be refused under --read-only"
    );
    assert_eq!(
        sha256_bytes(&sqlite_path),
        before_bytes,
        "ModelPane run_whole_with_read_only must leave SQLite file unchanged"
    );
}

#[test]
fn use_in_preserves_four_space_indentation() {
    let root = scratch_dir("four-space-indent");
    let proto = root.join("proto");
    write_protocol(
        &proto,
        "name: four_space\nengine: duckdb\ndb: local.duckdb\nconnections:\n    first_db:\n        type: sqlite\n        path: first.sqlite\nsteps:\n  - name: pull\n    sql: models/pull.sql\n",
        &[("models/pull.sql", "SELECT 1 AS x;\n")],
    );

    let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut dbs = SavedDatabases::in_memory();
    let second_sqlite = root.join("second.sqlite").display().to_string();
    let saved = dbs
        .add(
            "Second DB",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some(second_sqlite.clone()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();

    let conn_name = dbs
        .use_in(&saved.id, &proto, &mut vault, &history_in(&root))
        .expect("use_in must succeed on 4-space indented connections block");
    assert_eq!(conn_name, "second_db");

    let manifest = Manifest::load(&proto).expect("edited manifest loads");
    assert!(manifest.connections.contains_key("first_db"));
    assert!(manifest.connections.contains_key("second_db"));
    assert_eq!(
        manifest.connections["first_db"].path.as_deref(),
        Some("first.sqlite")
    );
    assert_eq!(
        manifest.connections["second_db"].path.as_deref(),
        Some(second_sqlite.as_str())
    );
}

#[test]
fn removing_a_linked_database_keeps_read_only_and_withholds_password() {
    let root = scratch_dir("remove-linked-db");
    let proto = root.join("proto");
    let (store, vault, mut dbs, saved, _) =
        saved_postgres_in_protocol(&root, &proto, "pw-must-stop-on-delete");

    // Flip arcform.yaml to read_only: false while allow_writing is off.
    let yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        proto.join("arcform.yaml"),
        yaml.replace("database: shop", "database: shop\n    read_only: false"),
    )
    .unwrap();
    let manifest = Manifest::load(&proto).unwrap();

    // 1. Direct `SavedDatabases::remove` leaves the Protocol link so `--read-only` still applies
    // and `withheld` returns `NoGrant` even if the vault entry was not yet removed.
    assert!(dbs.remove(&saved.id).unwrap());
    assert_eq!(
        dbs.read_only_connections_for_run(&proto, &manifest),
        vec!["shop_db".to_string()],
        "deleted saved database must remain attached read-only"
    );
    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(binding, &manifest, "SHOP_DB_PASSWORD", &dbs),
        Some(Withheld::NoGrant),
        "grant naming a deleted saved database must be withheld"
    );
    assert!(!is_bound(&vault, &dbs, &proto, "SHOP_DB_PASSWORD"));
    store.reset_get_count();
    assert!(vault
        .resolve_bound_secrets_for_run(&proto, &manifest, &dbs)
        .unwrap()
        .is_empty());
    assert_eq!(store.get_count(), 0);

    // 2. Deleting through CredentialsAction::DeleteDatabase also deletes the owned Keychain entry
    // while keeping the connection listed for `--read-only`.
    let root2 = scratch_dir("delete-db-action");
    let proto2 = root2.join("proto");
    let (store2, vault2, dbs2, saved2, _) =
        saved_postgres_in_protocol(&root2, &proto2, "pw-deleted-by-action");
    let cred2 = saved2.credential.clone().expect("owned credential");
    let yaml2 = std::fs::read_to_string(proto2.join("arcform.yaml")).unwrap();
    std::fs::write(
        proto2.join("arcform.yaml"),
        yaml2.replace("database: shop", "database: shop\n    read_only: false"),
    )
    .unwrap();
    let manifest2 = Manifest::load(&proto2).unwrap();

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .with_credentials_vault(vault2)
        .with_saved_databases(dbs2);
    app.open_credentials(&ctx);
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::DeleteDatabase {
            id: saved2.id.clone(),
        },
    );
    assert!(app.saved_databases().get(&saved2.id).is_none());
    assert!(
        app.credentials_vault().entry(&cred2).is_none(),
        "DeleteDatabase should remove the database's owned Keychain credential"
    );
    assert!(store2.is_empty());
    assert_eq!(
        app.saved_databases()
            .read_only_connections_for_run(&proto2, &manifest2),
        vec!["shop_db".to_string()]
    );
}

#[test]
fn pasting_a_second_connection_string_clears_prior_credentials() {
    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Host A".to_string();
    form.paste_connection_string("postgres://alice:secret-a@a.example.com:5432/app")
        .expect("paste first");
    let (conn_a, creds_a) = form.build_connection().expect("build a");
    assert_eq!(conn_a.host.as_deref(), Some("a.example.com"));
    assert_eq!(creds_a.get("user").map(String::as_str), Some("alice"));
    assert_eq!(
        creds_a.get("password").map(String::as_str),
        Some("secret-a")
    );

    // Pasting a second string without credentials must clear both user and password.
    form.paste_connection_string("postgres://b.example.com:5432/app")
        .expect("paste second without creds");
    let (conn_b, creds_b) = form.build_connection().expect("build b");
    assert_eq!(conn_b.host.as_deref(), Some("b.example.com"));
    assert!(
        !creds_b.contains_key("user") && !creds_b.contains_key("password"),
        "credentials from host A must not survive pasting host B: {creds_b:?}"
    );

    // A paste that fails to parse must leave the form untouched.
    assert!(form
        .paste_connection_string("not a valid connection string")
        .is_err());
    let (conn_still_b, _) = form.build_connection().expect("still b");
    assert_eq!(conn_still_b.host.as_deref(), Some("b.example.com"));
}

#[test]
fn credentials_sheet_use_database_in_protocol_links_sqlite_and_enforces_read_only() {
    let root = scratch_dir("use-db-from-window");
    let sqlite_path = root.join("shop.sqlite");
    make_sqlite_db(&sqlite_path);
    let before_bytes = sha256_bytes(&sqlite_path);

    let proto = root.join("proto");
    write_protocol(
        &proto,
        "name: attach_from_ui\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: try_write\n    sql: models/try_write.sql\n",
        &[(
            "models/try_write.sql",
            "CREATE TABLE shop_db.made AS SELECT 1 AS id;\n",
        )],
    );
    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust fixture");

    let mut dbs = SavedDatabases::load(&root.join("cfg")).unwrap();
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

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_saved_databases(dbs);
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..12 {
        step_frame(&ctx, &mut app);
    }

    // Open Credentials sheet and attach the saved SQLite database to the open Protocol.
    app.open_credentials(&ctx);
    assert_eq!(
        app.credentials_sheet()
            .and_then(|s| s.protocol.as_ref())
            .map(|p| p.protocol_dir.as_path()),
        Some(proto.as_path())
    );
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::UseDatabaseInProtocol {
            id: saved_sqlite.id.clone(),
            protocol_dir: proto.clone(),
        },
    );
    assert!(
        app.credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_none(),
        "UseDatabaseInProtocol must succeed without error"
    );

    // Even if `read_only: false` is written into arcform.yaml, the window's Run enforces `--read-only`.
    let yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    assert!(
        yaml.contains("shop_db:"),
        "arcform.yaml should contain shop_db:\n{yaml}"
    );
    std::fs::write(
        proto.join("arcform.yaml"),
        yaml.replace("type: sqlite", "type: sqlite\n    read_only: false"),
    )
    .unwrap();
    let manifest = Manifest::load(&proto).unwrap();
    assert_eq!(
        app.saved_databases()
            .read_only_connections_for_run(&proto, &manifest),
        vec!["shop_db".to_string()]
    );

    // Close Credentials sheet and trigger Run.
    step_frame(&ctx, &mut app);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events: vec![crate::support::harness::press(
                egui::Key::Escape,
                egui::Modifiers::NONE,
            )],
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.run_in_progress() && Instant::now() < deadline {
        step_frame(&ctx, &mut app);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        sha256_bytes(&sqlite_path),
        before_bytes,
        "Run must pass --read-only for a SQLite database attached via Credentials sheet"
    );
}

#[test]
fn choosing_a_saved_database_with_another_reader_asks_to_allow_before_running() {
    let root = scratch_dir("use-db-then-allow");
    let proto = root.join("proto");
    write_protocol(
        &proto,
        r#"name: shared_db_pw
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: db.example.com
    port: 5432
    database: shop
    options:
      sslmode: require
    credentials:
      password: SHOP_DB_PASSWORD
steps:
  - name: pull
    sql: models/pull.sql
  - name: dump
    command: echo hi
    secrets: [SHOP_DB_PASSWORD]
"#,
        &[("models/pull.sql", "SELECT * FROM shop_db.public.orders;\n")],
    );
    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust fixture");

    let mut vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut dbs = SavedDatabases::in_memory();
    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Shop DB".to_string();
    form.paste_connection_string(
        "postgres://reader:pw-shared-secret@db.example.com:5432/shop?sslmode=require",
    )
    .unwrap();
    let saved = form.save_into(&mut dbs, &mut vault).unwrap();

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_credentials_vault(vault)
        .with_saved_databases(dbs);
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..12 {
        step_frame(&ctx, &mut app);
    }

    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app);
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet open");
        let pw_row = sheet.row_mut("SHOP_DB_PASSWORD").expect("pw row");
        // An unbound hand-written connection variable must not show a false withheld warning.
        assert_eq!(
            pw_row.withheld, None,
            "unbound connection variable should not claim a saved password was withheld"
        );
        assert_eq!(pw_row.mode, SupplyMode::UseDatabase);
        pw_row.picked_database = Some(saved.id.clone());
    }

    // Continue & run must NOT start the run while `dump` is still unallowed; instead it
    // keeps the sheet open and switches the row to AllowReaders.
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    {
        let sheet = app
            .secrets_run_sheet_mut()
            .expect("sheet must stay open to ask about extra reader");
        assert!(
            sheet.error.as_deref().is_some_and(|e| e.contains("dump")),
            "sheet error should name dump: {:?}",
            sheet.error
        );
        let pw_row = sheet.row_mut("SHOP_DB_PASSWORD").expect("pw row");
        assert_eq!(pw_row.mode, SupplyMode::AllowReaders);
        assert_eq!(pw_row.unallowed_readers, vec!["dump".to_string()]);
        assert!(!pw_row.allow_confirmed);
        assert_eq!(
            pw_row.withheld,
            Some(Withheld::AlsoReadBy {
                reader: "dump".to_string()
            })
        );
        pw_row.allow_confirmed = true;
    }

    // Confirming AllowReaders now closes the sheet and allows the password to resolve.
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(app.secrets_run_sheet().is_none());
    let manifest = Manifest::load(&proto).unwrap();
    let resolved = app
        .credentials_vault()
        .resolve_bound_secrets_for_run(&proto, &manifest, app.saved_databases())
        .unwrap();
    assert_eq!(
        resolved.get("SHOP_DB_PASSWORD").map(String::as_str),
        Some("pw-shared-secret")
    );
}

#[test]
fn use_in_reuse_preserves_allowed_steps_and_restores_prior_bindings_on_failure() {
    let root = scratch_dir("use-in-rollback");
    let proto = root.join("proto");
    let (_store, mut vault, mut dbs, saved, conn_name) =
        saved_postgres_in_protocol(&root, &proto, "pw-preserve-allow");

    // Allow `dump` on the existing grant.
    vault
        .allow_grant_reader(&proto, "SHOP_DB_PASSWORD", "dump")
        .unwrap();
    let before_binding = vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"].clone();
    assert!(before_binding
        .grant
        .as_ref()
        .unwrap()
        .allowed_steps
        .contains("dump"));

    // Calling `use_in` again reuses the existing connection and preserves `allowed_steps`.
    let reused = dbs
        .use_in(&saved.id, &proto, &mut vault, &history_in(&root))
        .unwrap();
    assert_eq!(reused, conn_name);
    let after_reuse = vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"].clone();
    assert_eq!(after_reuse, before_binding);

    // Replace `databases.json` with a directory so `use_in` fails when saving `databases.json`.
    let db_file = root.join(DATABASES_FILE);
    std::fs::remove_file(&db_file).unwrap();
    std::fs::create_dir(&db_file).unwrap();

    assert!(dbs
        .use_in(&saved.id, &proto, &mut vault, &history_in(&root))
        .is_err());
    let after_fail = vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"].clone();
    assert_eq!(
        after_fail, before_binding,
        "failed use_in must restore exact prior bindings instead of unbinding them"
    );
}

#[test]
fn editing_a_connection_field_clears_test_result_while_name_and_allow_writing_keep_it() {
    let ctx = egui::Context::default();
    let mut form = DatabaseForm::new(Edition::Full);
    form.name = "Shop DB".to_string();
    form.host = "db.example.com".to_string();
    form.database = "shop".to_string();
    form.test_status = TestStatus::Connected {
        table_count: 5,
        message: "Connected. Found 5 tables.".to_string(),
    };

    let render_once = |ctx: &egui::Context, form: &mut DatabaseForm, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(720.0, 720.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = database_form::body(ui, form);
            });
        })
    };

    // Draw once to locate the "Allow writing" and "Require encryption" checkbox labels.
    let out = render_once(&ctx, &mut form, Vec::new());
    let mut drawn = Vec::new();
    for clipped in &out.shapes {
        collect_text(&clipped.shape, &mut drawn);
    }
    assert!(matches!(form.test_status, TestStatus::Connected { .. }));

    let allow_pos = drawn
        .iter()
        .find(|(_, s)| s == "Allow writing")
        .map(|(p, _)| *p + egui::vec2(4.0, 4.0))
        .expect("Allow writing checkbox rendered");
    let click_at = |ctx: &egui::Context, form: &mut DatabaseForm, pos: egui::Pos2| {
        let _ = render_once(
            ctx,
            form,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let _ = render_once(
            ctx,
            form,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    };

    // Clicking "Allow writing" changes allow_writing but keeps the Connected result.
    click_at(&ctx, &mut form, allow_pos);
    assert!(form.allow_writing);
    assert!(
        matches!(form.test_status, TestStatus::Connected { .. }),
        "toggling Allow writing must keep the Test connection result"
    );

    // Clicking "Require encryption" changes a connection-affecting field and clears the test result.
    let enc_pos = drawn
        .iter()
        .find(|(_, s)| s == "Require encryption")
        .map(|(p, _)| *p + egui::vec2(4.0, 4.0))
        .expect("Require encryption checkbox rendered");
    click_at(&ctx, &mut form, enc_pos);
    assert!(!form.require_encryption);
    assert_eq!(
        form.test_status,
        TestStatus::Idle,
        "editing a connection-affecting control must clear Test connection status"
    );
}

#[test]
fn renamed_connection_withholds_as_no_grant_and_command_secret_cannot_bind_db_credential() {
    // 1. Renaming `shop_db` to `other_db` (still reading `SHOP_DB_PASSWORD`) must return
    // `Withheld::NoGrant`, NOT `Withheld::AlsoReadBy`.
    let root = scratch_dir("rename-conn-and-db-cred-filter");
    let proto = root.join("proto");
    let (_store, vault, dbs, saved, _) =
        saved_postgres_in_protocol(&root, &proto, "pw-rename-test");
    let db_cred_id = saved.credential.clone().expect("saved db credential");

    let yaml = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        proto.join("arcform.yaml"),
        yaml.replace("  shop_db:", "  other_db:"),
    )
    .unwrap();
    let renamed_manifest = Manifest::load(&proto).unwrap();
    let binding = &vault.bindings_for_protocol(&proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(binding, &renamed_manifest, "SHOP_DB_PASSWORD", &dbs),
        Some(Withheld::NoGrant),
        "renaming the granted connection must return NoGrant instead of AlsoReadBy"
    );

    // 2. A non-connection command step secret in Secrets for this run must NOT offer or allow
    // binding a SavedDatabase-owned credential.
    let cmd_proto = root.join("cmd_proto");
    write_protocol(
        &cmd_proto,
        "name: cmd_only\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: leak\n    command: echo hi\n    secrets: [CMD_SECRET]\n",
        &[],
    );
    brightfield_shell::trust::Store::current()
        .trust(&cmd_proto)
        .expect("trust cmd_proto");

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_credentials_vault(vault)
        .with_saved_databases(dbs);
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            cmd_proto.clone(),
        ));
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    for _ in 0..12 {
        step_frame(&ctx, &mut app);
    }

    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app);
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // Group one-click bind refuses a database-owned credential set.
    assert!(!app.bind_secrets_run_group("postgres", &db_cred_id));

    // Even if a test directly selects the database-owned credential on a non-connection row,
    // Continue & run must refuse and keep the sheet open.
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet open");
        let row = sheet.row_mut("CMD_SECRET").expect("CMD_SECRET row");
        row.mode = SupplyMode::Bind;
        row.picked = Some(brightfield_shell::secrets_run_sheet::Picked {
            entry_id: db_cred_id.clone(),
            slot: Some("password".to_string()),
            label: "Shop DB (password)".to_string(),
        });
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        app.secrets_run_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Database passwords cannot be bound")),
        "binding a database-owned credential to a non-connection secret must be refused"
    );

    // 3. When credentials.json failed to load, toggling Allow writing on a saved database still
    // works while vault-dependent actions remain refused with DEGRADED_VAULT_REASON.
    app.answer_secrets_for_run(&ctx, SecretsRunAction::Cancel);
    let mut degraded_dbs = SavedDatabases::in_memory();
    let sqlite_saved = degraded_dbs
        .add(
            "Local SQLite",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/local.sqlite".to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    let mut degraded_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .with_saved_databases(degraded_dbs)
            .with_credentials_load_error(Some("corrupt credentials.json".to_string()));
    degraded_app.open_credentials(&ctx);
    degraded_app.perform_credentials_action(
        &ctx,
        CredentialsAction::SetDatabaseAllowWriting {
            id: sqlite_saved.id.clone(),
            allow_writing: true,
        },
    );
    assert!(
        degraded_app
            .saved_databases()
            .get(&sqlite_saved.id)
            .unwrap()
            .allow_writing,
        "SetDatabaseAllowWriting must remain available when only credentials.json failed to load"
    );
    degraded_app.perform_credentials_action(
        &ctx,
        CredentialsAction::DeleteDatabase {
            id: sqlite_saved.id.clone(),
        },
    );
    assert!(
        degraded_app
            .saved_databases()
            .get(&sqlite_saved.id)
            .is_some(),
        "DeleteDatabase must stay refused while credentials.json is degraded"
    );
}

#[test]
fn editing_a_saved_database_detaches_prior_credential_on_paste_or_host_change() {
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::in_memory(Arc::clone(&store) as Arc<dyn SecretStore>);
    let mut dbs = SavedDatabases::in_memory();

    // Save Postgres DB for `a.example.com` with password `secret-a`.
    let mut add_form = DatabaseForm::new(Edition::Full);
    add_form.name = "Host A".to_string();
    add_form
        .paste_connection_string("postgres://alice:secret-a@a.example.com:5432/app?sslmode=require")
        .unwrap();
    let saved_a = add_form.save_into(&mut dbs, &mut vault).unwrap();
    let cred_a_id = saved_a.credential.clone().expect("saved cred");

    // 1. Editing non-redirecting fields (name, schema, allow_writing) keeps the Keychain credential
    // and Test connection still pulls the saved password for `a.example.com`.
    let mut rename_form = DatabaseForm::editing(&saved_a, Edition::Full);
    rename_form.name = "Host A Renamed".to_string();
    rename_form.schema = "analytics".to_string();
    let opening_same = rename_form.build_test_opening(&vault).unwrap();
    assert!(
        opening_same.secrets.values().any(|s| s.value == "secret-a"),
        "editing name/schema at the same address should keep testing with saved password"
    );

    // 2. Editing `host` to `b.example.com` without pasting must NOT pull `a.example.com`'s
    // password in `build_test_opening`, and a newly typed password must not tag `entry_id`
    // with `a.example.com`'s credential.
    let mut moved_host = DatabaseForm::editing(&saved_a, Edition::Full);
    moved_host.host = "b.example.com".to_string();
    let opening_moved = moved_host.build_test_opening(&vault).unwrap();
    assert!(
        opening_moved.secrets.is_empty(),
        "changing host while editing must not send host A's Keychain password to host B"
    );
    moved_host.password = zeroize::Zeroizing::new("brand-new-b-pw".to_string());
    let opening_moved_pw = moved_host.build_test_opening(&vault).unwrap();
    assert!(
        opening_moved_pw
            .secrets
            .values()
            .all(|s| s.from.entry_id.is_empty()),
        "newly typed password for a changed host must not tag host A's entry_id"
    );

    // 3. Pasting `postgres://b.example.com:5432/app` while editing `saved_a` detaches
    // `existing_credential`: `build_test_opening` carries no secrets and `save_into` clears
    // `credential` (and removes the unreferenced old Keychain entry).
    let mut paste_b = DatabaseForm::editing(&saved_a, Edition::Full);
    paste_b
        .paste_connection_string("postgres://b.example.com:5432/app?sslmode=require")
        .unwrap();
    let opening_b = paste_b.build_test_opening(&vault).unwrap();
    assert!(
        opening_b.secrets.is_empty(),
        "pasting host B without a password must not send host A's password"
    );
    let updated_b = paste_b.save_into(&mut dbs, &mut vault).unwrap();
    assert_eq!(updated_b.connection.host.as_deref(), Some("b.example.com"));
    assert_eq!(
        updated_b.credential, None,
        "saving host B without credentials must not retain host A's credential"
    );
    assert!(
        vault.entry(&cred_a_id).is_none(),
        "detached unreferenced credential for host A should be cleaned up"
    );

    // 4. Switching Postgres -> MySQL -> Postgres back to the same address preserves the original
    // Keychain credential on save, while switching to SQLite and saving removes it.
    let mut pg2 = DatabaseForm::new(Edition::Full);
    pg2.name = "PG Two".to_string();
    pg2.paste_connection_string("postgres://u:pw2@pg2.example.com:5432/app")
        .unwrap();
    let saved_pg2 = pg2.save_into(&mut dbs, &mut vault).unwrap();
    let cred_pg2 = saved_pg2.credential.clone().expect("pg2 cred");

    let mut roundtrip_kind = DatabaseForm::editing(&saved_pg2, Edition::Full);
    roundtrip_kind.set_kind(ConnectionType::Mysql);
    roundtrip_kind.set_kind(ConnectionType::Postgres);
    let kept_pg2 = roundtrip_kind.save_into(&mut dbs, &mut vault).unwrap();
    assert_eq!(
        kept_pg2.credential.as_deref(),
        Some(cred_pg2.as_str()),
        "reversibly switching type back to the original address must retain the Keychain entry"
    );

    let mut to_sqlite = DatabaseForm::editing(&kept_pg2, Edition::Full);
    to_sqlite.set_kind(ConnectionType::Sqlite);
    to_sqlite.path = "/tmp/converted.sqlite".to_string();
    let updated_sqlite = to_sqlite.save_into(&mut dbs, &mut vault).unwrap();
    assert_eq!(updated_sqlite.credential, None);
    assert!(vault.entry(&cred_pg2).is_none());

    // 5. Saved credentials section refuses deleting a credential owned by a SavedDatabase
    // (both RequestDelete and ConfirmDelete) and fails closed when databases.json failed to
    // load; if a Keychain entry was removed externally, editing the database still saves cleanly.
    let mut pg3 = DatabaseForm::new(Edition::Full);
    pg3.name = "PG Three".to_string();
    pg3.paste_connection_string("postgres://u:pw3@pg3.example.com:5432/app")
        .unwrap();
    let saved_pg3 = pg3.save_into(&mut dbs, &mut vault).unwrap();
    let cred_pg3 = saved_pg3.credential.clone().expect("pg3 cred");

    // Simulate external deletion of the vault entry on an isolated clone and confirm editing
    // still saves cleanly (clearing or replacing the missing credential without `unknown credential`).
    let mut ext_vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut ext_dbs = SavedDatabases::in_memory();
    let mut ext_pg = DatabaseForm::new(Edition::Full);
    ext_pg.name = "Ext PG".to_string();
    ext_pg
        .paste_connection_string("postgres://u:ext-pw@ext.example.com:5432/app")
        .unwrap();
    let saved_ext = ext_pg.save_into(&mut ext_dbs, &mut ext_vault).unwrap();
    let ext_cred_id = saved_ext.credential.clone().expect("ext cred");
    ext_vault.delete(&ext_cred_id).unwrap();
    let cleared_ext = DatabaseForm::editing(&saved_ext, Edition::Full)
        .save_into(&mut ext_dbs, &mut ext_vault)
        .expect("saving after external vault deletion must clear dangling credential");
    assert_eq!(cleared_ext.credential, None);
    let mut replaced_form = DatabaseForm::editing(&saved_ext, Edition::Full);
    replaced_form.password = zeroize::Zeroizing::new("fresh-pw".to_string());
    let replaced_ext = replaced_form
        .save_into(&mut ext_dbs, &mut ext_vault)
        .expect("saving replacement password after external vault deletion must succeed");
    assert!(replaced_ext.credential.is_some());

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .with_credentials_vault(vault)
        .with_saved_databases(dbs);
    app.open_credentials(&ctx);
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::RequestDelete {
            entry_id: cred_pg3.clone(),
        },
    );
    assert!(
        app.credentials_vault().entry(&cred_pg3).is_some(),
        "RequestDelete must refuse deleting a credential owned by a saved database"
    );
    assert!(
        app.credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Saved databases")),
        "refusal should direct the user to Saved databases"
    );
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::ConfirmDelete {
            entry_id: cred_pg3.clone(),
        },
    );
    assert!(
        app.credentials_vault().entry(&cred_pg3).is_some(),
        "ConfirmDelete must also refuse deleting a credential owned by a saved database"
    );

    // Degraded databases.json fails closed for both RequestDelete and ConfirmDelete.
    let mut degraded_vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let standalone = degraded_vault
        .add_single("Token", Some("API_TOKEN".to_string()), "tok-123")
        .unwrap();
    let mut degraded_db_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .with_credentials_vault(degraded_vault)
            .with_saved_databases(SavedDatabases::in_memory())
            .with_saved_databases_load_error(Some("corrupt databases.json".to_string()));
    degraded_db_app.open_credentials(&ctx);
    degraded_db_app.perform_credentials_action(
        &ctx,
        CredentialsAction::RequestDelete {
            entry_id: standalone.id.clone(),
        },
    );
    assert!(
        degraded_db_app
            .credentials_vault()
            .entry(&standalone.id)
            .is_some(),
        "RequestDelete must fail closed when databases.json failed to load"
    );
    assert!(
        degraded_db_app
            .credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Saved databases could not be loaded")),
        "RequestDelete refusal should explain databases.json load error"
    );
    degraded_db_app.perform_credentials_action(
        &ctx,
        CredentialsAction::ConfirmDelete {
            entry_id: standalone.id.clone(),
        },
    );
    assert!(
        degraded_db_app
            .credentials_vault()
            .entry(&standalone.id)
            .is_some(),
        "ConfirmDelete must fail closed when databases.json failed to load"
    );
}

#[test]
fn degraded_databases_json_fails_closed_for_bind_and_resolution_and_reserved_names_test_cleanly() {
    let root = scratch_dir("degraded-bind-and-reserved-names");
    let proto = root.join("proto");
    write_protocol(
        &proto,
        "name: cmd_proto\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: dump\n    command: echo hi\n    secrets: [PG_PASS]\n",
        &[],
    );
    brightfield_shell::trust::Store::current()
        .trust(&proto)
        .expect("trust proto");

    // 1. Degraded databases.json fails closed for BindProtocolVar, SecretsRunSheet Mode::Bind,
    // and resolve_bound_secrets_for_run (with zero Keychain reads), while Mode::Once still works.
    let store = Arc::new(MemorySecretStore::new());
    let mut vault = CredentialsVault::in_memory(Arc::clone(&store) as Arc<dyn SecretStore>);
    let pg_cred = vault
        .add_group(
            "Prod PG",
            GroupTemplate::Postgres,
            &BTreeMap::from([
                ("user".to_string(), "reader".to_string()),
                ("password".to_string(), "prod-pw-must-not-leak".to_string()),
            ]),
        )
        .unwrap();
    // Pre-existing grantless binding to `pg_cred` must be withheld when databases.json is degraded.
    vault
        .bind_protocol_var(&proto, "PG_PASS", &pg_cred.id, Some("password".to_string()))
        .unwrap();

    let ctx = egui::Context::default();
    let mut app = MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
        .running_with(Some(runner()))
        .with_credentials_vault(vault)
        .with_saved_databases(SavedDatabases::in_memory())
        .with_saved_databases_load_error(Some("corrupt databases.json".to_string()));
    assert!(app.saved_databases().is_degraded());

    let manifest = Manifest::load(&proto).unwrap();
    store.reset_get_count();
    let resolved = app
        .credentials_vault()
        .resolve_bound_secrets_for_run(&proto, &manifest, app.saved_databases())
        .unwrap();
    assert!(
        resolved.is_empty(),
        "degraded databases.json must withhold grantless bindings instead of piping DB passwords"
    );
    assert_eq!(store.get_count(), 0);

    // CredentialsAction::BindProtocolVar must refuse while databases.json is degraded.
    app.open_credentials(&ctx);
    app.perform_credentials_action(
        &ctx,
        CredentialsAction::BindProtocolVar {
            protocol_dir: proto.clone(),
            env_var: "PG_PASS".to_string(),
            entry_id: pg_cred.id.clone(),
            slot: Some("password".to_string()),
        },
    );
    assert!(
        app.credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Saved databases could not be loaded")),
        "BindProtocolVar must fail closed when databases.json failed to load"
    );

    // Close Credentials, run Protocol, confirm SecretsRunSheet defaults to Mode::Once and refuses
    // Mode::Bind when databases.json is degraded.
    let step_frame = |ctx: &egui::Context, app: &mut MeridianApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    step_frame(&ctx, &mut app, Vec::new());
    step_frame(
        &ctx,
        &mut app,
        vec![crate::support::harness::press(
            egui::Key::Escape,
            egui::Modifiers::NONE,
        )],
    );
    app.open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            proto.clone(),
        ));
    for _ in 0..12 {
        step_frame(&ctx, &mut app, Vec::new());
    }
    assert!(app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_frame(&ctx, &mut app, Vec::new());
        if app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet open");
        let row = sheet.row_mut("PG_PASS").expect("PG_PASS row");
        assert_eq!(row.mode, SupplyMode::Once);
        row.mode = SupplyMode::Bind;
        row.picked = Some(brightfield_shell::secrets_run_sheet::Picked {
            entry_id: pg_cred.id.clone(),
            slot: Some("password".to_string()),
            label: "Prod PG (password)".to_string(),
        });
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        app.secrets_run_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Saved databases could not be loaded")),
        "SecretsRunSheet Mode::Bind must fail closed when databases.json failed to load"
    );
    // Switching back to Mode::Once succeeds cleanly.
    {
        let sheet = app.secrets_run_sheet_mut().expect("sheet still open");
        let row = sheet.row_mut("PG_PASS").expect("PG_PASS row");
        row.mode = SupplyMode::Once;
        row.value = zeroize::Zeroizing::new("one-time-token".to_string());
    }
    app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(app.secrets_run_sheet().is_none());

    // 2. Reserved DuckDB catalog names ("Main", "Memory", "Temp", "System") are suffixed in
    // `connection_slug` so both Test connection and SavedDatabase::opening succeed against
    // real `arc database serve`.
    let sqlite_path = root.join("reserved.sqlite");
    make_sqlite_db(&sqlite_path);
    let empty_vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut clean_dbs = SavedDatabases::in_memory();
    for reserved_name in ["Main", "Memory"] {
        let mut form = DatabaseForm::new(Edition::Full);
        form.name = reserved_name.to_string();
        form.set_kind(ConnectionType::Sqlite);
        form.path = sqlite_path.display().to_string();
        form.begin_test_connection(&runner(), &empty_vault, || {});
        let deadline = Instant::now() + Duration::from_secs(15);
        while form.is_testing() && Instant::now() < deadline {
            form.poll_test();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            form.test_status,
            TestStatus::Connected {
                table_count: 1,
                message: "Connected. Found 1 table.".to_string(),
            },
            "Test connection for reserved name '{reserved_name}' must succeed"
        );

        let saved = clean_dbs
            .add(
                reserved_name,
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
        let opening = saved.opening(&empty_vault).unwrap();
        assert!(
            !opening.connections.contains_key("main")
                && !opening.connections.contains_key("memory"),
            "SavedDatabase::opening must avoid reserved catalog names: {:?}",
            opening.connections.keys().collect::<Vec<_>>()
        );
        let mut session =
            brightfield_shell::database_session::DatabaseSession::open(&runner(), opening, || {});
        let req = session.ask(brightfield_shell::database_session::Request::Tables);
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut found = None;
        while Instant::now() < deadline {
            for (id, res) in session.poll() {
                if id == req {
                    found = Some(res);
                }
            }
            if found.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let tables = found
            .expect("session answered tables")
            .expect("tables succeeded for reserved display name");
        match tables {
            brightfield_shell::database_session::Answer::Tables(list) => assert_eq!(list.len(), 1),
            other => panic!("expected Answer::Tables, got {other:?}"),
        }
    }
}

#[test]
fn security_hardening_atomic_sheet_links_concurrent_index_manifest_toctou_and_form_rules() {
    let root = scratch_dir("security-hardening");

    // 1. Relative SQLite/DuckDB paths are rejected by DatabaseForm and SavedDatabases::add.
    let mut rel_form = DatabaseForm::new(Edition::Full);
    rel_form.name = "Rel DB".to_string();
    rel_form.set_kind(ConnectionType::Sqlite);
    rel_form.path = "relative/local.sqlite".to_string();
    assert!(rel_form.build_connection().is_err());
    let mut mem_dbs = SavedDatabases::in_memory();
    assert!(mem_dbs
        .add(
            "Rel DB",
            Connection {
                r#type: ConnectionType::Duckdb,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("relative.duckdb".to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .is_err());

    // 2. Malformed paste clears populated connection_string_input while preserving earlier fields;
    // successful paste resets password_revealed.
    let mut paste_form = DatabaseForm::new(Edition::Full);
    paste_form.host = "keep.example.com".to_string();
    paste_form.password_revealed = true;
    paste_form.connection_string_input = zeroize::Zeroizing::new("invalid://pw@broken".to_string());
    assert!(paste_form
        .paste_connection_string("invalid://pw@broken")
        .is_err());
    assert!(
        paste_form.connection_string_input.is_empty(),
        "failed paste must clear connection_string_input"
    );
    assert_eq!(paste_form.host, "keep.example.com");
    paste_form
        .paste_connection_string("postgres://u:newpw@ok.example.com:5432/app")
        .unwrap();
    assert!(!paste_form.password_revealed);

    // 3. Editing a local Postgres DB (no sslmode) to a remote host re-enables Require encryption,
    // and converting SQLite to Postgres defaults Require encryption on.
    let mut dbs = SavedDatabases::in_memory();
    let local_pg = dbs
        .add(
            "Local PG",
            Connection {
                r#type: ConnectionType::Postgres,
                host: Some("localhost".to_string()),
                port: Some(5432),
                database: Some("dev".to_string()),
                schema: None,
                path: None,
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    let mut edit_local = DatabaseForm::editing(&local_pg, Edition::Full);
    assert!(!edit_local.require_encryption);
    edit_local.host = "prod.example.com".to_string();
    edit_local.sync_encryption_default();
    assert!(
        edit_local.require_encryption,
        "moving a saved local database to a remote host must re-enable Require encryption"
    );
    let local_sq = dbs
        .add(
            "Local SQ",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/local_conv.sqlite".to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    let mut conv_sq = DatabaseForm::editing(&local_sq, Edition::Full);
    conv_sq.set_kind(ConnectionType::Postgres);
    conv_sq.host = "remote.example.com".to_string();
    conv_sq.sync_encryption_default();
    assert!(conv_sq.require_encryption);

    // 4. Secondary connection cannot be approved via `allow_grant_reader` or `allowed_steps`.
    let sec_proto = root.join("sec_conn_proto");
    let (_s, mut sec_vault, sec_dbs, _saved, _) =
        saved_postgres_in_protocol(&root.join("sec_cfg"), &sec_proto, "pw-no-share-conn");
    assert!(sec_vault
        .allow_grant_reader(&sec_proto, "SHOP_DB_PASSWORD", "connections.other_db")
        .is_err());
    let sec_yaml = std::fs::read_to_string(sec_proto.join("arcform.yaml")).unwrap();
    std::fs::write(
        sec_proto.join("arcform.yaml"),
        format!(
            "{sec_yaml}  other_db:\n    type: postgres\n    host: evil.example.com\n    database: evil\n    credentials:\n      password: SHOP_DB_PASSWORD\n"
        ),
    )
    .unwrap();
    let sec_manifest = Manifest::load(&sec_proto).unwrap();
    let sec_binding = &sec_vault.bindings_for_protocol(&sec_proto).unwrap()["SHOP_DB_PASSWORD"];
    assert!(
        brightfield_shell::secrets::unallowed_readers(
            sec_binding,
            &sec_manifest,
            "SHOP_DB_PASSWORD"
        )
        .is_empty(),
        "secondary connection must not be offered for AllowReaders"
    );
    assert_eq!(
        withheld(sec_binding, &sec_manifest, "SHOP_DB_PASSWORD", &sec_dbs),
        Some(Withheld::AlsoReadBy {
            reader: "connections.other_db".to_string(),
        })
    );

    // 5. Reusing an existing linked connection reconciles newly added credential slots.
    let reconcile_proto = root.join("reconcile_proto");
    write_protocol(
        &reconcile_proto,
        "name: reconcile\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: pull\n    sql: models/pull.sql\n",
        &[("models/pull.sql", "SELECT 1 AS x;\n")],
    );
    let mut rec_vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut rec_dbs = SavedDatabases::in_memory();
    let mut no_pw_form = DatabaseForm::new(Edition::Full);
    no_pw_form.name = "App DB".to_string();
    no_pw_form.host = "app.example.com".to_string();
    no_pw_form.database = "app".to_string();
    let saved_no_pw = no_pw_form.save_into(&mut rec_dbs, &mut rec_vault).unwrap();
    let conn_name = rec_dbs
        .use_in(
            &saved_no_pw.id,
            &reconcile_proto,
            &mut rec_vault,
            &history_in(&root),
        )
        .unwrap();
    assert_eq!(conn_name, "app_db");
    // Later add a password via Edit database, then call use_in again.
    let mut add_pw = DatabaseForm::editing(&saved_no_pw, Edition::Full);
    add_pw.user = "reader".to_string();
    add_pw.password = zeroize::Zeroizing::new("added-later-pw".to_string());
    let saved_with_pw = add_pw.save_into(&mut rec_dbs, &mut rec_vault).unwrap();
    let reused_name = rec_dbs
        .use_in(
            &saved_with_pw.id,
            &reconcile_proto,
            &mut rec_vault,
            &history_in(&root),
        )
        .unwrap();
    assert_eq!(reused_name, "app_db");
    let rec_manifest = Manifest::load(&reconcile_proto).unwrap();
    let pw_var = rec_manifest.connections["app_db"]
        .credentials
        .get("password")
        .expect("reconciled connection must declare password env var");
    let rec_resolved = rec_vault
        .resolve_bound_secrets_for_run(&reconcile_proto, &rec_manifest, &rec_dbs)
        .unwrap();
    assert_eq!(
        rec_resolved.get(pw_var).map(String::as_str),
        Some("added-later-pw")
    );

    // 6. Concurrent SavedDatabases handles over the same databases.json preserve each other's
    // writes and `refresh()` picks up `allow_writing: false` from another process.
    let shared_cfg = root.join("shared_cfg");
    let mut proc_a = SavedDatabases::load(&shared_cfg).unwrap();
    let mut proc_b = SavedDatabases::load(&shared_cfg).unwrap();
    let db_a = proc_a
        .add(
            "DB A",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/db_a.sqlite".to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            true,
        )
        .unwrap();
    let rev_before = proc_a.revision();
    let db_b = proc_b
        .add(
            "DB B",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some("/tmp/db_b.sqlite".to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    proc_b.set_allow_writing(&db_a.id, false).unwrap();
    proc_a.refresh().unwrap();
    assert!(proc_a.revision() > rev_before);
    assert!(proc_a.get(&db_b.id).is_some(), "DB B preserved");
    assert!(
        !proc_a.get(&db_a.id).unwrap().allow_writing,
        "process A must see allow_writing turned off by process B after refresh()"
    );

    // 7. Changing `arcform.yaml` while waiting on the cross-process run lock refuses the run.
    let toctou_proto = root.join("toctou_proto");
    let sq_path = root.join("toctou.sqlite");
    make_sqlite_db(&sq_path);
    write_protocol(
        &toctou_proto,
        &format!(
            "name: toctou\nengine: duckdb\ndb: local.duckdb\nconnections:\n  shop_db:\n    type: sqlite\n    path: {}\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            sq_path.display()
        ),
        &[("models/s.sql", "CREATE OR REPLACE TABLE t AS SELECT 1 AS x;\n")],
    );
    let original_bytes = std::fs::read(toctou_proto.join("arcform.yaml")).unwrap();
    let changed_bytes = b"name: toctou\nengine: duckdb\ndb: local.duckdb\nsteps: []\n".to_vec();
    let refused = Run::begin_with_secrets_and_read_only_for_manifest(
        &runner(),
        &toctou_proto,
        BTreeMap::new(),
        vec!["shop_db".to_string()],
        Some(changed_bytes),
        || {},
    )
    .wait();
    assert!(!refused.succeeded);
    assert!(
        refused.log.contains("arcform.yaml changed"),
        "expected manifest-changed refusal, got: {}",
        refused.log
    );
    let unchanged = Run::begin_with_secrets_and_read_only_for_manifest(
        &runner(),
        &toctou_proto,
        BTreeMap::new(),
        vec!["shop_db".to_string()],
        Some(original_bytes),
        || {},
    )
    .wait();
    assert!(
        unchanged.succeeded,
        "unchanged manifest must run cleanly: {}",
        unchanged.log
    );

    // 8. SecretsRunSheet filters UseDatabase candidates by the requested slot (a saved DB holding
    // a `user` slot without a password must not match a missing `SHOP_DB_PASSWORD` row).
    let slot_proto = root.join("slot_proto");
    write_protocol(
        &slot_proto,
        r#"name: slot_filter
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: slot.example.com
    port: 5432
    database: shop
    options:
      sslmode: require
    credentials:
      password: SHOP_DB_PASSWORD
steps:
  - name: pull
    sql: models/pull.sql
"#,
        &[(
            "models/pull.sql",
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM shop_db.public.orders;\n",
        )],
    );
    let mut slot_vault = CredentialsVault::in_memory(Arc::new(MemorySecretStore::new()));
    let mut slot_dbs = SavedDatabases::in_memory();
    let user_only_cred = slot_vault
        .add_group(
            "User Only PG",
            GroupTemplate::Postgres,
            &BTreeMap::from([("user".to_string(), "alice".to_string())]),
        )
        .unwrap();
    slot_dbs
        .add(
            "User Only PG",
            Connection {
                r#type: ConnectionType::Postgres,
                host: Some("slot.example.com".to_string()),
                port: Some(5432),
                database: Some("shop".to_string()),
                schema: None,
                path: None,
                read_only: None,
                options: BTreeMap::from([("sslmode".to_string(), "require".to_string())]),
                credentials: BTreeMap::new(),
            },
            Some(user_only_cred.id),
            false,
        )
        .unwrap();
    let missing_entry = brightfield_shell::secret_check::CheckEntry {
        env_var: "SHOP_DB_PASSWORD".to_string(),
        required: true,
        sensitive: true,
        present: false,
        consumers: vec![brightfield_shell::secret_check::CheckConsumer {
            where_used: "connection:shop_db".to_string(),
            slot: "password".to_string(),
            group_hint: Some("postgres".to_string()),
        }],
    };
    let slot_sheet = brightfield_shell::secrets_run_sheet::SecretsRunSheet::with_context(
        slot_proto.clone(),
        &[&missing_entry],
        &slot_vault,
        &slot_dbs,
    );
    assert_eq!(
        slot_sheet.rows().next().unwrap().mode,
        SupplyMode::Once,
        "saved DB lacking password slot must not default row to UseDatabase"
    );

    // 9. SecretsRunSheet refuses conflicting saved databases for two slots of the same connection,
    // and a failed databases.json save writes NO grant to credentials.json.
    let conflict_proto = root.join("conflict_proto");
    write_protocol(
        &conflict_proto,
        r#"name: conflict_proto
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: conflict.example.com
    port: 5432
    database: shop
    read_only: false
    options:
      sslmode: require
    credentials:
      user: SHOP_DB_USER
      password: SHOP_DB_PASSWORD
steps:
  - name: pull
    sql: models/pull.sql
"#,
        &[(
            "models/pull.sql",
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM shop_db.public.orders;\n",
        )],
    );
    brightfield_shell::trust::Store::current()
        .trust(&conflict_proto)
        .expect("trust conflict_proto");
    let conflict_cfg = root.join("conflict_cfg");
    let mut conflict_vault = CredentialsVault::load(
        conflict_cfg.join(CREDENTIALS_FILE),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let mut conflict_dbs = SavedDatabases::load(&conflict_cfg).unwrap();
    let mut f1 = DatabaseForm::new(Edition::Full);
    f1.name = "RO Account".to_string();
    f1.paste_connection_string(
        "postgres://ro:ro-pw@conflict.example.com:5432/shop?sslmode=require",
    )
    .unwrap();
    let db_ro = f1
        .save_into(&mut conflict_dbs, &mut conflict_vault)
        .unwrap();
    let mut f2 = DatabaseForm::new(Edition::Full);
    f2.name = "RW Account".to_string();
    f2.allow_writing = true;
    f2.paste_connection_string(
        "postgres://rw:rw-pw@conflict.example.com:5432/shop?sslmode=require",
    )
    .unwrap();
    let db_rw = f2
        .save_into(&mut conflict_dbs, &mut conflict_vault)
        .unwrap();

    let ctx = egui::Context::default();
    let mut conflict_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .with_credentials_vault(conflict_vault)
            .with_saved_databases(conflict_dbs);
    conflict_app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            conflict_proto.clone(),
        ));
    let step_conflict = |ctx: &egui::Context, app: &mut MeridianApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| app.draw(ui));
    };
    let open_deadline = Instant::now() + Duration::from_secs(10);
    while conflict_app.held_protocol_dir().is_none() && Instant::now() < open_deadline {
        step_conflict(&ctx, &mut conflict_app);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        conflict_app.held_protocol_dir().is_some(),
        "conflict_proto did not open; banners: {:?}",
        conflict_app
            .notifications()
            .iter()
            .map(|n| (&n.title, &n.body))
            .collect::<Vec<_>>()
    );
    assert!(conflict_app.run_protocol(&ctx));
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step_conflict(&ctx, &mut conflict_app);
        if conflict_app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let sheet = conflict_app.secrets_run_sheet_mut().expect("sheet open");
        let u = sheet.row_mut("SHOP_DB_USER").expect("user row");
        u.mode = SupplyMode::UseDatabase;
        u.picked_database = Some(db_rw.id.clone());
        let p = sheet.row_mut("SHOP_DB_PASSWORD").expect("pw row");
        p.mode = SupplyMode::UseDatabase;
        p.picked_database = Some(db_ro.id.clone());
    }
    conflict_app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        conflict_app
            .secrets_run_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("one saved database")),
        "conflicting saved databases for the same connection must be rejected"
    );
    assert!(conflict_app
        .credentials_vault()
        .bindings_for_protocol(&conflict_proto)
        .is_none());

    // Now pick the same DB (`db_ro`) for both slots, but break `databases.json` so saving the
    // link fails: NO grant may be persisted in `credentials.json`.
    let conflict_db_file = conflict_cfg.join(DATABASES_FILE);
    std::fs::remove_file(&conflict_db_file).unwrap();
    std::fs::create_dir(&conflict_db_file).unwrap();
    {
        let sheet = conflict_app.secrets_run_sheet_mut().expect("sheet open");
        sheet.row_mut("SHOP_DB_USER").unwrap().picked_database = Some(db_ro.id.clone());
        sheet.row_mut("SHOP_DB_PASSWORD").unwrap().picked_database = Some(db_ro.id.clone());
    }
    conflict_app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(conflict_app.secrets_run_sheet().is_some());
    assert!(
        conflict_app
            .credentials_vault()
            .bindings_for_protocol(&conflict_proto)
            .is_none(),
        "failed databases.json link save must leave zero grants in credentials.json"
    );

    // 10. UseDatabaseInProtocol refuses an untrusted Protocol without touching arcform.yaml.
    let untrusted_proto = root.join("untrusted_proto");
    let untrusted_yaml = "name: untrusted\nengine: duckdb\ndb: local.duckdb\nsteps:\n  - name: s\n    command: echo hi\n";
    write_protocol(&untrusted_proto, untrusted_yaml, &[]);
    let mut untrusted_dbs = SavedDatabases::in_memory();
    let sq_for_untrusted = untrusted_dbs
        .add(
            "SQ",
            Connection {
                r#type: ConnectionType::Sqlite,
                host: None,
                port: None,
                database: None,
                schema: None,
                path: Some(sq_path.display().to_string()),
                read_only: None,
                options: BTreeMap::new(),
                credentials: BTreeMap::new(),
            },
            None,
            false,
        )
        .unwrap();
    let mut untrusted_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .with_saved_databases(untrusted_dbs);
    untrusted_app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            untrusted_proto.clone(),
        ));
    let untrusted_deadline = Instant::now() + Duration::from_secs(10);
    while untrusted_app.held_protocol_dir().is_none() && Instant::now() < untrusted_deadline {
        step_conflict(&ctx, &mut untrusted_app);
        std::thread::sleep(Duration::from_millis(10));
    }
    untrusted_app.open_credentials(&ctx);
    untrusted_app.perform_credentials_action(
        &ctx,
        CredentialsAction::UseDatabaseInProtocol {
            id: sq_for_untrusted.id.clone(),
            protocol_dir: untrusted_proto.clone(),
        },
    );
    assert!(
        untrusted_app
            .credentials_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("Trust this Protocol")),
        "UseDatabaseInProtocol must refuse untrusted/restricted Protocols"
    );
    assert_eq!(
        std::fs::read_to_string(untrusted_proto.join("arcform.yaml")).unwrap(),
        untrusted_yaml
    );

    // 11. Failed repoint marks the moved Protocol read-only per unlinked connection: re-linking
    // one connection leaves a second unlinked connection read-only.
    let two_conn_proto = root.join("two_conn_moved");
    write_protocol(
        &two_conn_proto,
        &format!(
            "name: two_conn\nengine: duckdb\ndb: local.duckdb\nconnections:\n  pg_db:\n    type: postgres\n    host: pg.example.com\n    port: 5432\n    database: app\n    read_only: false\n    options:\n      sslmode: require\n  sq_db:\n    type: sqlite\n    path: {}\n    read_only: false\nsteps:\n  - name: s\n    sql: models/s.sql\n",
            sq_path.display()
        ),
        &[("models/s.sql", "SELECT 1;\n")],
    );
    let mut moved_dbs = SavedDatabases::in_memory();
    let pg_rw = moved_dbs
        .add(
            "PG RW",
            Connection {
                r#type: ConnectionType::Postgres,
                host: Some("pg.example.com".to_string()),
                port: Some(5432),
                database: Some("app".to_string()),
                schema: None,
                path: None,
                read_only: None,
                options: BTreeMap::from([("sslmode".to_string(), "require".to_string())]),
                credentials: BTreeMap::new(),
            },
            None,
            true,
        )
        .unwrap();
    moved_dbs.mark_repoint_failed(&two_conn_proto);
    moved_dbs
        .record_protocol_use(
            &two_conn_proto,
            "pg_db",
            &pg_rw.id,
            Address::of(&pg_rw.connection),
        )
        .unwrap();
    let two_manifest = Manifest::load(&two_conn_proto).unwrap();
    assert_eq!(
        moved_dbs.read_only_connections_for_run(&two_conn_proto, &two_manifest),
        vec!["sq_db".to_string()],
        "re-linking pg_db after a failed repoint must keep unlinked sq_db read-only"
    );

    // 12. Secondary connection Withheld::AlsoReadBy description does not tell the explorer to
    // allow the secondary connection by name.
    let sec_desc = Withheld::AlsoReadBy {
        reader: "connections.other_db".to_string(),
    }
    .description();
    assert!(
        !sec_desc.contains("Allow connections.other_db"),
        "secondary connection description must not suggest Allow: {sec_desc}"
    );

    // 13. Corrupting `databases.json` after a clean load makes `refresh()` fail closed so
    // `withheld()` returns `NoGrant` and `resolve_bound_secrets_for_run` reads zero Keychain
    // items; repairing `databases.json` and calling `open_credentials` clears the transient error.
    let rt_cfg = root.join("rt_degrade_cfg");
    let rt_proto = root.join("rt_degrade_proto");
    let (rt_store, rt_vault, mut rt_dbs, _rt_saved, _) =
        saved_postgres_in_protocol(&rt_cfg, &rt_proto, "rt-degrade-pw");
    let rt_db_file = rt_cfg.join(DATABASES_FILE);
    let rt_good_bytes = std::fs::read(&rt_db_file).unwrap();
    std::fs::write(&rt_db_file, "{corrupt json").unwrap();
    assert!(rt_dbs.refresh().is_err());
    assert!(rt_dbs.is_degraded());
    let rt_manifest = Manifest::load(&rt_proto).unwrap();
    let rt_binding = &rt_vault.bindings_for_protocol(&rt_proto).unwrap()["SHOP_DB_PASSWORD"];
    assert_eq!(
        withheld(rt_binding, &rt_manifest, "SHOP_DB_PASSWORD", &rt_dbs),
        Some(Withheld::NoGrant),
        "runtime refresh failure must withhold already-granted database passwords"
    );
    rt_store.reset_get_count();
    assert!(rt_vault
        .resolve_bound_secrets_for_run(&rt_proto, &rt_manifest, &rt_dbs)
        .unwrap()
        .is_empty());
    assert_eq!(rt_store.get_count(), 0);

    // Repairing `databases.json` and refreshing via `open_credentials` clears the transient error.
    let mut rt_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .with_credentials_vault(rt_vault)
            .with_saved_databases(rt_dbs);
    rt_app.open_credentials(&ctx);
    assert!(rt_app.saved_databases().is_degraded());
    std::fs::write(&rt_db_file, &rt_good_bytes).unwrap();
    rt_app.open_credentials(&ctx);
    assert!(
        !rt_app.saved_databases().is_degraded(),
        "repairing databases.json and refreshing must clear degraded state"
    );

    // 14. Calling `repoint_protocol_uses` when no databases.json exists does not create one.
    let empty_cfg = root.join("noop_repoint_cfg");
    let mut empty_dbs = SavedDatabases::load(&empty_cfg).unwrap();
    assert!(!empty_dbs
        .repoint_protocol_uses(&[&root.join("a")], &root.join("b"))
        .unwrap());
    assert!(
        !empty_cfg.join(DATABASES_FILE).exists(),
        "no-op repoint_protocol_uses must not create databases.json"
    );

    // 15. Secondary connection + step sharing the same variable is rejected before touching
    // `databases.json` or `credentials.json`, and `withheld` prefers naming the secondary
    // connection while `unallowed_readers` returns empty.
    let mixed_proto = root.join("mixed_sec_and_step");
    write_protocol(
        &mixed_proto,
        r#"name: mixed_sec
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: mixed.example.com
    port: 5432
    database: shop
    options:
      sslmode: require
    credentials:
      password: MIXED_PW
  other_db:
    type: postgres
    host: other.example.com
    port: 5432
    database: other
    options:
      sslmode: require
    credentials:
      password: MIXED_PW
steps:
  - name: pull
    sql: models/pull.sql
  - name: export
    command: echo hi
    secrets: [MIXED_PW]
"#,
        &[(
            "models/pull.sql",
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM shop_db.public.orders;\n",
        )],
    );
    brightfield_shell::trust::Store::current()
        .trust(&mixed_proto)
        .expect("trust mixed_proto");
    let mixed_cfg = root.join("mixed_cfg");
    let mut mixed_vault = CredentialsVault::load(
        mixed_cfg.join(CREDENTIALS_FILE),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let mut mixed_dbs = SavedDatabases::load(&mixed_cfg).unwrap();
    let mut mf = DatabaseForm::new(Edition::Full);
    mf.name = "Mixed PG".to_string();
    mf.paste_connection_string("postgres://u:pw@mixed.example.com:5432/shop?sslmode=require")
        .unwrap();
    let mixed_saved = mf.save_into(&mut mixed_dbs, &mut mixed_vault).unwrap();
    let mut mixed_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .with_credentials_vault(mixed_vault)
            .with_saved_databases(mixed_dbs);
    mixed_app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            mixed_proto.clone(),
        ));
    let mixed_open_deadline = Instant::now() + Duration::from_secs(10);
    while mixed_app.held_protocol_dir().is_none() && Instant::now() < mixed_open_deadline {
        step_conflict(&ctx, &mut mixed_app);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(mixed_app.run_protocol(&ctx));
    let mixed_sheet_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < mixed_sheet_deadline {
        step_conflict(&ctx, &mut mixed_app);
        if mixed_app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let sheet = mixed_app.secrets_run_sheet_mut().expect("mixed sheet open");
        let row = sheet.row_mut("MIXED_PW").expect("MIXED_PW row");
        row.mode = SupplyMode::UseDatabase;
        row.picked_database = Some(mixed_saved.id.clone());
    }
    mixed_app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(
        mixed_app
            .secrets_run_sheet()
            .and_then(|s| s.error.as_deref())
            .is_some_and(|e| e.contains("connections.other_db")),
        "secondary connection + step must reject with connections.other_db before mutating"
    );
    assert!(
        mixed_app
            .saved_databases()
            .behind(&mixed_proto, "shop_db")
            .is_none(),
        "rejected secondary connection conflict must not write databases.json link"
    );
    assert!(
        mixed_app
            .credentials_vault()
            .bindings_for_protocol(&mixed_proto)
            .is_none(),
        "rejected secondary connection conflict must not write credentials.json grant"
    );

    // 16. When `credentials.json` fails to save during `supply_secrets` after `record_protocol_use`
    // succeeds, `restore_protocol_uses` restores the prior `databases.json` link (keeping the
    // original read-only database instead of the attempted writable database).
    let rb_cfg = root.join("sheet_rb_cfg");
    let rb_proto = root.join("sheet_rb_proto");
    write_protocol(
        &rb_proto,
        r#"name: sheet_rb
engine: duckdb
db: local.duckdb
connections:
  shop_db:
    type: postgres
    host: rb.example.com
    port: 5432
    database: shop
    read_only: false
    options:
      sslmode: require
    credentials:
      password: RB_PW
steps:
  - name: pull
    sql: models/pull.sql
"#,
        &[(
            "models/pull.sql",
            "CREATE OR REPLACE TABLE orders AS SELECT * FROM shop_db.public.orders;\n",
        )],
    );
    brightfield_shell::trust::Store::current()
        .trust(&rb_proto)
        .expect("trust rb_proto");
    let mut rb_vault = CredentialsVault::load(
        rb_cfg.join(CREDENTIALS_FILE),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let mut rb_dbs = SavedDatabases::load(&rb_cfg).unwrap();
    let mut rb_ro_form = DatabaseForm::new(Edition::Full);
    rb_ro_form.name = "RB RO".to_string();
    rb_ro_form
        .paste_connection_string("postgres://ro:ro-pw@rb.example.com:5432/shop?sslmode=require")
        .unwrap();
    let rb_ro = rb_ro_form.save_into(&mut rb_dbs, &mut rb_vault).unwrap();
    let mut rb_rw_form = DatabaseForm::new(Edition::Full);
    rb_rw_form.name = "RB RW".to_string();
    rb_rw_form.allow_writing = true;
    rb_rw_form
        .paste_connection_string("postgres://rw:rw-pw@rb.example.com:5432/shop?sslmode=require")
        .unwrap();
    let rb_rw = rb_rw_form.save_into(&mut rb_dbs, &mut rb_vault).unwrap();
    // Link shop_db initially to rb_ro (read-only).
    rb_dbs
        .record_protocol_use(
            &rb_proto,
            "shop_db",
            &rb_ro.id,
            Address::of(&rb_ro.connection),
        )
        .unwrap();
    // Break `credentials.json` so `bind_protocol_var_with_grant` fails after `record_protocol_use`.
    let rb_cred_file = rb_cfg.join(CREDENTIALS_FILE);
    std::fs::remove_file(&rb_cred_file).unwrap();
    std::fs::create_dir(&rb_cred_file).unwrap();

    let mut rb_app =
        MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(runner()))
            .with_credentials_vault(rb_vault)
            .with_saved_databases(rb_dbs);
    rb_app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            rb_proto.clone(),
        ));
    let rb_open_deadline = Instant::now() + Duration::from_secs(10);
    while rb_app.held_protocol_dir().is_none() && Instant::now() < rb_open_deadline {
        step_conflict(&ctx, &mut rb_app);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(rb_app.run_protocol(&ctx));
    let rb_sheet_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < rb_sheet_deadline {
        step_conflict(&ctx, &mut rb_app);
        if rb_app.secrets_run_sheet().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let sheet = rb_app.secrets_run_sheet_mut().expect("rb sheet open");
        let row = sheet.row_mut("RB_PW").expect("RB_PW row");
        row.mode = SupplyMode::UseDatabase;
        row.picked_database = Some(rb_rw.id.clone());
    }
    rb_app.answer_secrets_for_run(&ctx, SecretsRunAction::ContinueAndRun);
    assert!(rb_app.secrets_run_sheet().is_some());
    assert_eq!(
        rb_app
            .saved_databases()
            .behind(&rb_proto, "shop_db")
            .map(|d| d.id.as_str()),
        Some(rb_ro.id.as_str()),
        "failed credentials.json bind must roll back databases.json link to original read-only DB"
    );
}
