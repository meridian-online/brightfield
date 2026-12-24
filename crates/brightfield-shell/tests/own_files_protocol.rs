//! An analyst's own files written as a Protocol folder: the load steps arc runs, the raw tables
//! they leave, the profile and the data packages.
//!
//! Every test points the config directory and arc's directories at a scratch folder of its own
//! before anything reads them, so no Protocol lands under the developer's real data directory.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::support::harness::runner;
use brightfield_engine::{ProfileOutcome, SemanticType};
use brightfield_shell::{column_record, own_files};

/// The scratch root every test in this file shares, with the environment pointed into it.
fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-own-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any test in this file reads them, and never changed.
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

/// A folder of two CSVs, named `name` so no two tests number the same Protocol.
fn csv_folder(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("customers.csv"),
        "id,name,email\n1,Ada,ada@example.com\n2,Bo,bo@example.org\n3,Cy,cy@example.net\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("orders.csv"),
        "id,customer_id,total\n10,1,9.5\n11,2,20.0\n",
    )
    .unwrap();
    dir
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

#[test]
fn creates_numbered_folder() {
    let root = scratch();
    let input = csv_folder("numbered");
    let one = own_files::create(&input).unwrap();
    let two = own_files::create(&input).unwrap();
    assert_eq!(one.dir.parent().unwrap(), root.join("protocols"));
    assert_eq!(one.dir.file_name().unwrap(), "numbered");
    assert_eq!(two.dir.file_name().unwrap(), "numbered-2");
}

#[test]
fn manifest_has_one_load_step_per_table() {
    let p = own_files::create(&csv_folder("manifest")).unwrap();
    let text = std::fs::read_to_string(p.dir.join("arcform.yaml")).unwrap();
    let manifest: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
    assert_eq!(manifest["engine"], "duckdb");
    assert_eq!(
        manifest["name"],
        *p.dir.file_name().unwrap().to_str().unwrap()
    );
    let steps = manifest["steps"].as_sequence().unwrap();
    let names: Vec<_> = steps.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["load_customers", "load_orders"]);
    assert_eq!(steps[0]["sql"], "models/01_load_customers.sql");
    let sql = std::fs::read_to_string(p.dir.join("models/01_load_customers.sql")).unwrap();
    assert!(sql.contains("customers.csv"), "{sql}");
}

#[test]
fn raw_tables_carry_lineage() {
    let input = csv_folder("lineage");
    let p = own_files::create(&input).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let rows = query_strings(
        &db,
        "SELECT __source_file || '|' || coalesce(__source_part, 'NULL') || '|' || __source_row \
         FROM raw_customers ORDER BY __source_row",
    );
    let file = input.join("customers.csv");
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0],
        format!("{}|NULL|1", std::path::absolute(&file).unwrap().display())
    );
    assert!(rows[2].ends_with("|NULL|3"));
}

/// Profile and package a CSV folder; the shared setup of the two tests below.
fn packaged(name: &str) -> (own_files::OwnProtocol, Vec<PathBuf>) {
    let mut p = own_files::create(&csv_folder(name)).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    let written = own_files::write_packages(&p).unwrap();
    (p, written)
}

#[test]
fn packages_name_each_field() {
    let (p, written) = packaged("packages");
    assert_eq!(written.len(), 2);
    let text = std::fs::read_to_string(p.dir.join("packages/customers/datapackage.json")).unwrap();
    let package: serde_json::Value = serde_json::from_str(&text).unwrap();
    let fields = package["resources"][0]["schema"]["fields"]
        .as_array()
        .unwrap();
    let names: Vec<_> = fields.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["id", "name", "email"]);
    assert_eq!(fields[0]["type"], "integer");
    let orders = std::fs::read_to_string(p.dir.join("packages/orders/datapackage.json")).unwrap();
    let orders: serde_json::Value = serde_json::from_str(&orders).unwrap();
    let total = &orders["resources"][0]["schema"]["fields"][2];
    assert_eq!(
        (total["name"].as_str(), total["type"].as_str()),
        (Some("total"), Some("number"))
    );
    // The resource points back at the file the analyst gave, relative to the package.
    let path = package["resources"][0]["path"].as_str().unwrap();
    assert!(
        p.dir
            .join("packages/customers")
            .join(path)
            .canonicalize()
            .is_ok(),
        "{path}"
    );
}

#[test]
fn protocol_package_carries_x_brightfield() {
    let (p, _) = packaged("x_brightfield");
    let path = p.dir.join("packages/orders/datapackage.json");
    let mut record = column_record::read_record(&path, "orders")
        .unwrap()
        .unwrap();
    let total = record.fields.get_mut("total").unwrap();
    total.written.currency_symbol = Some("£".into());
    total.prefer.number_format = Some(",.0f".into());
    column_record::write_record(&path, "orders", &record).unwrap();

    // Writing the packages again, as a later open of the Protocol does, keeps the analyst's
    // preference. How the column was written is read again from the values, and `total` is not
    // a cast currency column, so the placed symbol goes.
    own_files::write_packages(&p).unwrap();

    let again = column_record::read_record(&path, "orders")
        .unwrap()
        .unwrap();
    let total = &again.fields["total"];
    assert_eq!(total.written, column_record::Written::default());
    assert_eq!(total.prefer.number_format.as_deref(), Some(",.0f"));
}

const CURRENCY: &str = "finance.currency.amount";

/// Set `column`'s label on `resource` in the package at `package` as an analyst's accepted one, or
/// take its label away when `label` is `None`; `number_format` is put on it as a preference when
/// given.
fn nominate(
    package: &Path,
    resource: &str,
    column: &str,
    label: Option<&str>,
    number_format: Option<&str>,
) {
    let mut record = column_record::read_record(package, resource)
        .unwrap()
        .unwrap();
    let field = record.fields.get_mut(column).unwrap();
    field.label = label.map(str::to_string);
    field.nominated = label.is_some();
    if let Some(format) = number_format {
        field.prefer.number_format = Some(format.to_string());
    }
    column_record::write_record(package, resource, &record).unwrap();
}

