//! Bringing a Protocol's small outside files into `data/` keeps the originals untouched,
//! rewrites source references and `__source_file` lineage to relative paths, resolves name clashes
//! with `-2`/`-3`, and records a restorable version of each changed file in arc's per-file
//! history.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arc::spec::{HistoryKind, LocalHistory};
use brightfield_ossie::{Dataset, DatasetMeta, DecidedBy, Model, ModelMeta, Role};
use brightfield_shell::discovery::{write_model_file, MODEL_FILE};
use brightfield_shell::own_files;
use brightfield_shell::run::{Run, Runner};
use brightfield_shell::share_protocol::{bring_in, plan, Fate, SEED_LIMIT};

/// The scratch root every test in this file shares, with arc and Brightfield directories pointed
/// into it so nothing touches the developer's home directory.
fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-share-bring-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input", "moved"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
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

fn runner() -> Runner {
    Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))
}

fn run_protocol(dir: &Path) {
    let finished = Run::begin(&runner(), dir, || {}).wait();
    assert!(
        finished.succeeded,
        "arc run in {} failed:\n{}",
        dir.display(),
        finished.log
    );
}

fn query_pairs(db: &Path, sql: &str) -> Vec<(String, String)> {
    let conn = duckdb::Connection::open_with_flags(
        db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .unwrap(),
    )
    .unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn query_strings(db: &Path, sql: &str) -> Vec<String> {
    let conn = duckdb::Connection::open_with_flags(
        db,
        duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .unwrap(),
    )
    .unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Write a minimal `model.ossie.yaml` naming each table's source file so `bring_in` exercises the
/// model rewriter alongside SQL, `.sources.json`, and `datapackage.json`.
fn write_test_model(p: &own_files::OwnProtocol) {
    let datasets = p
        .sources
        .tables
        .iter()
        .map(|table| Dataset {
            name: table.name.clone(),
            description: None,
            metrics: Vec::new(),
            extras: Default::default(),
            source: format!("raw_{}", table.name),
            primary_key: Vec::new(),
            fields: Vec::new(),
            meta: DatasetMeta {
                role: Role::Unclear,
                role_evidence: Vec::new(),
                role_scores: None,
                folded_into: None,
                fold_column: None,
                combined_into: None,
                combination: None,
                excluded: false,
                decided_by: DecidedBy::Dovetail,
                source_file: table.file.to_string_lossy().into_owned(),
                source_part: table.part.clone(),
                rows: None,
                other: serde_json::Map::new(),
            },
            other_extensions: Vec::new(),
        })
        .collect();
    let model = Model {
        name: p
            .dir
            .file_name()
            .map_or_else(|| "files".to_string(), |n| n.to_string_lossy().into_owned()),
        description: None,
        metrics: Vec::new(),
        extras: Default::default(),
        datasets,
        relationships: Vec::new(),
        meta: ModelMeta {
            generator: "test".to_string(),
            pass: None,
            typing: None,
            sample_rows: None,
            rejected: Vec::new(),
            skipped_sources: Vec::new(),
            other: serde_json::Map::new(),
        },
        other_extensions: Vec::new(),
    };
    write_model_file(&p.dir, &brightfield_ossie::write(&model)).unwrap();
}

/// Copy a directory recursively so a test can run a brought-in Protocol from a completely
/// different folder on disk.
fn copy_dir_recursive(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_recursive(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

#[test]
fn bringing_files_in_makes_the_lineage_relative_and_leaves_the_originals() {
    let root = scratch();
    let input_dir = root.join("input/lineage");
    std::fs::create_dir_all(&input_dir).unwrap();
    let orders_csv = input_dir.join("orders.csv");
    let original_bytes = b"id,total\n1,12.50\n2,25.00\n3,7.25\n";
    std::fs::write(&orders_csv, original_bytes).unwrap();

    let mut p = own_files::create(&orders_csv).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    write_test_model(&p);

    let before = plan(&p.dir).unwrap();
    assert_eq!(before.to_bring_in().len(), 1);
    assert_eq!(before.to_bring_in()[0].fate, Fate::BringIn);

    let to_bring: Vec<PathBuf> = before
        .to_bring_in()
        .into_iter()
        .filter_map(|s| s.path.clone())
        .collect();
    let brought = bring_in(&p.dir, &to_bring).unwrap();
    assert_eq!(brought.len(), 1);
    assert!(
        brought[0].ends_with(Path::new("data/orders.csv")),
        "expected data/orders.csv, got {}",
        brought[0].display()
    );
    assert_eq!(std::fs::read(&brought[0]).unwrap(), original_bytes);
    assert_eq!(
        std::fs::read(&orders_csv).unwrap(),
        original_bytes,
        "original file must be byte-for-byte unchanged"
    );

    let after = plan(&p.dir).unwrap();
    assert!(after.blocker().is_none(), "{:?}", after.blocker());
    assert!(after.to_bring_in().is_empty(), "{:?}", after.to_bring_in());
    assert_eq!(after.sources.len(), 1);
    assert_eq!(after.sources[0].fate, Fate::Travels);
    assert_eq!(after.sources[0].label, "data/orders.csv");

    // Copy the Protocol folder to an unrelated folder and run `arc run` there (our process cwd
    // is the cargo workspace, not the Protocol folder) so the run relies only on relative paths.
    let elsewhere = root.join("moved/lineage-elsewhere");
    let _ = std::fs::remove_dir_all(&elsewhere);
    copy_dir_recursive(&p.dir, &elsewhere);
    run_protocol(&elsewhere);

    let db = arc::spec::protocol_db_path(&elsewhere).unwrap();
    let lineage = query_strings(
        &db,
        "SELECT __source_file FROM raw_orders ORDER BY __source_row",
    );
    assert_eq!(
        lineage,
        vec!["data/orders.csv", "data/orders.csv", "data/orders.csv"]
    );
}

#[test]
fn two_files_of_one_name_come_in_under_two_names() {
    let root = scratch();
    let dir_a = root.join("input/clash/a");
    let dir_b = root.join("input/clash/b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let orders_a = dir_a.join("orders.csv");
    let orders_b = dir_b.join("orders.csv");
    let bytes_a = b"id,region\n1,north\n";
    let bytes_b = b"id,region\n2,south\n";
    std::fs::write(&orders_a, bytes_a).unwrap();
    std::fs::write(&orders_b, bytes_b).unwrap();

    let mut p = own_files::create_all(&[orders_a.clone(), orders_b.clone()], Vec::new()).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    write_test_model(&p);

    let brought = bring_in(&p.dir, &[orders_a.clone(), orders_b.clone()]).unwrap();
    assert_eq!(brought.len(), 2);
    assert!(
        brought[0].ends_with(Path::new("data/orders.csv")),
        "{}",
        brought[0].display()
    );
    assert!(
        brought[1].ends_with(Path::new("data/orders-2.csv")),
        "{}",
        brought[1].display()
    );
    assert_eq!(std::fs::read(&orders_a).unwrap(), bytes_a);
    assert_eq!(std::fs::read(&orders_b).unwrap(), bytes_b);
    assert_eq!(std::fs::read(&brought[0]).unwrap(), bytes_a);
    assert_eq!(std::fs::read(&brought[1]).unwrap(), bytes_b);

    let after = plan(&p.dir).unwrap();
    assert!(after.blocker().is_none(), "{:?}", after.blocker());
    assert!(after.to_bring_in().is_empty(), "{:?}", after.to_bring_in());
    let labels: Vec<&str> = after.sources.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, vec!["data/orders.csv", "data/orders-2.csv"]);
    assert!(after.sources.iter().all(|s| s.fate == Fate::Travels));

    run_protocol(&p.dir);
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let first = query_pairs(
        &db,
        "SELECT __source_file, region FROM raw_orders ORDER BY __source_row",
    );
    let second = query_pairs(
        &db,
        "SELECT __source_file, region FROM raw_orders_2 ORDER BY __source_row",
    );
    assert_eq!(
        first,
        vec![("data/orders.csv".to_string(), "north".to_string())]
    );
    assert_eq!(
        second,
        vec![("data/orders-2.csv".to_string(), "south".to_string())]
    );
}

#[test]
fn each_file_bringing_in_changes_restores_from_history() {
    let root = scratch();
    let input_dir = root.join("input/history-restore");
    std::fs::create_dir_all(&input_dir).unwrap();
    let orders_csv = input_dir.join("orders.csv");
    std::fs::write(&orders_csv, b"id,total\n1,10.0\n").unwrap();

    let mut p = own_files::create(&orders_csv).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    let packages = own_files::write_packages(&p).unwrap();
    write_test_model(&p);

    let mut tracked_files = vec![
        p.dir.join("models/01_load_orders.sql"),
        p.dir.join(".sources.json"),
        p.dir.join(MODEL_FILE),
    ];
    tracked_files.extend(packages);

    #[cfg(unix)]
    let before_modes: Vec<u32> = {
        use std::os::unix::fs::PermissionsExt as _;
        tracked_files
            .iter()
            .map(|path| std::fs::metadata(path).unwrap().permissions().mode())
            .collect()
    };

    let before_texts: Vec<(PathBuf, String)> = tracked_files
        .iter()
        .map(|path| (path.clone(), std::fs::read_to_string(path).unwrap()))
        .collect();

    bring_in(&p.dir, std::slice::from_ref(&orders_csv)).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for (path, before_mode) in tracked_files.iter().zip(before_modes) {
            let after_mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(
                after_mode,
                before_mode,
                "rewriting {} must preserve its file mode",
                path.display()
            );
        }
    }

    let history = LocalHistory::at_root(root.join("history"));
    for (path, before_text) in &before_texts {
        let after_text = std::fs::read_to_string(path).unwrap();
        assert_ne!(
            &after_text,
            before_text,
            "expected {} to change",
            path.display()
        );
        let entries = history.entries_for_file(path).unwrap();
        let checkpoint = entries
            .iter()
            .find(|entry| entry.kind == HistoryKind::Checkpoint)
            .unwrap_or_else(|| {
                panic!(
                    "expected a checkpoint entry for {}, got {entries:?}",
                    path.display()
                )
            });
        let recorded = history.read_for_file(path, &checkpoint.id).unwrap();
        assert_eq!(
            &recorded,
            before_text,
            "checkpoint for {} should hold exact pre-change text",
            path.display()
        );
        history.restore_for_file(path, &checkpoint.id).unwrap();
        assert_eq!(
            &std::fs::read_to_string(path).unwrap(),
            before_text,
            "restoring {} should give back the original file",
            path.display()
        );
    }

    let restored_plan = plan(&p.dir).unwrap();
    assert_eq!(restored_plan.to_bring_in().len(), 1);
    assert_eq!(restored_plan.to_bring_in()[0].fate, Fate::BringIn);
}

#[test]
fn an_inside_file_named_by_an_absolute_path_is_rewritten_relative() {
    let root = scratch();
    let proto = root.join("protocols/inside-abs");
    let _ = std::fs::remove_dir_all(&proto);
    std::fs::create_dir_all(proto.join("models")).unwrap();
    std::fs::create_dir_all(proto.join("raw")).unwrap();
    let inside_csv = proto.join("raw/lookup.csv");
    std::fs::write(&inside_csv, "k,v\n1,a\n").unwrap();

    let outside_dir = root.join("input/inside-abs");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_csv = outside_dir.join("sales.csv");
    std::fs::write(&outside_csv, "id,k\n10,1\n").unwrap();

    let inside_abs = inside_csv.canonicalize().unwrap();
    let outside_abs = outside_csv.canonicalize().unwrap();

    std::fs::write(
        proto.join("arcform.yaml"),
        "name: inside-abs\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    )
    .unwrap();
    std::fs::write(
        proto.join("models/01_load.sql"),
        format!(
            "CREATE OR REPLACE TABLE joined AS \
             SELECT * FROM read_csv('{}') JOIN read_csv('{}') USING (k);\n",
            outside_abs.display(),
            inside_abs.display(),
        ),
    )
    .unwrap();

    let brought = bring_in(&proto, std::slice::from_ref(&outside_csv)).unwrap();
    assert_eq!(brought.len(), 1);
    assert!(brought[0].ends_with(Path::new("data/sales.csv")));
    assert!(
        !proto.join("data/lookup.csv").exists(),
        "an inside file must not be duplicated into data/"
    );

    let sql = std::fs::read_to_string(proto.join("models/01_load.sql")).unwrap();
    assert!(sql.contains("'data/sales.csv'"), "{sql}");
    assert!(sql.contains("'raw/lookup.csv'"), "{sql}");
    assert!(!sql.contains(&inside_abs.display().to_string()), "{sql}");

    let after = plan(&proto).unwrap();
    assert!(after.blocker().is_none(), "{:?}", after.blocker());
    assert!(after.to_bring_in().is_empty(), "{:?}", after.to_bring_in());
    let labels: Vec<&str> = after.sources.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, vec!["data/sales.csv", "raw/lookup.csv"]);
}

#[test]
fn bringing_in_a_file_that_clashes_with_an_existing_data_file_takes_the_next_number() {
    let root = scratch();
    let proto = root.join("protocols/existing-clash");
    let _ = std::fs::remove_dir_all(&proto);
    std::fs::create_dir_all(proto.join("models")).unwrap();
    std::fs::create_dir_all(proto.join("data")).unwrap();
    let existing = proto.join("data/orders.csv");
    std::fs::write(&existing, "id\n100\n").unwrap();

    let outside_dir = root.join("input/existing-clash");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside = outside_dir.join("orders.csv");
    std::fs::write(&outside, "id\n200\n").unwrap();
    let outside_abs = outside.canonicalize().unwrap();

    std::fs::write(
        proto.join("arcform.yaml"),
        "name: existing-clash\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    )
    .unwrap();
    std::fs::write(
        proto.join("models/01_load.sql"),
        format!(
            "CREATE OR REPLACE TABLE both_orders AS \
             SELECT * FROM read_csv('data/orders.csv') UNION ALL SELECT * FROM read_csv('{}');\n",
            outside_abs.display(),
        ),
    )
    .unwrap();

    let brought = bring_in(&proto, std::slice::from_ref(&outside)).unwrap();
    assert_eq!(brought.len(), 1);
    assert!(brought[0].ends_with(Path::new("data/orders-2.csv")));
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "id\n100\n");
    assert_eq!(std::fs::read_to_string(&brought[0]).unwrap(), "id\n200\n");

    let sql = std::fs::read_to_string(proto.join("models/01_load.sql")).unwrap();
    assert!(sql.contains("read_csv('data/orders.csv')"), "{sql}");
    assert!(sql.contains("read_csv('data/orders-2.csv')"), "{sql}");
}

#[test]
fn bringing_in_refuses_a_file_over_the_seed_limit_without_touching_the_protocol() {
    let root = scratch();
    let proto = root.join("protocols/over-limit");
    let _ = std::fs::remove_dir_all(&proto);
    std::fs::create_dir_all(proto.join("models")).unwrap();

    let outside_dir = root.join("input/over-limit");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let big = outside_dir.join("big.csv");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(SEED_LIMIT + 1).unwrap();
    drop(f);

    let sql_text = format!(
        "CREATE OR REPLACE TABLE t AS SELECT * FROM read_csv('{}');\n",
        big.canonicalize().unwrap().display()
    );
    std::fs::write(
        proto.join("arcform.yaml"),
        "name: over-limit\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    )
    .unwrap();
    std::fs::write(proto.join("models/01_load.sql"), &sql_text).unwrap();

    let err = bring_in(&proto, std::slice::from_ref(&big)).unwrap_err();
    assert!(err.contains("big.csv"), "{err}");
    assert!(!proto.join("data").exists());
    assert_eq!(
        std::fs::read_to_string(proto.join("models/01_load.sql")).unwrap(),
        sql_text
    );
}

#[test]
fn bringing_in_a_quoted_filename_and_operator_input_rewrites_and_records_history() {
    let root = scratch();
    let outside_dir = root.join("input/quoted-and-op");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let quoted_csv = outside_dir.join("hugh's orders.csv");
    std::fs::write(&quoted_csv, "id,amount\n1,42\n").unwrap();
    let op_csv = outside_dir.join("extra.csv");
    std::fs::write(&op_csv, "k\n1\n").unwrap();

    let quoted_abs = quoted_csv.canonicalize().unwrap();
    let op_abs = op_csv.canonicalize().unwrap();

    let proto = root.join("protocols/quoted-and-op");
    let _ = std::fs::remove_dir_all(&proto);
    std::fs::create_dir_all(proto.join("models")).unwrap();
    std::fs::create_dir_all(proto.join("scripts")).unwrap();
    std::fs::write(proto.join("scripts/build.py"), "print('ok')\n").unwrap();
    let manifest_before = format!(
        concat!(
            "name: quoted-and-op\n",
            "engine: duckdb\n",
            "steps:\n",
            "  - name: load\n",
            "    sql: models/01_load.sql\n",
            "  - name: inspect\n",
            "    op: uv@1\n",
            "    with:\n",
            "      script: scripts/build.py\n",
            "      sha256: \"0000000000000000000000000000000000000000000000000000000000000000\"\n",
            "      reads:\n",
            "        - {}\n",
            "      produces:\n",
            "        - build/summary.parquet\n",
        ),
        op_abs.display()
    );
    std::fs::write(proto.join("arcform.yaml"), &manifest_before).unwrap();
    let escaped = quoted_abs.display().to_string().replace('\'', "''");
    std::fs::write(
        proto.join("models/01_load.sql"),
        format!(
            "CREATE OR REPLACE TABLE raw_orders AS \
             SELECT '{escaped}' AS __source_file, * FROM read_csv('{escaped}');\n"
        ),
    )
    .unwrap();

    let brought = bring_in(&proto, &[quoted_csv.clone(), op_csv.clone()]).unwrap();
    assert_eq!(brought.len(), 2);
    assert!(brought[0].ends_with(Path::new("data/hugh's orders.csv")));
    assert!(brought[1].ends_with(Path::new("data/extra.csv")));

    let sql = std::fs::read_to_string(proto.join("models/01_load.sql")).unwrap();
    assert!(
        sql.contains("'data/hugh''s orders.csv' AS __source_file"),
        "{sql}"
    );
    assert!(sql.contains("read_csv('data/hugh''s orders.csv')"), "{sql}");

    let manifest_after = std::fs::read_to_string(proto.join("arcform.yaml")).unwrap();
    assert!(
        manifest_after.contains("data/extra.csv"),
        "{manifest_after}"
    );
    assert!(
        !manifest_after.contains(&op_abs.display().to_string()),
        "{manifest_after}"
    );

    let after = plan(&proto).unwrap();
    assert!(after.blocker().is_none(), "{:?}", after.blocker());
    assert!(after.to_bring_in().is_empty(), "{:?}", after.to_bring_in());

    let history = LocalHistory::at_root(root.join("history"));
    let manifest_entries = history
        .entries_for_file(&proto.join("arcform.yaml"))
        .unwrap();
    let checkpoint = manifest_entries
        .iter()
        .find(|e| e.kind == HistoryKind::Checkpoint)
        .expect("arcform.yaml should have a checkpoint");
    assert_eq!(
        history
            .read_for_file(&proto.join("arcform.yaml"), &checkpoint.id)
            .unwrap(),
        manifest_before
    );
}

#[cfg(unix)]
#[test]
fn bringing_in_a_symlink_pointing_outside_copies_its_target_and_rewrites_the_link() {
    let root = scratch();
    let outside_dir = root.join("input/symlink-outside");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside_csv = outside_dir.join("real.csv");
    std::fs::write(&outside_csv, "id\n7\n").unwrap();

    let proto = root.join("protocols/symlink-outside");
    let _ = std::fs::remove_dir_all(&proto);
    std::fs::create_dir_all(proto.join("models")).unwrap();
    std::fs::create_dir_all(proto.join("links")).unwrap();
    std::os::unix::fs::symlink(&outside_csv, proto.join("links/ext.csv")).unwrap();

    std::fs::write(
        proto.join("arcform.yaml"),
        "name: symlink-outside\nengine: duckdb\nsteps:\n  - name: load\n    sql: models/01_load.sql\n",
    )
    .unwrap();
    std::fs::write(
        proto.join("models/01_load.sql"),
        "CREATE OR REPLACE TABLE raw_ext AS SELECT * FROM read_csv('links/ext.csv');\n",
    )
    .unwrap();

    let before = plan(&proto).unwrap();
    assert_eq!(before.to_bring_in().len(), 1);
    let to_bring: Vec<PathBuf> = before
        .to_bring_in()
        .into_iter()
        .filter_map(|s| s.path.clone())
        .collect();

    let brought = bring_in(&proto, &to_bring).unwrap();
    assert_eq!(brought.len(), 1);
    assert!(brought[0].ends_with(Path::new("data/real.csv")));
    assert_eq!(std::fs::read_to_string(&brought[0]).unwrap(), "id\n7\n");

    let sql = std::fs::read_to_string(proto.join("models/01_load.sql")).unwrap();
    assert!(sql.contains("read_csv('data/real.csv')"), "{sql}");

    let after = plan(&proto).unwrap();
    assert!(after.blocker().is_none(), "{:?}", after.blocker());
    assert!(after.to_bring_in().is_empty(), "{:?}", after.to_bring_in());
    assert_eq!(after.sources.len(), 1);
    assert_eq!(after.sources[0].fate, Fate::Travels);
    assert_eq!(after.sources[0].label, "data/real.csv");
}
