//! **A preview never reaches a database server or writes to a database.**
//!
//! Brightfield runs a Protocol by itself as a preview when opening it, adding
//! sources, or moving to an unrun table. `arc` attaches every connection
//! declared in `arcform.yaml` in every process, so leaving a step out would
//! still sign in to a server.
//!
//! This module provides the three predicates and rewrites that keep previews
//! local and read-only:
//!
//! - [`without_servers`] strips non-local connections from a preview
//!   manifest (and resets a server `engine:` to `duckdb`) and marks kept local
//!   connections `read_only: true`
//!   (`without_servers_removes_servers_and_marks_local_read_only`).
//! - [`server_reached`] finds the server connection a step or hook reaches, by
//!   its `connection:`, a server `engine:`, an operator's `with.connection`,
//!   `arc`'s asset reading (`reads`, `creates`, `changes`), or its name in SQL.
//! - [`written_to`] finds any connection a step writes to, local SQLite and
//!   DuckDB files included.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use arc::spec::{
    Connection, ConnectionType, Manifest, ProtocolReading, StatementForm, StatementReading, Step,
    StepKind, StepReading, IMPLICIT_ENGINE_ALIAS,
};
use brightfield_protocol::sql_assets::{mentions, split_statements, string_literals, tokenises};
use serde_yaml::Value;