fn written_of(package: &Path, resource: &str, column: &str) -> column_record::FieldRecord {
    column_record::read_record(package, resource)
        .unwrap()
        .unwrap()
        .fields
        .remove(column)
        .unwrap()
}

/// Write a one-sheet workbook at `book` whose `amount` column holds `amounts`, beside a `region`
/// column; false when the excel extension cannot be had here.
fn write_book(book: &Path, amounts: [&str; 2]) -> bool {
    let conn = duckdb::Connection::open_in_memory().unwrap();
    if let Err(e) = conn.execute_batch("INSTALL excel; LOAD excel;") {
        eprintln!("skipping: the excel extension cannot be installed here: {e}");
        return false;
    }
    conn.execute_batch(&format!(
        "COPY (SELECT * FROM (VALUES ('{}', 'North'), ('{}', 'South')) t(amount, region)) \
         TO '{}' (FORMAT xlsx, HEADER true)",
        amounts[0],
        amounts[1],
        book.display()
    ))
    .unwrap();
    true
}

#[test]
fn protocol_package_records_how_a_column_was_written() {
    let dir = scratch().join("input").join("written_book");
    std::fs::create_dir_all(&dir).unwrap();
    let book = dir.join("book.xlsx");
    if !write_book(&book, ["£1,234.50", "(£12.00)"]) {
        return;
    }
    let mut p = own_files::create(&book).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    let package = p.dir.join("packages/book/datapackage.json");
    // The label FineType would give, accepted, so the test needs no FineType bundle.
    nominate(&package, "book_sheet1", "amount", Some(CURRENCY), None);
    own_files::write_packages(&p).unwrap();

    let amount = written_of(&package, "book_sheet1", "amount");
    assert_eq!(amount.written.currency_symbol.as_deref(), Some("£"));
    assert_eq!(
        amount.written.negatives,
        Some(column_record::Negatives::Parentheses)
    );
    let region = written_of(&package, "book_sheet1", "region");
    assert_eq!(region.written, column_record::Written::default());

    // The sheet is re-exported in dollars with minus signs, and the analyst prefers a format.
    assert!(write_book(&book, ["$1,234.50", "-$12.00"]));
    nominate(
        &package,
        "book_sheet1",
        "amount",
        Some(CURRENCY),
        Some(",.0f"),
    );
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::write_packages(&p).unwrap();

    let amount = written_of(&package, "book_sheet1", "amount");
    assert_eq!(amount.written.currency_symbol.as_deref(), Some("$"));
    assert_eq!(
        amount.written.negatives,
        Some(column_record::Negatives::Minus)
    );
    assert_eq!(amount.prefer.number_format.as_deref(), Some(",.0f"));
}

/// A folder holding `sales.csv`, whose `amount` column is written in sterling with parentheses.
fn sterling_folder(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("sales.csv"),
        "id,amount\n1,\"£1,234.50\"\n2,(£12.00)\n",
    )
    .unwrap();
    dir
}

#[test]
fn a_column_no_longer_cast_loses_its_written() {
    let mut p = own_files::create(&sterling_folder("written_uncast")).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    let package = p.dir.join("packages/sales/datapackage.json");
    nominate(&package, "sales", "amount", Some(CURRENCY), None);
    own_files::write_packages(&p).unwrap();
    assert_eq!(
        written_of(&package, "sales", "amount")
            .written
            .currency_symbol
            .as_deref(),
        Some("£")
    );

    // The label is taken away, so the silver table no longer casts `amount`.
    nominate(&package, "sales", "amount", None, None);
    own_files::write_packages(&p).unwrap();
    assert_eq!(
        written_of(&package, "sales", "amount").written,
        column_record::Written::default()
    );
}

#[test]
fn protocol_written_is_read_from_the_raw_table() {
    let mut p = own_files::create(&sterling_folder("written_raw")).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    let package = p.dir.join("packages/sales/datapackage.json");
    nominate(&package, "sales", "amount", Some(CURRENCY), None);

    // The silver table casts `amount` to a number, whose text holds no symbol.
    let model = brightfield_ossie::read(&format!(
        r#"version: 0.2.0.dev0
name: written
datasets:
- name: sales
  source: sales.csv
  fields:
  - name: id
    expression: {{sql: id}}
  - name: amount
    expression: {{sql: amount}}
    custom_extensions:
    - vendor_name: MERIDIAN
      data: '{{"finetype":"{CURRENCY}","decided_by":"dovetail"}}'
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{{"role":"event","excluded":false,"decided_by":"dovetail","source_file":"sales.csv"}}'
custom_extensions:
- vendor_name: MERIDIAN
  data: '{{"generator":"test"}}'
"#
    ))
    .unwrap();
    own_files::write_silver(&p, &model).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    assert_eq!(
        query_strings(&db, "SELECT CAST(amount AS VARCHAR) FROM sales ORDER BY id"),
        ["1234.50", "-12.00"]
    );

    own_files::write_packages(&p).unwrap();
    let amount = written_of(&package, "sales", "amount");
    assert_eq!(amount.written.currency_symbol.as_deref(), Some("£"));
    assert_eq!(
        amount.written.negatives,
        Some(column_record::Negatives::Parentheses)
    );
}

#[test]
fn protocol_package_keeps_a_nominated_label() {
    let (p, _) = packaged("nominated");
    let path = p.dir.join("packages/customers/datapackage.json");
    let mut record = column_record::read_record(&path, "customers")
        .unwrap()
        .unwrap();
    let name = record.fields.get_mut("name").unwrap();
    name.label = Some("identity.person.full_name".into());
    name.nominated = true;
    column_record::write_record(&path, "customers", &record).unwrap();

    own_files::write_packages(&p).unwrap();

    let again = column_record::read_record(&path, "customers")
        .unwrap()
        .unwrap();
    assert!(again.fields["name"].nominated);
    assert_eq!(
        again.fields["name"].label.as_deref(),
        Some("identity.person.full_name")
    );
    assert!(!again.fields["email"].nominated);
}

