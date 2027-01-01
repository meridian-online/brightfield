//! The silver cast: each column through FineType's transformation contract for its label, folded
//! references joined in, and the values that did not cast kept in a companion table.

use brightfield_ossie::{read, Model};
use brightfield_protocol::silver::{
    cast_projection, cast_rows_sql, failed_sql, retype_fit_sql, retype_preview_sql, silver_sql,
    FinetypeTransforms,
};
use duckdb::Connection;

const RETAIL: &str =
    include_str!("../../brightfield-ossie/fixtures/retail_extract/model.ossie.yaml");

fn transforms() -> FinetypeTransforms {
    FinetypeTransforms::vendored()
}

fn retail() -> Model {
    read(RETAIL).expect("the fixture reads")
}

#[test]
fn varchar_passes_through() {
    // `representation.text.word` is a VARCHAR label: no cast, whatever its transform says.
    let t = transforms();
    let label = "representation.text.word";
    assert_eq!(t.duckdb_type(label), Some("VARCHAR"));
    assert_eq!(cast_projection("w", Some(label), &t), "\"w\"");
}

#[test]
fn a_native_column_keeps_its_type() {
    // FineType's labels for columns DuckDB already holds as a list, a struct and the like carry
    // the column itself as their transform.
    let t = transforms();
    for label in [
        "container.array.list",
        "container.key_value.map",
        "container.object.struct",
        "container.object.union",
        "container.object.variant",
        "geography.format.geometry",
    ] {
        assert_eq!(cast_projection("c", Some(label), &t), "\"c\"", "{label}");
    }

    let mut model = retail();
    let products = model
        .datasets
        .iter_mut()
        .find(|d| d.name == "products")
        .unwrap();
    products.fields[3].meta.finetype = Some("container.array.list".into());
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_products AS SELECT 'f' AS __source_file, NULL::VARCHAR AS __source_part, \
         1::BIGINT AS __source_row, 'A' AS sku, 'a' AS name, 10 AS category_id, [1, 2] AS unit_price;",
    )
    .unwrap();
    let ty: String = conn
        .query_row(
            &format!(
                "SELECT typeof(unit_price) FROM ({})",
                cast_rows_sql(
                    model
                        .datasets
                        .iter()
                        .find(|d| d.name == "products")
                        .unwrap(),
                    &t
                )
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ty, "INTEGER[]");
}

#[test]
fn transform_is_try_wrapped() {
    let sql = cast_projection("d", Some("datetime.date.mdy_slash"), &transforms());
    assert_eq!(sql, "TRY(strptime(\"d\", '%m/%d/%Y')::DATE) AS \"d\"");
}

#[test]
fn no_transform_uses_try_cast() {
    let t = FinetypeTransforms::from_json(
        r#"{"tag":"v0","source":"","labels":{"x.y.z":{"duckdb_type":"BIGINT","transform":null}}}"#,
    )
    .unwrap();
    assert_eq!(
        cast_projection("n", Some("x.y.z"), &t),
        "TRY_CAST(\"n\" AS BIGINT) AS \"n\""
    );
}

#[test]
fn unlabelled_passes_through() {
    let t = transforms();
    assert_eq!(cast_projection("c", None, &t), "\"c\"");
    assert_eq!(cast_projection("c", Some("no.such.label"), &t), "\"c\"");
}

#[test]
fn awkward_names_are_quoted() {
    let t = transforms();
    let label = Some("datetime.date.iso");
    let sql = [
        cast_projection("Order ID", label, &t),
        cast_projection("select", label, &t),
        cast_projection("a\"b", label, &t),
    ];
    assert!(sql[0].contains("\"Order ID\""), "{}", sql[0]);
    assert!(sql[1].contains("\"select\""), "{}", sql[1]);
    assert!(sql[2].contains("\"a\"\"b\""), "{}", sql[2]);
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE r (\"Order ID\" VARCHAR, \"select\" VARCHAR, \"a\"\"b\" VARCHAR); \
         INSERT INTO r VALUES ('2024-01-02', '2024-02-03', 'nope')",
    )
    .unwrap();
    let query = format!(
        "SELECT CAST(\"Order ID\" AS VARCHAR), CAST(\"select\" AS VARCHAR), CAST(\"a\"\"b\" AS VARCHAR) \
         FROM (SELECT {} FROM r)",
        sql.join(", ")
    );
    let mut stmt = conn.prepare(&query).unwrap();
    let got: (String, String, Option<String>) = stmt
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    assert_eq!(got, ("2024-01-02".into(), "2024-02-03".into(), None));
}