/// Whether `conn` is a local database file on this machine (`sqlite` or a
/// local-file `duckdb`) that a preview may keep attached read-only.
#[must_use]
pub(crate) fn is_local_connection(conn: &Connection) -> bool {
    matches!(conn.r#type, ConnectionType::Sqlite | ConnectionType::Duckdb)
        && conn
            .path
            .as_deref()
            .is_some_and(|p| conn.r#type.is_local_file(Some(p)))
}

/// Whether the top-level `engine:` name stands for a database server rather
/// than the Protocol's own DuckDB or local SQLite.
#[must_use]
pub(crate) fn is_server_engine(engine: &str) -> bool {
    let trimmed = engine.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("duckdb") {
        return false;
    }
    matches!(
        ConnectionType::from_engine_name(trimmed),
        Some(kind) if !matches!(kind, ConnectionType::Duckdb | ConnectionType::Sqlite)
    )
}

/// Whether `manifest` declares any server connection or uses a server `engine:`.
#[must_use]
pub(crate) fn has_server_connection(manifest: &Manifest) -> bool {
    is_server_engine(&manifest.engine)
        || manifest
            .connections
            .values()
            .any(|conn| !is_local_connection(conn))
}

/// Whether `manifest` declares any local connection with `read_only: false`.
#[must_use]
pub(crate) fn has_writable_local_connection(manifest: &Manifest) -> bool {
    manifest
        .connections
        .values()
        .any(|conn| is_local_connection(conn) && conn.read_only == Some(false))
}

/// Whether `raw` represents a local database connection in raw YAML form.
/// Unknown or unparseable connection types fail closed (treated as servers).
fn yaml_value_is_local_connection(raw: &Value) -> bool {
    serde_yaml::from_value::<Connection>(raw.clone())
        .ok()
        .is_some_and(|conn| is_local_connection(&conn))
}

/// Takes each server connection out of a preview's manifest and marks each
/// local one read-only. Also resets a server top-level `engine:` to `duckdb`.
pub fn without_servers(manifest: &mut Value) {
    let Some(map) = manifest.as_mapping_mut() else {
        return;
    };
    if let Some(engine) = map.get("engine").and_then(Value::as_str) {
        if is_server_engine(engine) {
            map.insert("engine".into(), "duckdb".into());
        }
    }
    let remove_connections =
        if let Some(conns) = map.get_mut("connections").and_then(Value::as_mapping_mut) {
            conns.retain(|_, val| yaml_value_is_local_connection(val));
            for val in conns.values_mut() {
                if let Some(conn_map) = val.as_mapping_mut() {
                    conn_map.insert("read_only".into(), Value::Bool(true));
                }
            }
            conns.is_empty()
        } else {
            false
        };
    if remove_connections {
        map.remove("connections");
    }
}

/// Lowercased server connection names in `manifest`, mapped to their declared
/// name as written in `arcform.yaml`.
fn server_connections(manifest: &Manifest) -> BTreeMap<String, String> {
    manifest
        .connections
        .iter()
        .filter(|(_, conn)| !is_local_connection(conn))
        .map(|(name, _)| (name.to_ascii_lowercase(), name.clone()))
        .collect()
}

/// The name reported for a server top-level `engine:`, if `manifest.engine` is
/// one: the declared connection named after that engine if present, otherwise
/// the engine's canonical name.
fn server_engine_name(manifest: &Manifest) -> Option<String> {
    if !is_server_engine(&manifest.engine) {
        return None;
    }
    let kind = ConnectionType::from_engine_name(&manifest.engine)?;
    let canonical = kind.canonical_name();
    Some(
        manifest
            .connections
            .keys()
            .find(|name| name.eq_ignore_ascii_case(canonical))
            .cloned()
            .unwrap_or_else(|| canonical.to_string()),
    )
}

/// Match an asset name (`conn.table`, `conn.schema.table`, or `conn:` from a
/// passthrough function call) against `connections` (lowercased -> original).
fn asset_connection(asset: &str, connections: &BTreeMap<String, String>) -> Option<String> {
    let lower = asset.to_ascii_lowercase();
    if let Some((prefix, _)) = lower.split_once('.') {
        if let Some(orig) = connections.get(prefix) {
            return Some(orig.clone());
        }
    }
    if let Some(prefix) = lower.strip_suffix(':') {
        if let Some(orig) = connections.get(prefix) {
            return Some(orig.clone());
        }
    }
    None
}

/// Strip a leading `ducklake:` prefix and `./` segments for path matching.
fn plain_path(path: &str) -> &str {
    let trimmed = path.trim();
    let without_scheme = trimmed
        .get(..9)
        .filter(|head| head.eq_ignore_ascii_case("ducklake:"))
        .map_or(trimmed, |_| trimmed[9..].trim_start());
    without_scheme.trim_start_matches("./")
}

/// Bare operator name without `@version`.
pub(crate) fn op_name(op: &str) -> &str {
    op.split_once('@').map_or(op, |(name, _)| name).trim()
}

/// Whether `step` is a pipeline step declared in `manifest.steps` (as opposed
/// to a lifecycle hook).
fn is_pipeline_step(manifest: &Manifest, step: &Step) -> bool {
    manifest.top_level_steps().iter().any(|candidate| {
        candidate.name == step.name
            && candidate.sql == step.sql
            && candidate.check == step.check
            && candidate.measure == step.measure
            && candidate.op == step.op
            && candidate.command == step.command
    })
}

/// Check whether `haystack` contains `needle` as an ASCII word boundary
/// (neither preceded nor followed by an identifier character).
fn contains_word_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    if n.is_empty() {
        return false;
    }
    let bytes = h.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut start = 0;
    while let Some(pos) = h[start..].find(&n) {
        let abs = start + pos;
        let end = abs + n.len();
        let before_ok = abs == 0 || !is_ident(bytes[abs - 1]);
        let after_ok = end == bytes.len() || !is_ident(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// Whether `sql` mentions any connection in `connections` (lowercased ->
/// original), either as an identifier outside comments or inside a string
/// literal naming the connection (`'shop_db'`, `'__arc_conn_shop_db'`, or a
/// dotted reference like `'SELECT * FROM shop_db.t'`).
fn sql_mentions_connection(sql: &str, connections: &BTreeMap<String, String>) -> Option<String> {
    if connections.is_empty() || sql.trim().is_empty() {
        return None;
    }
    if !tokenises(sql) {
        // SQL did not tokenise as DuckDB SQL; fail closed with a word-boundary scan.
        for (lower, orig) in connections {
            if contains_word_ci(sql, lower) {
                return Some(orig.clone());
            }
        }
        return None;
    }
    for (lower, orig) in connections {
        let single = BTreeSet::from([lower.clone()]);
        if mentions(sql, &single) {
            return Some(orig.clone());
        }
    }
    for literal in string_literals(sql) {
        if let Some(orig) = string_mentions_connection(&literal, connections) {
            return Some(orig);
        }
    }
    None
}

/// Check a string literal in SQL for a connection name (`'shop_db'`,
/// `'__arc_conn_shop_db'`, or a dotted table reference `shop_db.`).
fn string_mentions_connection(
    literal: &str,
    connections: &BTreeMap<String, String>,
) -> Option<String> {
    let trimmed = literal.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(orig) = connections.get(&lower) {
        return Some(orig.clone());
    }
    if let Some(rest) = lower.strip_prefix("__arc_conn_") {
        if let Some(orig) = connections.get(rest) {
            return Some(orig.clone());
        }
    }
    let bytes = lower.as_bytes();
    for (conn_lower, orig) in connections {
        let dotted = format!("{conn_lower}.");
        let mut start = 0;
        while let Some(pos) = lower[start..].find(&dotted) {
            let abs = start + pos;
            let before_ok = abs == 0 || {
                let b = bytes[abs - 1];
                !(b.is_ascii_alphanumeric() || b == b'_')
            };
            if before_ok {
                return Some(orig.clone());
            }
            start = abs + 1;
        }
    }
    None
}

/// Collect string values inside a YAML `with:` mapping at any depth.
fn yaml_strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s.as_str()),
        Value::Sequence(items) => items.iter().for_each(|item| yaml_strings(item, out)),
        Value::Mapping(map) => map.values().for_each(|item| yaml_strings(item, out)),
        _ => {}
    }
}

/// The first word of a SQL statement that may modify a database when targeting
/// an attached connection.
const SQL_WRITE_HEADS: [&str; 10] = [
    "create", "insert", "update", "delete", "merge", "drop", "alter", "truncate", "replace", "call",
];

/// DML keywords that can appear as the main body of a `WITH ...` CTE query
/// to modify a database table (excludes `"replace"`, which collides with
/// DuckDB's `replace(str, a, b)` string function).
const WITH_DML_WRITE_KEYWORDS: [&str; 4] = ["insert", "update", "delete", "merge"];

/// Whether `fragment` opens with a statement keyword that may modify a
/// database (ignoring leading `--` / `/* */` comments and `EXPLAIN ANALYZE`).
fn fragment_may_write(fragment: &str) -> bool {
    let mut rest = fragment.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            rest = after
                .find('\n')
                .map_or("", |i| &after[i + 1..])
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .find("*/")
                .map_or("", |i| &after[i + 2..])
                .trim_start();
        } else {
            break;
        }
    }
    let words = rest
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty());
    for word in words {
        if word.eq_ignore_ascii_case("explain") || word.eq_ignore_ascii_case("analyze") {
            continue;
        }
        if word.eq_ignore_ascii_case("with") {
            // A `WITH ... INSERT/UPDATE/DELETE/MERGE` CTE can write; check only
            // DML write keywords so `WITH ... SELECT replace(...)` stays read-only.
            return WITH_DML_WRITE_KEYWORDS
                .iter()
                .any(|kw| mentions(fragment, &BTreeSet::from([(*kw).to_string()])));
        }
        return SQL_WRITE_HEADS
            .iter()
            .any(|kw| word.eq_ignore_ascii_case(kw));
    }
    false
}