#[test]
fn broken_package_is_regenerated() {
    let (p, _) = packaged("broken_package");
    let path = p.dir.join("packages/customers/datapackage.json");
    std::fs::write(&path, "{\"resources\": [").unwrap();
    own_files::write_packages(&p).unwrap();
    let package: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(package["resources"][0]["name"], "customers");
}

#[test]
fn profile_labels_email_column() {
    let (p, _) = packaged("labels");
    let customers = p.profiles.iter().find(|s| s.name == "customers").unwrap();
    let ProfileOutcome::Profiled { columns, .. } = &customers.outcome else {
        panic!("not profiled: {:?}", customers.outcome);
    };
    assert!(columns.iter().all(|c| !c.name.starts_with("__source_")));
    let email = columns.iter().find(|c| c.name == "email").unwrap();
    if matches!(email.semantic, SemanticType::NotAsked) {
        eprintln!("skipping the label assertion: no FineType bundle beside the test binary");
        return;
    }
    let label = email
        .semantic
        .label()
        .expect("a label for the email column");
    assert!(label.ends_with(".email"), "{label}");
    let text = std::fs::read_to_string(p.dir.join("packages/customers/datapackage.json")).unwrap();
    assert!(
        text.contains(&format!("\"x-finetype-label\": \"{label}\"")),
        "{text}"
    );
}

/// A workbook and a SQLite file load under arc's own DuckDB, which installs each extension.
#[test]
fn workbook_and_sqlite_files_load_under_arc() {
    let dir = scratch().join("input").join("mixed");
    std::fs::create_dir_all(&dir).unwrap();
    let conn = duckdb::Connection::open_in_memory().unwrap();
    if let Err(e) = conn.execute_batch("INSTALL excel; LOAD excel; INSTALL sqlite; LOAD sqlite;") {
        eprintln!("skipping: the excel and sqlite extensions cannot be installed here: {e}");
        return;
    }
    conn.execute_batch(&format!(
        "COPY (SELECT 1 AS a, 'x' AS b) TO '{0}/book.xlsx' (FORMAT xlsx, HEADER true); \
         ATTACH '{0}/lite.sqlite' AS lite (TYPE sqlite); \
         CREATE TABLE lite.t AS SELECT 7 AS n;",
        dir.display()
    ))
    .unwrap();
    drop(conn);
    let p = own_files::create(&dir).unwrap();
    let names: Vec<_> = p.sources.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["book_sheet1", "lite_t"]);
    own_files::run_loads(&p, &runner()).unwrap();
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    assert_eq!(query_strings(&db, "SELECT b FROM raw_book_sheet1"), ["x"]);
    assert_eq!(
        query_strings(&db, "SELECT CAST(n AS VARCHAR) FROM raw_lite_t"),
        ["7"]
    );
}