#[test]
fn fold_left_joins_into_struct_column() {
    // Without `fold_column`, the struct column falls back to the folded dataset's name.
    let sql = silver_sql(&retail(), "products", &transforms());
    assert!(
        sql.starts_with("CREATE OR REPLACE TABLE \"products\" AS"),
        "{sql}"
    );
    assert!(sql.contains("LEFT JOIN"), "{sql}");
    assert!(sql.contains("struct_pack("), "{sql}");
    assert!(sql.contains("AS \"categories\""), "{sql}");
    // The join key is not repeated inside the struct.
    assert!(!sql.contains("\"category_id\" :="), "{sql}");

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_products AS SELECT * FROM (VALUES \
           ('f', NULL::VARCHAR, 1::BIGINT, 'BEV-001', 'Cold brew', 10, '$4.50'), \
           ('f', NULL::VARCHAR, 2::BIGINT, 'UNK-001', 'Mystery', 99, '$1.00')) \
           t(__source_file, __source_part, __source_row, sku, name, category_id, unit_price); \
         CREATE TABLE raw_categories AS SELECT 'f' AS __source_file, NULL::VARCHAR AS __source_part, \
           1::BIGINT AS __source_row, 10 AS category_id, 'Beverages' AS name;",
    )
    .unwrap();
    conn.execute_batch(&sql).unwrap();
    let rows: Vec<(String, Option<String>, bool)> = conn
        .prepare(
            "SELECT name, \"categories\".\"name\", \"categories\" IS NULL \
             FROM products ORDER BY __source_row",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        rows,
        [
            ("Cold brew".into(), Some("Beverages".into()), false),
            // Unmatched LEFT JOIN rows yield a NULL struct rather than a struct of NULLs.
            ("Mystery".into(), None, true),
        ]
    );
}

#[test]
fn fold_uses_dovetail_fold_column_name() {
    let mut model = retail();
    let categories = model
        .datasets
        .iter_mut()
        .find(|d| d.name == "categories")
        .unwrap();
    categories.meta.fold_column = Some("category".into());
    let sql = silver_sql(&model, "products", &transforms());
    assert!(sql.contains("END AS \"category\""), "{sql}");

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_products AS SELECT 'f' AS __source_file, NULL::VARCHAR AS __source_part, \
           1::BIGINT AS __source_row, 'BEV-001' AS sku, 'Cold brew' AS name, 10 AS category_id, '$4.50' AS unit_price; \
         CREATE TABLE raw_categories AS SELECT 'f' AS __source_file, NULL::VARCHAR AS __source_part, \
           1::BIGINT AS __source_row, 10 AS category_id, 'Beverages' AS name;",
    )
    .unwrap();
    conn.execute_batch(&sql).unwrap();
    let (ty, cat): (String, String) = conn
        .query_row(
            "SELECT typeof(\"category\"), \"category\".\"name\" FROM products",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(ty, "STRUCT(\"name\" VARCHAR)");
    assert_eq!(cat, "Beverages");
}

#[test]
fn folded_and_excluded_datasets_have_no_silver() {
    let mut model = retail();
    assert_eq!(silver_sql(&model, "categories", &transforms()), "");
    let customers = model
        .datasets
        .iter_mut()
        .find(|d| d.name == "customers")
        .unwrap();
    customers.meta.excluded = true;
    assert_eq!(silver_sql(&model, "customers", &transforms()), "");
    assert_eq!(failed_sql(&model, "customers", &transforms()), "");
}