/// The connection one of `statements`, arc's reading of `sql`, writes to: one it
/// creates, changes or drops an asset on. A statement arc read whole that names
/// no such asset only reads; one it could not read, or that changes something it
/// names no asset for (a `CALL`, an `ALTER` of a database), falls back to the
/// word scan of [`sql_mentioned_write`] over its own text.
fn statements_written_to(
    sql: &str,
    statements: &[StatementReading],
    all_conns: &BTreeMap<String, String>,
    local_paths: &BTreeMap<String, String>,
) -> Option<String> {
    for statement in statements {
        let targets: Vec<&String> = statement
            .creates
            .iter()
            .chain(&statement.changes)
            .chain(&statement.destroys)
            .collect();
        for asset in &targets {
            if let Some(orig) = asset_connection(asset, all_conns) {
                return Some(orig);
            }
            if let Some(orig) = local_paths.get(&plain_path(asset).to_ascii_lowercase()) {
                return Some(orig.clone());
            }
        }
        let read_whole = statement.read_by != "nothing" && statement.form != StatementForm::Other;
        let only_reads = matches!(
            statement.form,
            StatementForm::Query
                | StatementForm::Session
                | StatementForm::CopyTo
                | StatementForm::ExportDatabase
        );
        if read_whole && (only_reads || !targets.is_empty()) {
            continue;
        }
        let text = statement
            .byte_range
            .and_then(|(start, end)| sql.get(start..end))
            .unwrap_or(sql);
        if let Some(orig) = sql_mentioned_write(text, all_conns) {
            return Some(orig);
        }
    }
    None
}

/// The connection a statement of `sql` may write to by words alone: one that
/// opens with a word that may modify a database and names the connection. Fails
/// closed, for SQL arc has not read: a statement that reads from a connection
/// and writes a table of the Protocol's own is taken as writing to it.
fn sql_mentioned_write(sql: &str, all_conns: &BTreeMap<String, String>) -> Option<String> {
    split_statements(sql)
        .iter()
        .filter(|fragment| fragment_may_write(&fragment.text))
        .find_map(|fragment| sql_mentions_connection(&fragment.text, all_conns))
}