/// Package folders are lower-cased and distinct: `a.csv`, `a.xlsx` and `a_xlsx.csv` are three
/// folders, and `Sales.csv` and `sales.parquet` are two.
#[test]
fn package_folders_never_collide() {
    let dir = scratch().join("input").join("collide");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["a.csv", "a_xlsx.csv", "Sales.csv"] {
        std::fs::write(dir.join(name), "x\n1\n").unwrap();
    }
    let conn = duckdb::Connection::open_in_memory().unwrap();
    conn.execute_batch(&format!(
        "COPY (SELECT 1 AS x) TO '{0}/sales.parquet' (FORMAT parquet);",
        dir.display()
    ))
    .unwrap();
    // The workbook is only needed when the excel extension can be had; the others still collide.
    let workbook = conn
        .execute_batch(&format!(
            "INSTALL excel; LOAD excel; COPY (SELECT 1 AS x) TO '{0}/a.xlsx' (FORMAT xlsx, HEADER true);",
            dir.display()
        ))
        .is_ok();
    drop(conn);
    let mut p = own_files::create(&dir).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    let written = own_files::write_packages(&p).unwrap();
    let mut folders: Vec<String> = written
        .iter()
        .map(|w| {
            w.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    folders.sort();
    let mut expected = vec!["a", "a_xlsx", "sales", "sales_parquet"];
    if workbook {
        expected.push("a_xlsx_csv");
        expected.sort();
    }
    assert_eq!(folders, expected);
}

/// A model over the folder `silver_folder` makes: `events.when` is labelled a US-style date, and
/// `notes` is left out of the silver tables when `exclude_notes` is set.
fn silver_model(exclude_notes: bool) -> brightfield_ossie::Model {
    let notes_meta = format!(
        r#"{{"role":"unclear","excluded":{exclude_notes},"decided_by":"dovetail","source_file":"notes.csv"}}"#
    );
    let yaml = format!(
        r#"version: 0.2.0.dev0
name: silver
datasets:
- name: events
  source: events.csv
  fields:
  - name: id
    expression: {{sql: id}}
  - name: when
    expression: {{sql: when}}
    custom_extensions:
    - vendor_name: MERIDIAN
      data: '{{"finetype":"datetime.date.mdy_slash","decided_by":"dovetail"}}'
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{{"role":"event","excluded":false,"decided_by":"dovetail","source_file":"events.csv"}}'
- name: notes
  source: notes.csv
  fields:
  - name: text
    expression: {{sql: text}}
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{notes_meta}'
custom_extensions:
- vendor_name: MERIDIAN
  data: '{{"generator":"test"}}'
"#
    );
    brightfield_ossie::read(&yaml).unwrap()
}

fn silver_folder(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("events.csv"),
        "id,when\n1,01/02/2024\n2,not a date\n3,03/04/2024\n",
    )
    .unwrap();
    std::fs::write(dir.join("notes.csv"), "text\nhello\n").unwrap();
    dir
}

#[test]
fn silver_runs_and_keeps_failures() {
    let p = own_files::create(&silver_folder("silver_runs")).unwrap();
    own_files::write_silver(&p, &silver_model(false)).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let dates = query_strings(
        &db,
        "SELECT coalesce(CAST(\"when\" AS VARCHAR), 'NULL') FROM events ORDER BY __source_row",
    );
    assert_eq!(dates, ["2024-01-02", "NULL", "2024-03-04"]);
    let failed = query_strings(
        &db,
        "SELECT __source_row || '|' || \"column\" || '|' || \"value\" FROM events__failed",
    );
    assert_eq!(failed, ["2|when|not a date"]);
    assert_eq!(
        query_strings(&db, "SELECT count(*)::VARCHAR FROM notes__failed"),
        ["0"]
    );
}

#[test]
fn silver_steps_are_rewritten_not_accumulated() {
    let p = own_files::create(&silver_folder("silver_rewrite")).unwrap();
    let names = |p: &own_files::OwnProtocol| -> Vec<String> {
        let text = std::fs::read_to_string(p.dir.join("arcform.yaml")).unwrap();
        let manifest: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        manifest["steps"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect()
    };
    own_files::write_silver(&p, &silver_model(false)).unwrap();
    own_files::write_silver(&p, &silver_model(false)).unwrap();
    assert_eq!(
        names(&p),
        [
            "load_events",
            "load_notes",
            "silver_events",
            "failed_events",
            "silver_notes",
            "failed_notes"
        ]
    );
    own_files::write_silver(&p, &silver_model(true)).unwrap();
    assert_eq!(
        names(&p),
        [
            "load_events",
            "load_notes",
            "silver_events",
            "failed_events"
        ]
    );
    assert!(!p.dir.join("models/02_silver_notes.sql").exists());
    assert!(!p.dir.join("models/02_failed_notes.sql").exists());
    assert!(p.dir.join("models/02_silver_events.sql").exists());
}

#[test]
fn a_currency_column_stored_as_a_number_records_no_written() {
    let dir = scratch().join("input").join("written_numeric");
    std::fs::create_dir_all(&dir).unwrap();
    let conn = duckdb::Connection::open_in_memory().unwrap();
    conn.execute_batch(&format!(
        "COPY (SELECT * FROM (VALUES (1, 1234.5::DOUBLE), (2, -12.0::DOUBLE)) t(id, amount)) \
         TO '{}' (FORMAT parquet)",
        dir.join("ledger.parquet").display()
    ))
    .unwrap();
    drop(conn);
    let mut p = own_files::create(&dir).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    let package = p.dir.join("packages/ledger/datapackage.json");
    nominate(&package, "ledger", "amount", Some(CURRENCY), None);
    own_files::write_packages(&p).unwrap();
    let amount = written_of(&package, "ledger", "amount");
    assert_eq!(amount.label.as_deref(), Some(CURRENCY));
    // DuckDB's `-12.0` is not how a source wrote a negative.
    assert_eq!(amount.written, column_record::Written::default());
}

#[test]
fn a_raw_table_that_cannot_be_read_keeps_the_written_recorded() {
    let mut p = own_files::create(&sterling_folder("written_unread")).unwrap();
    own_files::run_loads(&p, &runner()).unwrap();
    own_files::profile(&mut p).unwrap();
    own_files::write_packages(&p).unwrap();
    let package = p.dir.join("packages/sales/datapackage.json");
    nominate(&package, "sales", "amount", Some(CURRENCY), None);
    own_files::write_packages(&p).unwrap();
    assert_eq!(
        written_of(&package, "sales", "amount")
            .written
            .currency_symbol
            .as_deref(),
        Some("£")
    );

    // The raw table is gone, so the aggregate fails; that is no news about the column.
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    duckdb::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE raw_sales")
        .unwrap();
    own_files::write_packages(&p).unwrap();
    let amount = written_of(&package, "sales", "amount");
    assert_eq!(amount.written.currency_symbol.as_deref(), Some("£"));
    assert_eq!(
        amount.written.negatives,
        Some(column_record::Negatives::Parentheses)
    );
}

/// A Protocol of `orders.csv` whose own load is followed by a table, a step that exports it, a
/// step that reads the export, and a step that writes a file and makes a table.
fn exporting(name: &str) -> (own_files::OwnProtocol, PathBuf) {
    let input = csv_folder(name).join("orders.csv");
    let p = own_files::create(&input).unwrap();
    let outside = scratch().join(format!("{name}-outside.csv"));
    let _ = std::fs::remove_file(&outside);
    let manifest = p.dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    for (step, sql) in [
        (
            "big",
            "CREATE OR REPLACE TABLE big AS FROM raw_orders WHERE total > 10;\n".to_string(),
        ),
        ("export", "COPY big TO 'big.csv' (HEADER);\n".to_string()),
        (
            "back",
            "CREATE OR REPLACE TABLE back AS FROM read_csv('big.csv');\n".to_string(),
        ),
        (
            "both",
            format!(
                "CREATE OR REPLACE TABLE counted AS SELECT count(*)::VARCHAR AS n FROM big;\n\
                 COPY counted TO '{}';\n",
                outside.display()
            ),
        ),
    ] {
        std::fs::write(p.dir.join(format!("models/{step}.sql")), sql).unwrap();
        text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
    }
    std::fs::write(manifest, text).unwrap();
    (p, outside)
}

#[test]
fn a_preview_keeps_its_turn_until_the_steps_it_left_out_are_forgotten() {
    use brightfield_shell::run_lock;
    let (p, _outside) = exporting("exporting-in-turn");
    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    // A preview marks the record of a step it left out, so that the next run does not skip it.
    let recorded = "SELECT step_name FROM _arcform_state WHERE step_name = 'export' \
                    AND sql_hash <> 'left out of a preview'";
    assert_eq!(query_strings(&db, recorded), ["export"]);

    // The source changes, so the next open's preview runs its steps again.
    std::fs::write(
        csv_folder("exporting-in-turn").join("orders.csv"),
        "id,customer_id,total\n10,1,19.5\n11,2,20.0\n",
    )
    .unwrap();
    // Another run waits for the preview's turn to end, and copies the database as it finds it:
    // opening it here could meet the open's own reads.
    let copy = scratch().join("exporting-in-turn.duckdb");
    let (dir, from, to) = (p.dir.clone(), db, copy.clone());
    let waiting = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while run_lock::try_take(&dir).is_some() {
            assert!(std::time::Instant::now() < deadline, "no preview ran");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let _turn = run_lock::wait(&dir);
        std::fs::copy(from, to).unwrap();
    });
    let _opened = own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    waiting.join().unwrap();

    assert_eq!(
        query_strings(&copy, "SELECT n FROM counted"),
        ["2"],
        "the turn ended before the preview ran"
    );
    assert!(
        query_strings(&copy, recorded).is_empty(),
        "the next run would skip the export as current"
    );
}

/// A step new to the Protocol that adds an exported file's rows to a table is run once, by Run: a
/// preview that ran it would have Run add them again, since arc judges it by the file in one and
/// not in the other. A new step that makes a table of its own from the file is previewed.
#[test]
fn a_new_step_that_adds_an_exports_rows_to_a_table_waits_for_run() {
    let p = own_files::create(&csv_folder("exporting-then-more").join("orders.csv")).unwrap();
    let manifest = p.dir.join("arcform.yaml");
    let add = |steps: &[(&str, &str)], op: &str| {
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        for (step, sql) in steps {
            std::fs::write(p.dir.join(format!("models/{step}.sql")), sql).unwrap();
            text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
        }
        text.push_str(op);
        std::fs::write(&manifest, text).unwrap();
    };
    let run = || {
        let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
        assert!(run.succeeded, "{}", run.log);
    };
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let rows = |table: &str| query_strings(&db, &format!("SELECT count(*)::VARCHAR FROM {table}"));

    add(
        &[(
            "total",
            "CREATE OR REPLACE TABLE total AS SELECT id FROM raw_orders;\n",
        )],
        "  - name: export\n    op: parquet_export@1\n    with:\n      input: raw_orders\n      \
         dest: out/orders.parquet\n",
    );
    run();
    add(
        &[
            (
                "more",
                "INSERT INTO total SELECT id FROM read_parquet('out/orders.parquet');\n",
            ),
            (
                "own",
                "CREATE OR REPLACE TABLE own AS FROM read_parquet('out/orders.parquet');\n",
            ),
            ("further", "INSERT INTO total SELECT id FROM own;\n"),
        ],
        "",
    );
    // Twice, since the second finds `own` has run.
    for _ in 0..2 {
        own_files::reopen_one_source(&p.dir, &runner()).unwrap();
        assert_eq!(
            rows("total"),
            ["2"],
            "the preview left the new steps to Run"
        );
        assert_eq!(
            rows("own"),
            ["2"],
            "the preview ran the step with its own table"
        );
    }
    run();
    assert_eq!(rows("total"), ["6"], "Run added each step's rows once");
}

/// A new step that adds rows is left to Run wherever Run would repeat it: after a step that has run
/// and reads an exported file, after a table another new step adds the file's rows to, and where it
/// makes its table only if there is none.
#[test]
fn a_new_step_that_follows_from_an_export_adds_its_rows_once() {
    let p = own_files::create(&csv_folder("exporting-then-after").join("orders.csv")).unwrap();
    let manifest = p.dir.join("arcform.yaml");
    let add = |steps: &[(&str, &str)], op: &str| {
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        for (step, sql) in steps {
            std::fs::write(p.dir.join(format!("models/{step}.sql")), sql).unwrap();
            text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
        }
        text.push_str(op);
        std::fs::write(&manifest, text).unwrap();
    };
    let run = || {
        let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
        assert!(run.succeeded, "{}", run.log);
    };
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let rows = |table: &str| query_strings(&db, &format!("SELECT count(*)::VARCHAR FROM {table}"));

    add(
        &[
            (
                "total",
                "CREATE OR REPLACE TABLE total AS SELECT id FROM raw_orders;\n",
            ),
            (
                "sums",
                "CREATE OR REPLACE TABLE sums AS SELECT id FROM raw_orders;\n",
            ),
            (
                "log",
                "CREATE OR REPLACE TABLE log AS SELECT id FROM raw_orders;\n",
            ),
        ],
        "  - name: export\n    op: parquet_export@1\n    with:\n      input: raw_orders\n      \
         dest: out/orders.parquet\n",
    );
    add(
        &[(
            "back",
            "CREATE OR REPLACE TABLE back AS FROM read_parquet('out/orders.parquet');\n",
        )],
        "",
    );
    run();
    add(
        &[
            ("after", "INSERT INTO total SELECT id FROM back;\n"),
            (
                "more",
                "INSERT INTO sums SELECT id FROM read_parquet('out/orders.parquet');\n",
            ),
            ("keep", "INSERT INTO log SELECT id FROM sums;\n"),
            (
                "mine",
                "CREATE TABLE IF NOT EXISTS mine (id INTEGER);\n\
                 INSERT INTO mine SELECT id FROM read_parquet('out/orders.parquet');\n",
            ),
            (
                "copied",
                "CREATE OR REPLACE TABLE copied AS SELECT id FROM back;\n",
            ),
        ],
        "",
    );
    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    assert_eq!(rows("copied"), ["2"], "its own table is previewed");
    let all = || [rows("total"), rows("sums"), rows("log")].concat();
    assert_eq!(
        all(),
        ["2", "2", "2"],
        "the preview left the new steps to Run"
    );
    run();
    assert_eq!(all(), ["4", "4", "6"], "Run added each step's rows once");
    assert_eq!(rows("mine"), ["2"], "and to a table made only if missing");
}

#[test]
fn a_preview_waits_its_turn_to_read_what_has_run() {
    let (p, _outside) = exporting("exporting-waits");
    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);

    // A run in another process holds the database, so it cannot be read until its turn ends.
    let turn = brightfield_shell::run_lock::try_take(&p.dir).expect("no run is under way");
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    let aside = db.with_extension("aside");
    std::fs::rename(&db, &aside).unwrap();
    std::fs::write(&db, "not a database".repeat(1000)).unwrap();
    let dir = p.dir.clone();
    let preview =
        std::thread::spawn(move || brightfield_shell::preview_writes::run(&dir, &runner()));
    std::thread::sleep(std::time::Duration::from_secs(1));
    std::fs::rename(&aside, &db).unwrap();
    drop(turn);

    let preview = preview.join().unwrap();
    assert!(preview.succeeded, "{}", preview.log);
}