#[test]
fn failed_table_shape() {
    let mut model = retail();
    let products = model
        .datasets
        .iter_mut()
        .find(|d| d.name == "products")
        .unwrap();
    products.fields[3].meta.finetype = Some("datetime.date.mdy_slash".into());
    let sql = failed_sql(&model, "products", &transforms());
    assert!(
        sql.starts_with("CREATE OR REPLACE TABLE \"products__failed\" AS"),
        "{sql}"
    );

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_products AS SELECT * FROM (VALUES \
           ('f', NULL::VARCHAR, 1::BIGINT, 'A', 'a', 10, '01/02/2024'), \
           ('f', NULL::VARCHAR, 2::BIGINT, 'B', 'b', 10, 'yesterday'), \
           ('f', NULL::VARCHAR, 3::BIGINT, 'C', 'c', 10, NULL)) \
         t(__source_file, __source_part, __source_row, sku, name, category_id, unit_price);",
    )
    .unwrap();
    conn.execute_batch(&sql).unwrap();
    let cols: Vec<String> = conn
        .prepare("SELECT column_name FROM information_schema.columns WHERE table_name = 'products__failed' ORDER BY ordinal_position")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        cols,
        [
            "__source_file",
            "__source_part",
            "__source_row",
            "column",
            "value"
        ]
    );
    let rows: Vec<(i64, String, String)> = conn
        .prepare("SELECT __source_row, \"column\", \"value\" FROM products__failed")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows, [(2, "unit_price".into(), "yesterday".into())]);
}

#[test]
fn vendored_tag_is_the_pin() {
    let pin = include_str!("../../../packaging/finetype-pin.env");
    let tag = pin
        .lines()
        .find_map(|l| l.strip_prefix("FINETYPE_TAG="))
        .unwrap();
    assert_eq!(transforms().tag(), tag);
}

/// A tiny model: `items` (columns `Order ID`, `select`, `a"b`, each labelled a date) with the
/// dataset `look ups` folded into it on `select`.
fn awkward_model() -> Model {
    read(
        r#"version: 0.2.0.dev0
name: awkward
datasets:
- name: items
  source: items.csv
  fields:
  - name: Order ID
    expression: {sql: x}
    custom_extensions:
    - {vendor_name: MERIDIAN, data: '{"finetype":"datetime.date.iso","decided_by":"dovetail"}'}
  - name: select
    expression: {sql: x}
  - name: a"b
    expression: {sql: x}
    custom_extensions:
    - {vendor_name: MERIDIAN, data: '{"finetype":"datetime.date.iso","decided_by":"dovetail"}'}
  - name: look ups
    expression: {sql: x}
  custom_extensions:
  - {vendor_name: MERIDIAN, data: '{"role":"event","decided_by":"dovetail","source_file":"i"}'}
- name: look ups
  source: l.csv
  fields:
  - name: select
    expression: {sql: x}
  - name: note
    expression: {sql: x}
  - name: seen
    expression: {sql: x}
    custom_extensions:
    - {vendor_name: MERIDIAN, data: '{"finetype":"datetime.date.iso","decided_by":"dovetail"}'}
  custom_extensions:
  - {vendor_name: MERIDIAN, data: '{"role":"reference","folded_into":"items","decided_by":"dovetail","source_file":"l"}'}
relationships:
- name: items_look_ups
  from: items
  to: look ups
  from_columns: [select]
  to_columns: [select]
  custom_extensions:
  - vendor_name: MERIDIAN
    data: '{"grade":"likely","evidence":{"value_overlap":1.0,"orphans":0,"child_rows":1,"child_type":"VARCHAR","parent_type":"VARCHAR","types_agree":true,"name_similarity":1.0},"cardinality":"N:1","verified":"full","decided_by":"dovetail"}'
custom_extensions:
- {vendor_name: MERIDIAN, data: '{"generator":"test"}'}
"#,
    )
    .expect("the model reads")
}