/// The server connection a step or hook uses, by its `connection:`, an
/// operator's `with.connection`, its reads, creates and changes, or its name
/// in the SQL.
#[must_use]
pub fn server_reached(
    manifest: &Manifest,
    reading: &ProtocolReading,
    step: &Step,
    sql: Option<&str>,
) -> Option<String> {
    let servers = server_connections(manifest);
    let engine_server = server_engine_name(manifest);
    if servers.is_empty() && engine_server.is_none() {
        return None;
    }

    // 1. Explicit `connection:` on the step.
    if let Some(conn) = step.connection.as_deref() {
        if let Some(orig) = servers.get(&conn.to_ascii_lowercase()) {
            return Some(orig.clone());
        }
    }

    // 2. Operator `with.connection` or any `with:` asset referencing a server
    //    connection (catches operator hooks as well as pipeline operator steps).
    if step.op.is_some() {
        if let Some(with) = step.with.as_ref() {
            if let Some(conn) = with.get("connection").and_then(Value::as_str) {
                if let Some(orig) = servers.get(&conn.to_ascii_lowercase()) {
                    return Some(orig.clone());
                }
            }
            let mut vals = Vec::new();
            yaml_strings(with, &mut vals);
            for val in vals {
                if let Some(orig) = asset_connection(val, &servers) {
                    return Some(orig);
                }
            }
        }
    }

    let pipeline_step = is_pipeline_step(manifest, step);

    // 3. `sql:` step or hook running on a server top-level `engine:`.
    if step.connection.is_none() && step.sql.is_some() {
        if let Some(engine) = &engine_server {
            return Some(engine.clone());
        }
    }

    // 4. Assets and connection resolved by `arc::spec::read_protocol` for
    //    pipeline steps, so a hook sharing a step's name does not match the
    //    pipeline step's reading.
    if pipeline_step {
        if let Some(step_reading) = reading
            .steps
            .iter()
            .find(|s| s.name == step.name && s.kind != StepKind::Hook)
        {
            if let Some(conn) = step_reading.connection.as_deref() {
                if conn == IMPLICIT_ENGINE_ALIAS {
                    if let Some(engine) = &engine_server {
                        return Some(engine.clone());
                    }
                } else if let Some(orig) = servers.get(&conn.to_ascii_lowercase()) {
                    return Some(orig.clone());
                }
            }
            let step_assets = step_reading
                .reads
                .iter()
                .chain(&step_reading.creates)
                .chain(&step_reading.changes);
            let stmt_assets = step_reading
                .statements
                .iter()
                .flat_map(|stmt| stmt.reads.iter().chain(&stmt.creates).chain(&stmt.changes));
            for asset in step_assets.chain(stmt_assets) {
                if let Some(orig) = asset_connection(asset, &servers) {
                    return Some(orig);
                }
            }
        }
    }

    // 5. Server connection name appearing in the step or hook SQL.
    if let Some(sql) = sql {
        if let Some(orig) = sql_mentions_connection(sql, &servers) {
            return Some(orig);
        }
    }

    None
}

/// The connection the lifecycle hook `hook`, under `hook_key` (`on_init`,
/// `on_success`, `on_failure` or `on_exit`) of `manifest`, writes to, a local
/// file included: by its `op:` and `produces:`, then by arc's reading of its
/// SQL `sql` in `reading` ([`statements_written_to`]). A hook arc's reading does
/// not carry, as when the Protocol could not be read, is scanned by its words
/// ([`sql_mentioned_write`]).
#[must_use]
pub(crate) fn hook_written_to(
    manifest: &Manifest,
    reading: &ProtocolReading,
    hook_key: &str,
    hook: &Step,
    sql: Option<&str>,
) -> Option<String> {
    let (all_conns, local_paths) = connection_maps(manifest);
    if let Some(conn) = step_declared_write(hook, &all_conns, &local_paths) {
        return Some(conn);
    }
    let sql = sql.filter(|sql| !sql.trim().is_empty())?;
    if all_conns.is_empty() && local_paths.is_empty() {
        return None;
    }
    match hook_reading(manifest, reading, hook_key).filter(|read| !read.statements.is_empty()) {
        Some(read) => statements_written_to(sql, &read.statements, &all_conns, &local_paths),
        None => sql_mentioned_write(sql, &all_conns),
    }
}