#[test]
fn opening_an_own_files_protocol_writes_no_export() {
    let (p, outside) = exporting("exporting");
    let before = std::fs::read(p.dir.join("arcform.yaml")).unwrap();
    let opened = own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    assert!(matches!(
        opened.protocol.profiles[0].outcome,
        ProfileOutcome::Profiled { row_count: 2, .. }
    ));

    assert!(!p.dir.join("big.csv").exists(), "the open exported");
    assert!(!outside.exists(), "the open wrote outside the folder");
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["1"]);
    assert_eq!(std::fs::read(p.dir.join("arcform.yaml")).unwrap(), before);

    // The window takes the preview's record on, with the steps left out as not run.
    let mut inputs = brightfield_shell::protocol::load_protocol_through_arc(
        &p.dir,
        brightfield_shell::run::reading_duckdb().as_deref(),
    )
    .unwrap();
    let name = inputs.protocol.clone();
    inputs.adopt_newest_run(&p.dir, &name);
    assert!(inputs.run.is_some(), "the preview's record is taken on");
    assert!(inputs.run_is_preview);
    let ran: Vec<(&str, &str)> = inputs
        .sheet_rows
        .iter()
        .map(|row| (row.name.as_str(), row.status))
        .collect();
    assert_eq!(
        ran,
        [
            ("load_orders", "ok"),
            ("big", "ok"),
            ("export", "not run"),
            ("back", "not run"),
            ("both", "ok"),
        ]
    );

    // The step that ran without its writing is not one the analyst has edited, until they do.
    let read = || {
        let sql = |step: &str| {
            let text = std::fs::read_to_string(p.dir.join(format!("models/{step}.sql"))).unwrap();
            (step.to_string(), text)
        };
        std::collections::BTreeMap::from(["big", "both"].map(sql))
    };
    inputs.mark_stale_edits(&read());
    assert!(inputs.edits.is_empty(), "{:?}", inputs.edits);
    let both = p.dir.join("models/both.sql");
    let kept = std::fs::read_to_string(&both).unwrap();
    std::fs::write(&both, kept.replace("count(*)", "count(id)")).unwrap();
    inputs.mark_stale_edits(&read());
    assert!(!inputs.edits.is_empty(), "an edit to the table's SQL shows");
    std::fs::write(&both, kept).unwrap();

    // The analyst's Run writes both files: no preview recorded a write as done.
    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);
    assert!(p.dir.join("big.csv").exists());
    assert!(outside.exists());
    assert_eq!(
        query_strings(&db, "SELECT total::VARCHAR FROM back"),
        ["20.0"]
    );

    let exported = std::fs::read(p.dir.join("big.csv")).unwrap();

    // And a later open leaves what the Run wrote alone, though the source changed.
    std::fs::write(p.dir.join("big.csv"), "total\n99.0\n").unwrap();
    std::fs::remove_file(&outside).unwrap();
    std::fs::write(
        csv_folder("exporting").join("orders.csv"),
        "id,customer_id,total\n10,1,19.5\n11,2,20.0\n",
    )
    .unwrap();
    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    assert_eq!(
        std::fs::read_to_string(p.dir.join("big.csv")).unwrap(),
        "total\n99.0\n"
    );
    assert!(!outside.exists());
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["2"]);

    // The next Run writes the table that open made afresh, though the export's SQL and the file
    // the last Run wrote are as they were.
    std::fs::write(p.dir.join("big.csv"), exported).unwrap();
    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);
    let big = std::fs::read_to_string(p.dir.join("big.csv")).unwrap();
    assert!(big.contains("19.5") && big.contains("20.0"), "{big}");
    assert_eq!(
        query_strings(&db, "SELECT total::VARCHAR FROM back ORDER BY total"),
        ["19.5", "20.0"]
    );
}