fn awkward_db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_items AS SELECT * FROM (VALUES \
           ('i', NULL::VARCHAR, 1::BIGINT, '2024-01-02', 'k1', 'nope', 'mine'), \
           ('i', NULL::VARCHAR, 2::BIGINT, '2024-01-03', 'k2', '2024-05-06', 'mine'), \
           ('i', NULL::VARCHAR, 3::BIGINT, '2024-01-04', 'k9', NULL, 'mine')) \
           t(__source_file, __source_part, __source_row, \"Order ID\", \"select\", \"a\"\"b\", \"look ups\"); \
         CREATE TABLE \"raw_look ups\" AS SELECT * FROM (VALUES \
           ('l', NULL::VARCHAR, 1::BIGINT, 'k1', 'first', '2024-02-02'), \
           ('l', NULL::VARCHAR, 2::BIGINT, 'k1', 'duplicate', 'garbled'), \
           ('l', NULL::VARCHAR, 3::BIGINT, 'k2', 'other', NULL)) \
           t(__source_file, __source_part, __source_row, \"select\", note, seen);",
    )
    .unwrap();
    conn
}

#[test]
fn awkward_names_run_through_silver_and_failed() {
    let (model, t) = (awkward_model(), transforms());
    let conn = awkward_db();
    conn.execute_batch(&silver_sql(&model, "items", &t))
        .unwrap();
    conn.execute_batch(&failed_sql(&model, "items", &t))
        .unwrap();
    // A folded struct name that repeats a column of the host takes a suffix.
    let cols: Vec<String> = conn
        .prepare("SELECT column_name FROM information_schema.columns WHERE table_name = 'items' ORDER BY ordinal_position")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(cols[cols.len() - 2..], ["look ups", "look ups_2"]);
}

#[test]
fn fold_keeps_one_row_per_host_row_when_folded_keys_repeat() {
    let (model, t) = (awkward_model(), transforms());
    let conn = awkward_db();
    conn.execute_batch(&silver_sql(&model, "items", &t))
        .unwrap();
    let n: i64 = conn
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 3);
    let note: String = conn
        .query_row(
            "SELECT \"look ups_2\".\"note\" FROM items WHERE __source_row = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(note, "first");
}

#[test]
fn failures_inside_a_folded_dataset_are_kept() {
    let (model, t) = (awkward_model(), transforms());
    let conn = awkward_db();
    conn.execute_batch(&failed_sql(&model, "items", &t))
        .unwrap();
    let mut rows: Vec<(String, i64, String, String)> = conn
        .prepare("SELECT __source_file, __source_row, \"column\", \"value\" FROM items__failed")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("i".into(), 1, "a\"b".into(), "nope".into()),
            ("l".into(), 2, "look ups_2.seen".into(), "garbled".into()),
        ]
    );
}