/// arc's reading of the lifecycle hook under `hook_key` of `manifest`: arc lists
/// the hooks among its steps, `on_init` first and the rest after the pipeline,
/// each as a [`StepKind::Hook`], in the order `manifest` declares them. `None`
/// when `reading` holds a different number of hooks, or names the hook otherwise.
fn hook_reading<'a>(
    manifest: &Manifest,
    reading: &'a ProtocolReading,
    hook_key: &str,
) -> Option<&'a StepReading> {
    let hooks = &manifest.hooks;
    let declared: Vec<(&str, &Step)> = [
        ("on_init", hooks.on_init.as_ref()),
        ("on_success", hooks.on_success.as_ref()),
        ("on_failure", hooks.on_failure.as_ref()),
        ("on_exit", hooks.on_exit.as_ref()),
    ]
    .into_iter()
    .filter_map(|(key, hook)| Some((key, hook?)))
    .collect();
    let read: Vec<&StepReading> = reading
        .steps
        .iter()
        .filter(|step| step.kind == StepKind::Hook)
        .collect();
    if read.len() != declared.len() {
        return None;
    }
    let at = declared.iter().position(|(key, _)| *key == hook_key)?;
    let step = read[at];
    (step.name == declared[at].1.name).then_some(step)
}

fn connection_maps(manifest: &Manifest) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let all_conns = manifest
        .connections
        .keys()
        .map(|name| (name.to_ascii_lowercase(), name.clone()))
        .collect();
    let local_paths = manifest
        .connections
        .iter()
        .filter_map(|(name, conn)| {
            let path = conn.path.as_deref()?;
            if conn.r#type.is_local_file(Some(path)) {
                Some((plain_path(path).to_ascii_lowercase(), name.clone()))
            } else {
                None
            }
        })
        .collect();
    (all_conns, local_paths)
}

fn step_declared_write(
    step: &Step,
    all_conns: &BTreeMap<String, String>,
    local_paths: &BTreeMap<String, String>,
) -> Option<String> {
    if step
        .op
        .as_deref()
        .is_some_and(|op| op_name(op) == "database_write")
    {
        if let Some(conn) = step
            .with
            .as_ref()
            .and_then(|with| with.get("connection"))
            .and_then(Value::as_str)
        {
            return Some(
                all_conns
                    .get(&conn.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| conn.to_string()),
            );
        }
    }
    for produced in &step.produces {
        if let Some(orig) = asset_connection(produced, all_conns) {
            return Some(orig);
        }
        if let Some(orig) = local_paths.get(&plain_path(produced).to_ascii_lowercase()) {
            return Some(orig.clone());
        }
    }
    None
}

/// The connection a step writes to, a local file included.
#[must_use]
pub fn written_to(manifest: &Manifest, reading: &ProtocolReading, step: &str) -> Option<String> {
    let (all_conns, local_paths) = connection_maps(manifest);

    if let Some(manifest_step) = manifest.top_level_steps().iter().find(|s| s.name == step) {
        if let Some(conn) = step_declared_write(manifest_step, &all_conns, &local_paths) {
            return Some(conn);
        }
    }

    if let Some(step_reading) = reading
        .steps
        .iter()
        .find(|s| s.name == step && s.kind != StepKind::Hook)
    {
        let writes = step_reading
            .creates
            .iter()
            .chain(&step_reading.changes)
            .chain(
                step_reading
                    .statements
                    .iter()
                    .flat_map(|stmt| stmt.creates.iter().chain(&stmt.changes)),
            );
        for asset in writes {
            if let Some(orig) = asset_connection(asset, &all_conns) {
                return Some(orig);
            }
            if let Some(orig) = local_paths.get(&plain_path(asset).to_ascii_lowercase()) {
                return Some(orig.clone());
            }
        }
    }

    None
}

/// Read the SQL text of `step` (`sql:`, `check:`, or `measure:`) from `dir`,
/// if it names a file that can be read.
#[must_use]
pub(crate) fn step_sql_text(dir: &Path, step: &Step) -> Option<String> {
    let rel = step
        .sql
        .as_deref()
        .or(step.check.as_deref())
        .or(step.measure.as_deref())?;
    std::fs::read_to_string(dir.join(rel)).ok()
}