#[test]
fn opening_an_own_files_protocol_runs_no_operator_that_exports_or_publishes() {
    let p = own_files::create(&csv_folder("exporting-op").join("orders.csv")).unwrap();
    let manifest = p.dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    text.push_str(
        "  - name: export\n    op: parquet_export@1\n    with:\n      input: raw_orders\n      \
         dest: out/orders.parquet\n  - name: back\n    sql: models/back.sql\n  \
         - name: counted\n    sql: models/counted.sql\n",
    );
    std::fs::write(&manifest, text).unwrap();
    for (step, sql) in [
        ("back", "back AS FROM read_parquet('out/orders.parquet')"),
        (
            "counted",
            "counted AS SELECT count(*)::VARCHAR AS n FROM raw_orders",
        ),
    ] {
        std::fs::write(
            p.dir.join(format!("models/{step}.sql")),
            format!("CREATE OR REPLACE TABLE {sql};\n"),
        )
        .unwrap();
    }
    let exported = p.dir.join("out/orders.parquet");
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();

    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    assert!(!exported.exists(), "the open exported");
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["2"]);

    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);
    assert!(exported.exists(), "Run exports");
    let back = "SELECT count(*)::VARCHAR FROM back";
    assert_eq!(query_strings(&db, back), ["2"]);

    // Opened again with nothing changed, no step runs again, the reader of the export included.
    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    let newest = brightfield_shell::run::record_paths_newest_first(&p.dir).remove(0);
    let view = brightfield_protocol::load_contract(&newest).unwrap();
    for (name, step) in &view.steps {
        assert_eq!(
            step.state,
            brightfield_protocol::contract::StepState::Skipped,
            "{name} ran again"
        );
    }
    assert_eq!(query_strings(&db, back), ["2"]);

    // A later open leaves the file alone though its table changed, and the next Run writes it.
    let before = std::fs::read(&exported).unwrap();
    std::fs::write(
        csv_folder("exporting-op").join("orders.csv"),
        "id,customer_id,total\n10,1,19.5\n",
    )
    .unwrap();
    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["1"]);
    assert_eq!(std::fs::read(&exported).unwrap(), before);
    // Nor does the reader run over the old file, at that open or the one after it.
    own_files::reopen_one_source(&p.dir, &runner()).unwrap();
    for record in brightfield_shell::run::record_paths_newest_first(&p.dir)
        .iter()
        .take(2)
    {
        let view = brightfield_protocol::load_contract(record).unwrap();
        assert!(view.steps.contains_key("counted"));
        assert!(!view.steps.contains_key("back"), "the reader ran");
    }
    let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
    assert!(run.succeeded, "{}", run.log);
    assert_eq!(query_strings(&db, back), ["1"]);
}