#[test]
fn colliding_folded_names_agree_in_silver_and_failed() {
    // The folded struct column is `look ups`; a host column named `Look Ups` in another case takes
    // the first, so the folded struct column is suffixed to `look ups_2` in both silver and failed.
    let mut model = awkward_model();
    let items = model
        .datasets
        .iter_mut()
        .find(|d| d.name == "items")
        .unwrap();
    items.fields[3].name = "Look Ups".into();
    let t = transforms();
    let conn = awkward_db();
    conn.execute_batch("ALTER TABLE raw_items RENAME \"look ups\" TO \"Look Ups\"")
        .unwrap();
    conn.execute_batch(&silver_sql(&model, "items", &t))
        .unwrap();
    conn.execute_batch(&failed_sql(&model, "items", &t))
        .unwrap();
    let seen: Option<String> = conn
        .query_row(
            "SELECT CAST(\"look ups_2\".\"seen\" AS VARCHAR) FROM items WHERE __source_row = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen.as_deref(), Some("2024-02-02"));
    let column: String = conn
        .query_row(
            "SELECT \"column\" FROM items__failed WHERE __source_file = 'l'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(column, "look ups_2.seen");
}

/// How `values`, prices of products typed as plain numbers, would fare as currency amounts: those
/// the change would convert and those it would spoil.
fn as_amounts(values: &[&str]) -> (Connection, (u64, u64)) {
    retyped(
        values,
        &plain_prices(),
        ("finance.currency.amount", r"[$£]\d+(\.\d+)?"),
    )
}

/// How `values`, prices of products typed as `model` says, would fare as `to`, a type and how a
/// value it is for is written.
fn retyped(values: &[&str], model: &Model, to: (&str, &str)) -> (Connection, (u64, u64)) {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE raw_products (sku VARCHAR, name VARCHAR, category_id VARCHAR, \
         unit_price VARCHAR, __source_file VARCHAR, __source_part VARCHAR, __source_row BIGINT)",
    )
    .unwrap();
    for (row, value) in values.iter().enumerate() {
        conn.execute(
            "INSERT INTO raw_products VALUES ('A', 'a', '1', ?, 'products.csv', NULL, ?)",
            duckdb::params![value, row as i64 + 1],
        )
        .unwrap();
    }
    let fit = retype_fit_sql(model, "products", "unit_price", to, &transforms()).unwrap();
    let counts = conn
        .query_row(&fit, [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    (conn, counts)
}

/// The retail model with the price of a product typed as a plain number.
fn plain_prices() -> Model {
    prices_typed("representation.numeric.decimal_number")
}

/// The retail model with the price of a product typed as `finetype`.
fn prices_typed(finetype: &str) -> Model {
    let mut model = retail();
    let products = model.datasets.iter_mut().find(|d| d.name == "products");
    let price = products
        .unwrap()
        .fields
        .iter_mut()
        .find(|f| f.name == "unit_price");
    price.unwrap().meta.finetype = Some(finetype.into());
    model
}

/// A whole number above 2^53 is held exactly as an integer and not as a number with decimals.
#[test]
fn a_retype_that_would_round_a_number_spoils_it() {
    let whole = prices_typed("representation.numeric.integer_number");
    let commas = (
        "representation.numeric.decimal_number",
        r"\d{1,3}(,\d{3})+(\.\d+)?",
    );
    let fare = |values: &[&str]| retyped(values, &whole, commas).1;
    assert_eq!(fare(&["42", "1,000"]), (1, 0));
    assert_eq!(fare(&["9007199254740993", "1,000"]), (1, 1));
    assert_eq!(fare(&["42", "9,007,199,254,740,993"]), (1, 1));
}

#[test]
fn a_retype_counts_the_values_it_would_convert_and_shows_each() {
    let (conn, counts) = as_amounts(&["10.5", "£20", "£30.25", "soon"]);
    assert_eq!(counts, (2, 0));
    let sql = retype_preview_sql(
        &plain_prices(),
        "products",
        "unit_price",
        "finance.currency.amount",
        &transforms(),
    )
    .unwrap();
    let mut read = conn
        .prepare(&format!(
            "SELECT \"column\", \"value\", \"read as\"::VARCHAR, __source_row FROM ({sql}) ORDER BY 4"
        ))
        .unwrap();
    let rows: Vec<(String, String, String, i64)> = read
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let row = |value: &str, after: &str, at| {
        let text = |t: &str| t.to_string();
        (text("unit_price"), text(value), text(after), at)
    };
    assert_eq!(rows, [row("£20", "20.00", 2), row("£30.25", "30.25", 3)]);
}

#[test]
fn a_retype_that_would_change_a_value_or_convert_one_written_another_way_is_said_to_spoil_it() {
    // Kept to two decimal places, the first would be read as another number.
    assert_eq!(as_amounts(&["10.123", "£20"]).1, (1, 1));
    // The last converts, and is not written as the change says.
    assert_eq!(as_amounts(&["10", "£20", "€1,000"]).1, (2, 1));
}