/// Existing non-internal tables and views in the DuckDB database at `db`,
/// lowercased (both unqualified for `main` and `schema.name`), read without
/// holding a write lock. Empty when `db` does not exist yet.
pub(crate) fn landed_relations(db: &Path) -> Result<BTreeSet<String>, String> {
    if !db.is_file() {
        return Ok(BTreeSet::new());
    }
    let read = || -> duckdb::Result<BTreeSet<String>> {
        let conn = duckdb::Connection::open_in_memory()?;
        let escaped = db.to_string_lossy().replace('\'', "''");
        conn.execute_batch(&format!("ATTACH '{escaped}' AS __landed (READ_ONLY)"))?;
        let mut out = BTreeSet::new();
        for sql in [
            "SELECT schema_name, table_name FROM duckdb_tables() \
             WHERE database_name = '__landed' AND NOT internal",
            "SELECT schema_name, view_name FROM duckdb_views() \
             WHERE database_name = '__landed' AND NOT internal",
        ] {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (schema, name) = row?;
                if name.starts_with("_arcform_") {
                    continue;
                }
                let schema_l = schema.to_ascii_lowercase();
                let name_l = name.to_ascii_lowercase();
                if schema_l == "main" {
                    out.insert(name_l.clone());
                }
                out.insert(format!("{schema_l}.{name_l}"));
            }
        }
        Ok(out)
    };
    read().map_err(|e| format!("{}: {e}", db.display()))
}