#[test]
fn tables_built_from_an_export_stand_together_until_the_next_run() {
    const READ: &str = "SELECT id FROM read_parquet('out/orders.parquet')";
    const RAW: &str = "SELECT id FROM raw_orders";
    // Each builds `total` from the exported rows and the source's, by two steps.
    let shapes = [
        (
            "added-to",
            vec![],
            vec![
                ("total", format!("CREATE OR REPLACE TABLE total AS {READ}")),
                ("more", format!("INSERT INTO total {RAW}")),
            ],
        ),
        (
            "adds-to",
            vec![("total", format!("CREATE OR REPLACE TABLE total AS {RAW}"))],
            vec![("more", format!("INSERT INTO total {READ}"))],
        ),
        (
            "one-step-on",
            vec![],
            vec![
                ("back", format!("CREATE OR REPLACE TABLE back AS {READ}")),
                (
                    "total",
                    "CREATE OR REPLACE TABLE total AS FROM back".to_string(),
                ),
                ("more", format!("INSERT INTO total {RAW}")),
            ],
        ),
    ];
    for (shape, before, after) in shapes {
        let input = format!("exporting-{shape}");
        let p = own_files::create(&csv_folder(&input).join("orders.csv")).unwrap();
        let manifest = p.dir.join("arcform.yaml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        let add = |steps: &[(&str, String)]| {
            let mut entries = String::new();
            for (step, sql) in steps {
                std::fs::write(
                    p.dir.join(format!("models/{step}.sql")),
                    format!("{sql};\n"),
                )
                .unwrap();
                entries.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
            }
            entries
        };
        text.push_str(&add(&before));
        text.push_str(
            "  - name: export\n    op: parquet_export@1\n    with:\n      input: raw_orders\n      \
             dest: out/orders.parquet\n",
        );
        text.push_str(&add(&after));
        text.push_str(&add(&[(
            "apart",
            "CREATE OR REPLACE TABLE apart AS SELECT 1 AS n".to_string(),
        )]));
        std::fs::write(&manifest, text).unwrap();
        let db = arc::spec::protocol_db_path(&p.dir).unwrap();
        let total = || query_strings(&db, "SELECT count(*)::VARCHAR FROM total");
        let run = || {
            let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
            assert!(run.succeeded, "{shape}: {}", run.log);
        };

        run();
        assert_eq!(total(), ["4"], "{shape}");
        own_files::reopen_one_source(&p.dir, &runner()).unwrap();
        assert_eq!(total(), ["4"], "{shape}, opened with nothing changed");
        run();
        assert_eq!(total(), ["4"], "{shape}, run again with nothing changed");

        std::fs::write(
            csv_folder(&input).join("orders.csv"),
            "id,customer_id,total\n10,1,19.5\n",
        )
        .unwrap();
        for open in ["first", "second"] {
            own_files::reopen_one_source(&p.dir, &runner()).unwrap();
            assert_eq!(total(), ["4"], "{shape}, after the {open} open");
            let raw = query_strings(&db, "SELECT count(*)::VARCHAR FROM raw_orders");
            assert_eq!(raw, ["1"], "{shape}: the source is read again");
        }
        run();
        assert_eq!(total(), ["2"], "{shape}, after the next Run");

        // With the file gone, what reads it waits, and a preview that runs another step must not
        // leave the reader to be run again without the step that makes its table.
        std::fs::remove_file(p.dir.join("out/orders.parquet")).unwrap();
        std::fs::write(
            p.dir.join("models/apart.sql"),
            "CREATE OR REPLACE TABLE apart AS SELECT 2 AS n;\n",
        )
        .unwrap();
        own_files::reopen_one_source(&p.dir, &runner()).unwrap();
        let apart = query_strings(&db, "SELECT n::VARCHAR FROM apart");
        assert_eq!(apart, ["2"], "{shape}: the preview ran the changed step");
        assert_eq!(total(), ["2"], "{shape}, opened with the file gone");
        run();
        assert_eq!(total(), ["2"], "{shape}, run with the file gone");
    }
}

/// The Protocol of `name`'s `orders.csv` with the SQL steps `steps` after its load.
fn with_steps(name: &str, steps: &[(&str, &str)]) -> own_files::OwnProtocol {
    let p = own_files::create(&csv_folder(name).join("orders.csv")).unwrap();
    let manifest = p.dir.join("arcform.yaml");
    let mut text = std::fs::read_to_string(&manifest).unwrap();
    for (step, sql) in steps {
        std::fs::write(p.dir.join(format!("models/{step}.sql")), sql).unwrap();
        text.push_str(&format!("  - name: {step}\n    sql: models/{step}.sql\n"));
    }
    std::fs::write(manifest, text).unwrap();
    p
}