/// Whether `table` (lowercased or mixed-case, with or without `main.`) is in
/// `landed` (as returned by [`landed_relations`]).
#[must_use]
pub(crate) fn is_landed(landed: &BTreeSet<String>, table: &str) -> bool {
    let lower = table.to_ascii_lowercase();
    if landed.contains(&lower) {
        return true;
    }
    if let Some(bare) = lower.strip_prefix("main.") {
        landed.contains(bare)
    } else {
        landed.contains(&format!("main.{lower}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_reading() -> ProtocolReading {
        ProtocolReading {
            name: "p".to_string(),
            steps: Vec::new(),
            assets: Vec::new(),
            warnings: Vec::new(),
            connections: Vec::new(),
        }
    }

    fn read_dir(
        yaml: &str,
        models: &[(&str, &str)],
    ) -> (tempfile::TempDir, Manifest, ProtocolReading) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        std::fs::write(dir.path().join("arcform.yaml"), yaml).unwrap();
        for (rel, sql) in models {
            std::fs::write(dir.path().join(rel), sql).unwrap();
        }
        let manifest = Manifest::load(dir.path()).expect("manifest loads");
        let reading = arc::spec::read_protocol(
            dir.path(),
            &arc::spec::ReadOptions {
                duckdb: crate::run::reading_duckdb(),
            },
        )
        .expect("protocol reads");
        (dir, manifest, reading)
    }

    #[test]
    fn without_servers_removes_servers_and_marks_local_read_only() {
        let mut raw: Value = serde_yaml::from_str(
            r#"name: p
engine: postgres
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    port: 5432
    database: shop
    credentials:
      password: SHOP_PASSWORD
  local_sq:
    type: sqlite
    path: data/app.sqlite
    read_only: false
  local_duck:
    type: duckdb
    path: data/ref.duckdb
  remote_duck:
    type: duckdb
    path: https://example.com/ref.duckdb
  lake:
    type: ducklake
    path: lake.ducklake
steps: []
"#,
        )
        .unwrap();

        without_servers(&mut raw);
        assert_eq!(raw["engine"].as_str(), Some("duckdb"));
        let conns = raw["connections"].as_mapping().expect("local conns kept");
        assert!(conns.contains_key("local_sq"));
        assert!(conns.contains_key("local_duck"));
        assert!(!conns.contains_key("shop_db"));
        assert!(!conns.contains_key("remote_duck"));
        assert!(!conns.contains_key("lake"));
        assert_eq!(conns["local_sq"]["read_only"].as_bool(), Some(true));
        assert_eq!(conns["local_duck"]["read_only"].as_bool(), Some(true));
    }

    #[test]
    fn without_servers_drops_empty_connections_block() {
        let mut raw: Value = serde_yaml::from_str(
            r#"name: p
engine: duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    database: shop
steps: []
"#,
        )
        .unwrap();

        without_servers(&mut raw);
        assert!(raw.get("connections").is_none());
    }

    #[test]
    fn server_reached_detects_connection_sql_operator_engine_and_ignores_comments() {
        let yaml = r#"name: p
engine: duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    database: shop
  local_sq:
    type: sqlite
    path: app.sqlite
steps:
  - name: pull
    connection: shop_db
    sql: models/pull.sql
  - name: query_fn
    sql: models/query_fn.sql
  - name: comment_only
    sql: models/comment_only.sql
  - name: local_step
    connection: local_sq
    sql: models/local_step.sql
"#;
        let (_dir, manifest, reading) = read_dir(
            yaml,
            &[
                ("models/pull.sql", "SELECT 1 AS id;\n"),
                (
                    "models/query_fn.sql",
                    "CREATE TABLE t AS SELECT * FROM postgres_query('shop_db', 'SELECT 1');\n",
                ),
                (
                    "models/comment_only.sql",
                    "-- mentions shop_db in a comment only\nCREATE TABLE ok AS SELECT 1 AS n;\n",
                ),
                ("models/local_step.sql", "SELECT 1 AS id;\n"),
            ],
        );

        assert_eq!(
            server_reached(
                &manifest,
                &reading,
                &manifest.top_level_steps()[0],
                Some("SELECT 1 AS id;")
            ),
            Some("shop_db".to_string())
        );
        assert_eq!(
            server_reached(
                &manifest,
                &reading,
                &manifest.top_level_steps()[1],
                Some("CREATE TABLE t AS SELECT * FROM postgres_query('shop_db', 'SELECT 1');")
            ),
            Some("shop_db".to_string())
        );
        assert_eq!(
            server_reached(
                &manifest,
                &reading,
                &manifest.top_level_steps()[2],
                Some("-- mentions shop_db in a comment only\nCREATE TABLE ok AS SELECT 1 AS n;")
            ),
            None
        );
        assert_eq!(
            server_reached(
                &manifest,
                &reading,
                &manifest.top_level_steps()[3],
                Some("SELECT 1 AS id;")
            ),
            None
        );

        // Synthetic operator with `with.connection: shop_db` (such as database_write@1).
        let op_step: Step = serde_yaml::from_str(
            r#"name: push
op: database_write@1
with:
  connection: shop_db
  input: ok
  table: public.ok
"#,
        )
        .unwrap();
        assert_eq!(
            server_reached(&manifest, &empty_reading(), &op_step, None),
            Some("shop_db".to_string())
        );
    }

    #[test]
    fn written_to_detects_local_and_server_writes_and_spares_passthrough_reads() {
        let yaml = r#"name: p
engine: duckdb
connections:
  crm:
    type: sqlite
    path: crm.sqlite
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
  shop_db:
    type: postgres
    host: 127.0.0.1
    database: shop
    read_only: false
steps:
  - name: read_local
    connection: crm
    sql: models/read_local.sql
  - name: local_source
    sql: models/local_source.sql
  - name: write_local
    sql: models/write_local.sql
  - name: write_remote
    sql: models/write_remote.sql
"#;
        let (_dir, manifest, reading) = read_dir(
            yaml,
            &[
                (
                    "models/read_local.sql",
                    "CREATE TABLE customers AS SELECT 1 AS id;\n",
                ),
                (
                    "models/local_source.sql",
                    "CREATE TABLE src AS SELECT 1 AS id;\n",
                ),
                (
                    "models/write_local.sql",
                    "CREATE TABLE app.summary AS SELECT * FROM src;\n",
                ),
                (
                    "models/write_remote.sql",
                    "CREATE TABLE shop_db.summary AS SELECT * FROM src;\n",
                ),
            ],
        );

        assert_eq!(written_to(&manifest, &reading, "read_local"), None);
        assert_eq!(written_to(&manifest, &reading, "local_source"), None);
        assert_eq!(
            written_to(&manifest, &reading, "write_local"),
            Some("app".to_string())
        );
        assert_eq!(
            written_to(&manifest, &reading, "write_remote"),
            Some("shop_db".to_string())
        );
    }

    #[test]
    fn written_to_detects_database_write_operator_on_local_connection() {
        let mut manifest: Manifest = serde_yaml::from_str(
            r#"name: p
engine: duckdb
connections:
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
steps: []
"#,
        )
        .unwrap();
        let step: Step = serde_yaml::from_str(
            r#"name: send
op: database_write@1
with:
  connection: app
  input: summary
  table: summary
"#,
        )
        .unwrap();
        manifest.top_level_steps_mut().push(step);
        assert_eq!(
            written_to(&manifest, &empty_reading(), "send"),
            Some("app".to_string())
        );
    }

    #[test]
    fn string_literal_scan_checks_past_suffix_matches_and_hook_writes_are_detected() {
        let manifest: Manifest = serde_yaml::from_str(
            r#"name: p
engine: duckdb
connections:
  shop_db:
    type: postgres
    host: 127.0.0.1
    database: shop
  app:
    type: sqlite
    path: app.sqlite
    read_only: false
steps: []
"#,
        )
        .unwrap();
        let step: Step = serde_yaml::from_str("name: q\nsql: models/q.sql\n").unwrap();
        assert_eq!(
            server_reached(
                &manifest,
                &empty_reading(),
                &step,
                Some(
                    "SELECT * FROM query('SELECT * FROM my_shop_db.a JOIN shop_db.b USING (id)');"
                )
            ),
            Some("shop_db".to_string())
        );
        assert_eq!(
            server_reached(
                &manifest,
                &empty_reading(),
                &step,
                Some("SELECT * FROM query('SELECT * FROM my_shop_db.a');")
            ),
            None
        );

        // A hook is read by arc's reading of the Protocol it closes.
        let hook_writes = |sql: &str| -> Option<String> {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("models")).unwrap();
            std::fs::write(dir.path().join("models/q.sql"), "SELECT 1 AS n;").unwrap();
            std::fs::write(dir.path().join("models/audit.sql"), sql).unwrap();
            std::fs::write(
                dir.path().join("arcform.yaml"),
                "name: p\nengine: duckdb\nconnections:\n  shop_db:\n    type: postgres\n    \
                 host: 127.0.0.1\n    database: shop\n  app:\n    type: sqlite\n    path: \
                 app.sqlite\n    read_only: false\nhooks:\n  on_exit:\n    name: audit\n    \
                 sql: models/audit.sql\nsteps:\n  - name: q\n    sql: models/q.sql\n",
            )
            .unwrap();
            let manifest = Manifest::load(dir.path()).expect("arc loads it");
            let reading = arc::spec::read_protocol(
                dir.path(),
                &arc::spec::ReadOptions {
                    duckdb: crate::run::reading_duckdb(),
                },
            )
            .expect("arc reads it");
            let hook = manifest.hooks.on_exit.as_ref().unwrap();
            assert!(
                hook_reading(&manifest, &reading, "on_exit")
                    .is_some_and(|r| !r.statements.is_empty()),
                "arc reads the hook's SQL: {sql}"
            );
            hook_written_to(&manifest, &reading, "on_exit", hook, Some(sql))
        };
        let app = Some("app".to_string());
        for (sql, expected) in [
            ("INSERT INTO app.audit VALUES (1);", app.clone()),
            ("CREATE TABLE app.audit AS SELECT 1 AS n;", app.clone()),
            ("UPDATE app.audit SET id = 2;", app.clone()),
            ("SELECT count(*) FROM app.items;", None),
            // A hook that reads from a local database and writes only the
            // Protocol's own tables (or calls DuckDB's `replace()` inside a WITH
            // query) does not write to `app`.
            (
                "CREATE OR REPLACE TABLE cached AS SELECT * FROM app.items;",
                None,
            ),
            (
                "INSERT INTO local_log SELECT count(*) FROM app.items;",
                None,
            ),
            (
                "WITH c AS (SELECT replace(name, 'a', 'b') FROM app.items) SELECT * FROM c;",
                None,
            ),
        ] {
            assert_eq!(hook_writes(sql), expected, "{sql}");
        }

        // Without arc's reading of the hook, its words decide, and a statement
        // that may write and names the connection is taken as writing to it.
        let hook: Step = serde_yaml::from_str("name: audit\nsql: models/audit.sql\n").unwrap();
        assert_eq!(
            hook_written_to(
                &manifest,
                &empty_reading(),
                "on_exit",
                &hook,
                Some("CREATE OR REPLACE TABLE cached AS SELECT * FROM app.items;")
            ),
            app
        );
        assert_eq!(
            hook_written_to(
                &manifest,
                &empty_reading(),
                "on_exit",
                &hook,
                Some("SELECT count(*) FROM app.items;")
            ),
            None
        );

        // A `sql:` hook with no explicit `connection:` under a server top-level
        // `engine:` reaches that server engine.
        let pg_engine_manifest: Manifest = serde_yaml::from_str(
            r#"name: p
engine: postgres
hooks:
  on_init:
    name: warm
    sql: models/warm.sql
steps: []
"#,
        )
        .unwrap();
        let warm_hook = pg_engine_manifest.hooks.on_init.as_ref().unwrap();
        assert_eq!(
            server_reached(
                &pg_engine_manifest,
                &empty_reading(),
                warm_hook,
                Some("SELECT 1;")
            ),
            Some("postgres".to_string())
        );
    }
}