#[test]
fn a_step_that_cannot_be_repeated_runs_once_across_opens_and_runs() {
    let shapes: [(&str, &[(&str, &str)]); 5] = [
        (
            "plain-create",
            &[(
                "both",
                "CREATE TABLE kept AS FROM raw_orders;\nCOPY kept TO 'kept.csv';\n",
            )],
        ),
        (
            "insert",
            &[
                ("log", "CREATE TABLE IF NOT EXISTS kept (id BIGINT);\n"),
                (
                    "both",
                    "INSERT INTO kept SELECT id FROM raw_orders;\nCOPY kept TO 'kept.csv';\n",
                ),
            ],
        ),
        (
            "merge-through-a-table",
            &[(
                "both",
                "CREATE TABLE IF NOT EXISTS kept (id BIGINT);\n\
                 CREATE TEMP TABLE merged AS SELECT id FROM kept UNION ALL \
                 SELECT id FROM raw_orders;\n\
                 CREATE OR REPLACE TABLE kept AS FROM merged;\nCOPY kept TO 'kept.csv';\n",
            )],
        ),
        (
            "insert-by-a-reader",
            &[
                ("log", "CREATE TABLE IF NOT EXISTS kept (id BIGINT);\n"),
                (
                    "both",
                    "CREATE OR REPLACE TABLE big AS FROM raw_orders;\nCOPY big TO 'kept.csv';\n",
                ),
                ("more", "INSERT INTO kept SELECT id FROM big;\n"),
            ],
        ),
        (
            "insert-by-a-reader-of-an-insert",
            &[
                ("log", "CREATE TABLE IF NOT EXISTS first (id BIGINT);\n"),
                (
                    "both",
                    "INSERT INTO first SELECT id FROM raw_orders;\nCOPY first TO 'kept.csv';\n",
                ),
                ("more", "CREATE TABLE kept AS FROM first;\n"),
            ],
        ),
    ];
    for (shape, steps) in shapes {
        let p = with_steps(&format!("once-{shape}"), steps);
        let manifest = p.dir.join("arcform.yaml");
        let mut text = std::fs::read_to_string(&manifest).unwrap();
        let apart = p.dir.join("models/apart.sql");
        std::fs::write(&apart, "CREATE OR REPLACE TABLE apart AS SELECT 1 AS n;\n").unwrap();
        text.push_str("  - name: apart\n    sql: models/apart.sql\n");
        std::fs::write(&manifest, text).unwrap();
        let db = arc::spec::protocol_db_path(&p.dir).unwrap();
        let kept = || query_strings(&db, "SELECT count(*)::VARCHAR FROM kept");
        let open = |when: &str| {
            let opened = own_files::reopen_one_source(&p.dir, &runner());
            assert!(opened.is_ok(), "{shape}, {when}: {:?}", opened.err());
        };
        let run = |when: &str| {
            let run = brightfield_shell::run::Run::begin(&runner(), &p.dir, || {}).wait();
            assert!(run.succeeded, "{shape}, {when}: {}", run.log);
        };

        open("first open");
        assert!(!p.dir.join("kept.csv").exists(), "{shape}: the open wrote");
        run("first Run");
        assert!(p.dir.join("kept.csv").exists(), "{shape}: the Run wrote");
        assert_eq!(kept(), ["2"], "{shape}, after the first Run");
        open("reopened");
        assert_eq!(kept(), ["2"], "{shape}, reopened");
        run("second Run");
        assert_eq!(kept(), ["2"], "{shape}, after the second Run");

        // A preview that runs a step apart from these leaves the next Run nothing to repeat.
        std::fs::write(&apart, "CREATE OR REPLACE TABLE apart AS SELECT 2 AS n;\n").unwrap();
        open("opened with another step changed");
        assert_eq!(query_strings(&db, "SELECT n::VARCHAR FROM apart"), ["2"]);
        run("Run with another step changed");
        assert_eq!(kept(), ["2"], "{shape}, with another step changed");

        // Nor does one arc refuses before its first step, here for want of a parameter's value.
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("params:\n  region: {{}}\n{text}")).unwrap();
        let refused = own_files::run_preview(&p.dir, &runner());
        assert!(refused.is_err(), "{shape}: the preview ran without a value");
        brightfield_shell::run_params::give(&p.dir, "region", "north");
        run("Run after a refused preview");
        assert_eq!(kept(), ["2"], "{shape}, after a refused preview");
    }
}

#[test]
fn declared_outputs_and_a_report_do_not_stop_a_preview_without_its_export() {
    let (p, _) = exporting("exporting-outputs");
    let manifest = p.dir.join("arcform.yaml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(p.dir.join("report.md"), "# Orders\n").unwrap();
    std::fs::write(
        &manifest,
        format!("outputs:\n  - big.csv\nreport: report.md\n{text}"),
    )
    .unwrap();
    own_files::run_preview(&p.dir, &runner()).unwrap();
    let db = arc::spec::protocol_db_path(&p.dir).unwrap();
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["1"]);
    assert!(!p.dir.join("big.csv").exists());
}

#[test]
fn a_preview_that_cannot_leave_the_writing_out_does_not_run() {
    let (p, outside) = exporting("exporting-held");
    std::fs::write(
        p.dir.join("models/big.sql"),
        "CREATE OR REPLACE TABLE big AS FROM read_csv('../elsewhere.csv');\n",
    )
    .unwrap();
    assert_eq!(
        own_files::run_preview(&p.dir, &runner()),
        Err(brightfield_shell::preview_writes::NOT_PREVIEWED.to_string())
    );
    assert_eq!(
        own_files::run_preview_for_open(&p.dir, &runner()),
        Ok(None),
        "the open goes on over the tables the last run made"
    );
    assert!(!p.dir.join("big.csv").exists());
    assert!(!outside.exists());
}

#[test]
fn a_sample_writes_no_file_outside_its_copy() {
    let (p, outside) = exporting("exporting-sample");
    let into = tempfile::tempdir().unwrap();
    let copy = brightfield_shell::node_preview::sample_run(
        &p.dir,
        &runner(),
        into.path(),
        &brightfield_shell::node_preview::Upstream::default(),
    )
    .unwrap();
    let db = arc::spec::protocol_db_path(&copy).unwrap();
    assert_eq!(query_strings(&db, "SELECT n FROM counted"), ["1"]);
    assert!(!outside.exists(), "the sample wrote outside its copy");
    // The export into the folder is written in the copy, for the table that reads it.
    assert_eq!(
        query_strings(&db, "SELECT total::VARCHAR FROM back"),
        ["20.0"]
    );
    assert!(!p.dir.join("big.csv").exists());
}
