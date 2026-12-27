//! Read-only DuckDB measurement for SQL CTE nodes: exact schema from
//! `DESCRIBE` and estimated row count from `EXPLAIN (FORMAT JSON)`.
//!
//! Each top-level CTE declared in a relation-producing SQL statement is probed
//! by keeping its declaring statement's `WITH` prefix up through that CTE and
//! selecting `SELECT * FROM "<cte>"`. Both `DESCRIBE` and `EXPLAIN` plan that
//! rewritten query without executing the CTE body and without injecting
//! `AS MATERIALIZED`.
//!
//! **Sandboxed read-only connection:** [`measure_ctes_in_db`] and
//! [`measure_ctes_in_db_cancellable`] disable extension auto-install, point the
//! extension repository at an unresolvable path, confine filesystem access via
//! `allowed_directories` and `enable_external_access = false`, and lock
//! configuration before planning any probe. Relative local paths inside
//! `read_*` table functions are resolved against `protocol_dir` so files inside
//! the Protocol folder bind while out-of-folder paths, remote URLs, and
//! uninstalled extension downloads fail closed.
//!
//! **Honesty ladder:** a CTE whose upstream table or file is missing, blocked,
//! or whose body fails to parse or bind produces no measurement rather than
//! fabricating columns or row counts. Any row count from `EXPLAIN` is always
//! represented as [`CteMeasurement::estimated_rows`], distinct from an exact
//! materialised `row_count`, and formatted with an explicit estimate marker
//! (`~N rows (est.)`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use duckdb::{AccessMode, Config, Connection};
use serde_json::Value;
use sqlparser::dialect::DuckDbDialect;
use sqlparser::tokenizer::{Token, Tokenizer};

use crate::cte::cte_id;
use crate::graph::{AssetId, StepId};
use crate::sql_assets::{extract_statement_assets, CteBody, StatementAssets};

/// Default wall-clock budget for measuring expanded CTEs on one read-only
/// DuckDB connection.
pub const DEFAULT_CTE_MEASURE_DEADLINE: Duration = Duration::from_secs(5);

const STOP_POLL: Duration = Duration::from_millis(10);
const NOT_FIRED: u8 = 0;
const FIRED_BY_DEADLINE: u8 = 1;
const FIRED_BY_STOP: u8 = 2;

/// Local file-reading table functions whose relative literal path argument is
/// rewritten against `protocol_dir` under DuckDB's `allowed_directories` gate.
const READ_FNS: &[&str] = &[
    "read_parquet",
    "read_csv",
    "read_csv_auto",
    "read_xlsx",
    "read_json",
    "read_json_auto",
];

/// One column of a CTE's `DESCRIBE` schema.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CteColumn {
    /// Column name reported by DuckDB `DESCRIBE`.
    pub name: String,
    /// Column SQL type reported by DuckDB `DESCRIBE` (for example `BIGINT`, `VARCHAR`).
    pub data_type: String,
}

/// Measured metadata for one CTE node, obtained from DuckDB without running
/// the CTE or forcing `AS MATERIALIZED`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub struct CteMeasurement {
    /// Columns reported by `DESCRIBE` on the `WITH`-prefix rewritten query.
    pub columns: Vec<CteColumn>,
    /// Estimated row count reported by `EXPLAIN (FORMAT JSON)` on the
    /// `WITH`-prefix rewritten query. Always an estimate, never an exact
    /// materialised count.
    pub estimated_rows: Option<u64>,
}

impl CteMeasurement {
    /// `true` when neither schema columns nor an estimated row count were
    /// measured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.estimated_rows.is_none()
    }

    /// Compact schema chip label for a CTE card on the canvas (`1 col`, `3 cols`),
    /// or `None` when `DESCRIBE` returned no columns.
    #[must_use]
    pub fn schema_chip_label(&self) -> Option<String> {
        match self.columns.len() {
            0 => None,
            1 => Some("1 col".to_string()),
            n => Some(format!("{n} cols")),
        }
    }

    /// Estimated row-count readout for a CTE card on the canvas
    /// (`~1 row (est.)`, `~1,234 rows (est.)`), or `None` when `EXPLAIN`
    /// produced no estimate.
    #[must_use]
    pub fn estimated_rows_label(&self) -> Option<String> {
        self.estimated_rows.map(format_estimated_rows)
    }
}

/// Result of a bounded, cancellable CTE measurement pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CteMeasureOutcome {
    /// Finished probing the CTEs within the deadline without interruption.
    Completed(BTreeMap<AssetId, CteMeasurement>),
    /// Interrupted by the caller's stop switch (such as a concurrent run).
    Stopped,
    /// Interrupted by the wall-clock deadline before all probes finished.
    TimedOut,
}

/// Format an `EXPLAIN` row estimate with thousands separators and an explicit
/// estimate marker (`~N rows (est.)`), keeping it distinct from an exact
/// materialised count (`formatting_labels_distinguish_estimates_and_singular_plural`).
#[must_use]
pub fn format_estimated_rows(rows: u64) -> String {
    let grouped = group_digits(rows);
    if rows == 1 {
        format!("~{grouped} row (est.)")
    } else {
        format!("~{grouped} rows (est.)")
    }
}

/// Format an integer with comma thousands separators.
#[must_use]
pub(crate) fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(ch);
    }
    formatted
}

/// A rewritten `WITH`-prefix probe query for one top-level CTE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CteProbe {
    /// Node id matching [`cte_id`] (`cte.<protocol>.<relation>#<name>`).
    pub node_id: AssetId,
    /// Owning step name.
    pub step_id: StepId,
    /// Relation produced by the declaring statement.
    pub relation: String,
    /// Lowercased CTE name.
    pub cte_name: String,
    /// Rewritten `WITH [RECURSIVE] ... SELECT * FROM "<name>"` query. Never
    /// injects `AS MATERIALIZED`.
    pub query: String,
}

fn quote_duckdb_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn quote_duckdb_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Build deterministic `WITH`-prefix probe queries for parsed top-level CTEs
/// declared by relation-producing statements in `sql_by_step`.
///
/// Uses [`extract_statement_assets`] statement/CTE slices like
/// [`crate::explode_ctes`] so each [`CteProbe::node_id`] matches its canvas
/// node id (`cte_probes_preserve_declaration_order_and_never_inject_materialized`).
/// Malformed (`CteBody::Opaque`) CTEs are skipped.
#[must_use]
pub fn cte_probes(protocol: &str, sql_by_step: &BTreeMap<StepId, String>) -> Vec<CteProbe> {
    let mut probes = Vec::new();
    for (step_id, sql) in sql_by_step {
        for statement in extract_statement_assets(sql) {
            let StatementAssets::Parsed {
                produced: Some(relation),
                ctes,
                range: (stmt_start, stmt_end),
                ..
            } = statement
            else {
                continue;
            };
            if ctes.is_empty() {
                continue;
            }
            let Some(stmt_text) = sql.get(stmt_start..stmt_end) else {
                continue;
            };
            let mut prefix_decls: Vec<&str> = Vec::with_capacity(ctes.len());
            for cte in &ctes {
                if !matches!(cte.body, CteBody::Parsed(_)) {
                    continue;
                }
                let Some(decl) = stmt_text.get(cte.range.0..cte.range.1) else {
                    continue;
                };
                prefix_decls.push(decl);
                let with_kw = if cte.recursive {
                    "WITH RECURSIVE "
                } else {
                    "WITH "
                };
                let query = format!(
                    "{with_kw}{} SELECT * FROM {}",
                    prefix_decls.join(", "),
                    quote_duckdb_ident(&cte.name),
                );
                probes.push(CteProbe {
                    node_id: cte_id(protocol, &relation, &cte.name),
                    step_id: step_id.clone(),
                    relation: relation.clone(),
                    cte_name: cte.name.clone(),
                    query,
                });
            }
        }
    }
    probes
}

struct LineStarts(Vec<usize>);

impl LineStarts {
    fn new(src: &str) -> Self {
        let mut starts = vec![0usize];
        for (idx, ch) in src.char_indices() {
            if ch == '\n' {
                starts.push(idx + ch.len_utf8());
            }
        }
        Self(starts)
    }

    fn offset(&self, src: &str, line: u64, column: u64) -> usize {
        let line_idx = usize::try_from(line)
            .unwrap_or(usize::MAX)
            .saturating_sub(1);
        let Some(&line_start) = self.0.get(line_idx) else {
            return src.len();
        };
        let col_idx = usize::try_from(column).unwrap_or(1).saturating_sub(1);
        src[line_start..]
            .char_indices()
            .nth(col_idx)
            .map_or(src.len(), |(i, _)| line_start + i)
    }
}

/// Match a `path` or `path_or_paths` named parameter of a DuckDB file reader.
fn is_path_arg(name: &str) -> bool {
    name.eq_ignore_ascii_case("path") || name.eq_ignore_ascii_case("path_or_paths")
}

/// Skip balanced parentheses/brackets starting at `open_idx`, returning the
/// index one past the matching closer (or `code.len()` if unbalanced).
fn skip_balanced(code: &[&sqlparser::tokenizer::TokenWithSpan], open_idx: usize) -> usize {
    let mut depth = 0i32;
    for (k, tw) in code.iter().enumerate().skip(open_idx) {
        match tw.token {
            Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => {
                depth -= 1;
                if depth == 0 {
                    return k + 1;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Record a replacement for a single-quoted relative local path literal at `tw`.
fn push_relative_string_replacement(
    sql: &str,
    lines: &LineStarts,
    tw: &sqlparser::tokenizer::TokenWithSpan,
    base_dir: &Path,
    replacements: &mut Vec<(usize, usize, String)>,
) {
    let Token::SingleQuotedString(raw_path) = &tw.token else {
        return;
    };
    if raw_path.contains("://") || Path::new(raw_path).is_absolute() {
        return;
    }
    let start = lines.offset(sql, tw.span.start.line, tw.span.start.column);
    let end = lines.offset(sql, tw.span.end.line, tw.span.end.column);
    if start < end && end <= sql.len() {
        let joined = base_dir.join(raw_path);
        replacements.push((start, end, quote_duckdb_string(&joined.to_string_lossy())));
    }
}

/// Rewrite relative single-quoted path literals in a path expression slice
/// (either a single `'path'` literal or a `['a', 'b']` list literal).
fn collect_path_expr_replacements(
    sql: &str,
    lines: &LineStarts,
    expr_tokens: &[&sqlparser::tokenizer::TokenWithSpan],
    base_dir: &Path,
    replacements: &mut Vec<(usize, usize, String)>,
) {
    match expr_tokens {
        [single] => push_relative_string_replacement(sql, lines, single, base_dir, replacements),
        [first, middle @ .., last]
            if matches!(first.token, Token::LBracket) && matches!(last.token, Token::RBracket) =>
        {
            // Split list elements on depth-0 commas and rewrite standalone
            // single-quoted string literals so non-literal expressions such as
            // `['build/' || 'items.parquet']` are left intact
            // (`rewrite_relative_readers_handles_positional_lists_and_named_args`).
            let mut elem_start = 0usize;
            let mut depth = 0i32;
            for pos in 0..=middle.len() {
                let at_end = pos == middle.len();
                let is_comma = !at_end && depth == 0 && matches!(middle[pos].token, Token::Comma);
                if at_end || is_comma {
                    if let [single] = &middle[elem_start..pos] {
                        push_relative_string_replacement(
                            sql,
                            lines,
                            single,
                            base_dir,
                            replacements,
                        );
                    }
                    elem_start = pos + 1;
                } else {
                    match middle[pos].token {
                        Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
                        Token::RParen | Token::RBracket | Token::RBrace => depth -= 1,
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

/// Rewrite relative literal path arguments inside `read_*` table function calls
/// against `base_dir` so DuckDB's `allowed_directories` + `enable_external_access = false`
/// check resolves them relative to the Protocol folder instead of the process
/// working directory. Handles positional single paths, `['a', 'b']` list
/// literals, and `path` / `path_or_paths` named arguments (`=>`, `:=`, `=`),
/// matching `sql_assets::read_fn_paths`
/// (`rewrite_relative_readers_handles_positional_lists_and_named_args`).
/// Any `..` escape remains checked and rejected by DuckDB.
fn rewrite_relative_readers(sql: &str, base_dir: &Path) -> String {
    let dialect = DuckDbDialect {};
    let Ok(tokens) = Tokenizer::new(&dialect, sql).tokenize_with_location() else {
        return sql.to_string();
    };
    let lines = LineStarts::new(sql);
    let code: Vec<&sqlparser::tokenizer::TokenWithSpan> = tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_)))
        .collect();
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut idx = 0usize;
    while idx + 2 < code.len() {
        let Token::Word(w) = &code[idx].token else {
            idx += 1;
            continue;
        };
        if !READ_FNS
            .iter()
            .any(|name| w.value.eq_ignore_ascii_case(name))
            || !matches!(code[idx + 1].token, Token::LParen)
        {
            idx += 1;
            continue;
        }
        let close = skip_balanced(&code, idx + 1);
        if close <= idx + 2 {
            idx += 1;
            continue;
        }
        let inner = &code[idx + 2..close - 1];
        // Split top-level comma-separated arguments inside `read_*( ... )`.
        let mut arg_start = 0usize;
        let mut depth = 0i32;
        let mut positional_seen = false;
        for pos in 0..=inner.len() {
            let at_split = if pos == inner.len() {
                true
            } else {
                match inner[pos].token {
                    Token::LParen | Token::LBracket => {
                        depth += 1;
                        false
                    }
                    Token::RParen | Token::RBracket => {
                        depth -= 1;
                        false
                    }
                    Token::Comma if depth == 0 => true,
                    _ => false,
                }
            };
            if !at_split {
                continue;
            }
            let arg = &inner[arg_start..pos];
            arg_start = pos + 1;
            if arg.is_empty() {
                continue;
            }
            // Check for named argument: `name => expr`, `name := expr`, or `name = expr`.
            let named = match arg {
                [name_tok, op_tok, rest @ ..]
                    if matches!(name_tok.token, Token::Word(_))
                        && matches!(
                            op_tok.token,
                            Token::RArrow | Token::Assignment | Token::Eq
                        ) =>
                {
                    if let Token::Word(nw) = &name_tok.token {
                        Some((nw.value.as_str(), rest))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((arg_name, val_tokens)) = named {
                if is_path_arg(arg_name) {
                    collect_path_expr_replacements(
                        sql,
                        &lines,
                        val_tokens,
                        base_dir,
                        &mut replacements,
                    );
                }
            } else if !positional_seen {
                positional_seen = true;
                collect_path_expr_replacements(sql, &lines, arg, base_dir, &mut replacements);
            }
        }
        idx += 1;
    }
    if replacements.is_empty() {
        return sql.to_string();
    }
    replacements.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(sql.len() + replacements.len() * 64);
    let mut cursor = 0usize;
    for (start, end, repl) in replacements {
        if start < cursor {
            continue;
        }
        out.push_str(&sql[cursor..start]);
        out.push_str(&repl);
        cursor = end;
    }
    out.push_str(&sql[cursor..]);
    out
}

fn dir_entry_with_trailing_sep(dir: &Path) -> String {
    let mut text = dir.to_string_lossy().into_owned();
    if !text.ends_with(std::path::MAIN_SEPARATOR) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    quote_duckdb_string(&text)
}

/// Apply read-only sandboxing to `conn` before planning any CTE probe:
/// disables network extension acquisition, confines local filesystem reads to
/// `protocol_dir` (if provided) via `allowed_directories` plus
/// `enable_external_access = false`, and locks configuration.
fn harden_readonly_connection(
    conn: &Connection,
    protocol_dir: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let mut allowed: Vec<String> = Vec::new();
    let canonical_base = protocol_dir.map(|dir| {
        let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let canon_entry = dir_entry_with_trailing_sep(&canon);
        allowed.push(canon_entry.clone());
        let raw_entry = dir_entry_with_trailing_sep(dir);
        if raw_entry != canon_entry {
            allowed.push(raw_entry);
        }
        canon
    });
    let folders = allowed.join(", ");
    let sql = format!(
        "SET autoinstall_known_extensions = false; \
         SET autoload_known_extensions = false; \
         SET custom_extension_repository = '/dev/null/brightfield-no-network'; \
         SET allowed_directories = [{folders}]; \
         SET enable_external_access = false; \
         SET lock_configuration = true;"
    );
    conn.execute_batch(&sql)
        .map_err(|e| format!("failed to harden read-only DuckDB connection: {e}"))?;
    Ok(canonical_base)
}

/// Interrupts a DuckDB connection if `stop` flips or `deadline` expires,
/// repeating the interrupt every 5 ms until the worker finishes and drops this
/// guard.
struct ProbeWatchdog {
    fired: Arc<AtomicU8>,
    done: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ProbeWatchdog {
    fn start(conn: &Connection, deadline: Duration, stop: Option<Arc<AtomicBool>>) -> Self {
        let handle = conn.interrupt_handle();
        let fired = Arc::new(AtomicU8::new(NOT_FIRED));
        let (done, over) = mpsc::channel::<()>();
        let flag = Arc::clone(&fired);
        let thread = std::thread::spawn(move || {
            let started = Instant::now();
            let why = loop {
                if stop.as_ref().is_some_and(|s| s.load(Ordering::SeqCst)) {
                    break FIRED_BY_STOP;
                }
                let left = deadline.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break FIRED_BY_DEADLINE;
                }
                if over.recv_timeout(left.min(STOP_POLL)) != Err(mpsc::RecvTimeoutError::Timeout) {
                    return;
                }
            };
            flag.store(why, Ordering::SeqCst);
            loop {
                handle.interrupt();
                if over.recv_timeout(Duration::from_millis(5))
                    != Err(mpsc::RecvTimeoutError::Timeout)
                {
                    return;
                }
            }
        });
        Self {
            fired,
            done: Some(done),
            thread: Some(thread),
        }
    }

    fn fired_reason(&self) -> u8 {
        self.fired.load(Ordering::SeqCst)
    }
}

impl Drop for ProbeWatchdog {
    fn drop(&mut self) {
        self.done.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Parse the root estimated cardinality from one `EXPLAIN (FORMAT JSON)`
/// `explain_value` payload.
fn parse_explain_json_cardinality(json_text: &str) -> Option<u64> {
    let value: Value = serde_json::from_str(json_text).ok()?;
    let root = match &value {
        Value::Array(items) => items.first()?,
        Value::Object(_) => &value,
        _ => return None,
    };
    if let Some(est) = root
        .get("extra_info")
        .and_then(|info| info.get("Estimated Cardinality"))
    {
        if let Some(n) = est.as_u64() {
            return Some(n);
        }
        if let Some(s) = est.as_str() {
            if let Ok(n) = s.trim().parse::<u64>() {
                return Some(n);
            }
        }
    }
    if root.get("name").and_then(Value::as_str) == Some("EMPTY_RESULT") {
        return Some(0);
    }
    None
}

fn describe_probe(conn: &Connection, query: &str) -> Option<Vec<CteColumn>> {
    let sql = format!("DESCRIBE {query}");
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut columns = Vec::new();
    while let Ok(Some(row)) = rows.next() {
        let name: String = row.get(0).ok()?;
        let data_type: String = row.get(1).ok()?;
        columns.push(CteColumn { name, data_type });
    }
    Some(columns)
}

fn explain_probe_estimated_rows(conn: &Connection, query: &str) -> Option<u64> {
    let sql = format!("EXPLAIN (FORMAT JSON) {query}");
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut physical: Option<u64> = None;
    let mut logical_opt: Option<u64> = None;
    let mut fallback: Option<u64> = None;
    while let Ok(Some(row)) = rows.next() {
        let key: String = row.get(0).unwrap_or_default();
        let val: String = match row.get(1) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Some(est) = parse_explain_json_cardinality(&val) else {
            continue;
        };
        match key.as_str() {
            "physical_plan" => physical = Some(est),
            "logical_opt" => logical_opt = Some(est),
            _ if fallback.is_none() => fallback = Some(est),
            _ => {}
        }
    }
    physical.or(logical_opt).or(fallback)
}

/// Measure resolvable CTEs in `sql_by_step` against an already-open DuckDB
/// `conn` using read-only `DESCRIBE` and `EXPLAIN (FORMAT JSON)`.
///
/// CTEs whose upstream relations or files are absent fail to bind and are
/// omitted from the returned map rather than returning empty or fabricated
/// entries. Deterministic (`BTreeMap` keyed by `AssetId`).
#[must_use]
pub fn measure_ctes_on_connection(
    conn: &Connection,
    protocol: &str,
    sql_by_step: &BTreeMap<StepId, String>,
) -> BTreeMap<AssetId, CteMeasurement> {
    let mut out = BTreeMap::new();
    for probe in cte_probes(protocol, sql_by_step) {
        let Some(columns) = describe_probe(conn, &probe.query) else {
            continue;
        };
        let estimated_rows = explain_probe_estimated_rows(conn, &probe.query);
        let measurement = CteMeasurement {
            columns,
            estimated_rows,
        };
        if !measurement.is_empty() {
            out.entry(probe.node_id).or_insert(measurement);
        }
    }
    out
}

/// Open `db_path` in strictly read-only sandboxed mode and measure resolvable
/// CTEs in `sql_by_step`, honouring `stop` cancellation and `deadline` via
/// DuckDB's `InterruptHandle`.
///
/// # Errors
/// Returns an error string when `db_path` cannot be opened read-only or its
/// read-only sandbox configuration cannot be applied.
pub fn measure_ctes_in_db_cancellable(
    db_path: &Path,
    protocol_dir: Option<&Path>,
    protocol: &str,
    sql_by_step: &BTreeMap<StepId, String>,
    stop: Option<&Arc<AtomicBool>>,
    deadline: Duration,
) -> Result<CteMeasureOutcome, String> {
    if sql_by_step.is_empty() {
        return Ok(CteMeasureOutcome::Completed(BTreeMap::new()));
    }
    if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
        return Ok(CteMeasureOutcome::Stopped);
    }
    let started = Instant::now();
    let config = Config::default()
        .access_mode(AccessMode::ReadOnly)
        .map_err(|e| format!("failed to configure read-only DuckDB access: {e}"))?;
    let conn = Connection::open_with_flags(db_path, config)
        .map_err(|e| format!("failed to open {} read-only: {e}", db_path.display()))?;
    let canonical_base = harden_readonly_connection(&conn, protocol_dir)?;
    let remaining = deadline.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Ok(CteMeasureOutcome::TimedOut);
    }
    let watchdog = ProbeWatchdog::start(&conn, remaining, stop.map(Arc::clone));
    let mut out = BTreeMap::new();
    for probe in cte_probes(protocol, sql_by_step) {
        if stop.is_some_and(|s| s.load(Ordering::SeqCst))
            || watchdog.fired_reason() == FIRED_BY_STOP
        {
            return Ok(CteMeasureOutcome::Stopped);
        }
        if started.elapsed() >= deadline || watchdog.fired_reason() == FIRED_BY_DEADLINE {
            return Ok(CteMeasureOutcome::TimedOut);
        }
        let query = match canonical_base.as_deref() {
            Some(base) => rewrite_relative_readers(&probe.query, base),
            None => probe.query,
        };
        let Some(columns) = describe_probe(&conn, &query) else {
            if watchdog.fired_reason() == FIRED_BY_STOP
                || stop.is_some_and(|s| s.load(Ordering::SeqCst))
            {
                return Ok(CteMeasureOutcome::Stopped);
            }
            if watchdog.fired_reason() == FIRED_BY_DEADLINE {
                return Ok(CteMeasureOutcome::TimedOut);
            }
            continue;
        };
        if stop.is_some_and(|s| s.load(Ordering::SeqCst))
            || watchdog.fired_reason() == FIRED_BY_STOP
        {
            return Ok(CteMeasureOutcome::Stopped);
        }
        if started.elapsed() >= deadline || watchdog.fired_reason() == FIRED_BY_DEADLINE {
            return Ok(CteMeasureOutcome::TimedOut);
        }
        let estimated_rows = explain_probe_estimated_rows(&conn, &query);
        if watchdog.fired_reason() == FIRED_BY_STOP
            || stop.is_some_and(|s| s.load(Ordering::SeqCst))
        {
            return Ok(CteMeasureOutcome::Stopped);
        }
        if watchdog.fired_reason() == FIRED_BY_DEADLINE {
            return Ok(CteMeasureOutcome::TimedOut);
        }
        let measurement = CteMeasurement {
            columns,
            estimated_rows,
        };
        if !measurement.is_empty() {
            out.entry(probe.node_id).or_insert(measurement);
        }
    }
    Ok(CteMeasureOutcome::Completed(out))
}

/// Open `db_path` in strictly read-only sandboxed mode, confining local file
/// reads to `protocol_dir`, and measure resolvable CTEs in `sql_by_step` within
/// [`DEFAULT_CTE_MEASURE_DEADLINE`].
///
/// # Errors
/// Returns an error string when `db_path` cannot be opened read-only or its
/// read-only sandbox configuration cannot be applied.
pub fn measure_ctes_in_db(
    db_path: &Path,
    protocol_dir: Option<&Path>,
    protocol: &str,
    sql_by_step: &BTreeMap<StepId, String>,
) -> Result<BTreeMap<AssetId, CteMeasurement>, String> {
    match measure_ctes_in_db_cancellable(
        db_path,
        protocol_dir,
        protocol,
        sql_by_step,
        None,
        DEFAULT_CTE_MEASURE_DEADLINE,
    )? {
        CteMeasureOutcome::Completed(map) => Ok(map),
        CteMeasureOutcome::Stopped | CteMeasureOutcome::TimedOut => Ok(BTreeMap::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cte_probes_preserve_declaration_order_and_never_inject_materialized() {
        let mut sql_by_step = BTreeMap::new();
        sql_by_step.insert(
            "summary".to_string(),
            "CREATE OR REPLACE TABLE summary AS \
             WITH filtered AS (SELECT id, amount FROM raw_orders WHERE amount > 10), \
                  rollup AS (SELECT count(*) AS n, sum(amount) AS total FROM filtered) \
             SELECT * FROM rollup;"
                .to_string(),
        );
        let probes = cte_probes("orders", &sql_by_step);
        assert_eq!(probes.len(), 2);
        assert_eq!(probes[0].node_id, "cte.orders.summary#filtered");
        assert_eq!(probes[1].node_id, "cte.orders.summary#rollup");
        assert!(probes[0].query.starts_with("WITH filtered AS ("));
        assert!(probes[0].query.ends_with("SELECT * FROM \"filtered\""));
        assert!(probes[1].query.contains("filtered AS ("));
        assert!(probes[1].query.contains("rollup AS ("));
        assert!(probes[1].query.ends_with("SELECT * FROM \"rollup\""));
        for probe in &probes {
            assert!(
                !probe.query.to_ascii_uppercase().contains("MATERIALIZED"),
                "probe must never inject AS MATERIALIZED: {}",
                probe.query
            );
        }
    }

    #[test]
    fn rewrite_relative_readers_handles_positional_lists_and_named_args() {
        let base = Path::new("/tmp/proto");
        let sql = "WITH a AS (SELECT * FROM read_parquet('build/in.parquet')), \
                   b AS (SELECT * FROM read_csv('/abs/x.csv')), \
                   c AS (SELECT * FROM read_parquet('https://example.com/r.parquet')), \
                   d AS (SELECT * FROM read_parquet(['build/a.parquet', 'build/b.parquet'])), \
                   e AS (SELECT * FROM read_csv(delim = ',', path => 'build/c.csv')), \
                   f AS (SELECT * FROM read_parquet(path_or_paths := ['build/d.parquet', '/abs/e.parquet'])), \
                   g AS (SELECT * FROM read_parquet(['build/' || 'items.parquet', 'build/f.parquet'])), \
                   h AS (SELECT * FROM read_parquet([concat('build/', 'items.parquet')])) \
                   SELECT * FROM a";
        let rewritten = rewrite_relative_readers(sql, base);
        assert!(rewritten.contains("read_parquet('/tmp/proto/build/in.parquet')"));
        assert!(rewritten.contains("read_csv('/abs/x.csv')"));
        assert!(rewritten.contains("read_parquet('https://example.com/r.parquet')"));
        assert!(rewritten.contains(
            "read_parquet(['/tmp/proto/build/a.parquet', '/tmp/proto/build/b.parquet'])"
        ));
        assert!(rewritten.contains("read_csv(delim = ',', path => '/tmp/proto/build/c.csv')"));
        assert!(rewritten.contains(
            "read_parquet(path_or_paths := ['/tmp/proto/build/d.parquet', '/abs/e.parquet'])"
        ));
        assert!(rewritten
            .contains("read_parquet(['build/' || 'items.parquet', '/tmp/proto/build/f.parquet'])"));
        assert!(rewritten.contains("read_parquet([concat('build/', 'items.parquet')])"));
    }

    #[test]
    fn parse_explain_json_reads_string_and_number_and_empty_result() {
        let str_json =
            r#"[{"name":"PROJECTION","children":[],"extra_info":{"Estimated Cardinality":"42"}}]"#;
        assert_eq!(parse_explain_json_cardinality(str_json), Some(42));

        let num_json =
            r#"[{"name":"PROJECTION","children":[],"extra_info":{"Estimated Cardinality":7}}]"#;
        assert_eq!(parse_explain_json_cardinality(num_json), Some(7));

        let empty_json = r#"[{"name":"EMPTY_RESULT","children":[],"extra_info":{}}]"#;
        assert_eq!(parse_explain_json_cardinality(empty_json), Some(0));

        let missing_json = r#"[{"name":"CTE","children":[],"extra_info":{"CTE Name":"a"}}]"#;
        assert_eq!(parse_explain_json_cardinality(missing_json), None);
    }

    #[test]
    fn formatting_labels_distinguish_estimates_and_singular_plural() {
        assert_eq!(format_estimated_rows(0), "~0 rows (est.)");
        assert_eq!(format_estimated_rows(1), "~1 row (est.)");
        assert_eq!(format_estimated_rows(12345), "~12,345 rows (est.)");

        let one = CteMeasurement {
            columns: vec![CteColumn {
                name: "id".to_string(),
                data_type: "BIGINT".to_string(),
            }],
            estimated_rows: Some(1),
        };
        assert_eq!(one.schema_chip_label().as_deref(), Some("1 col"));
        assert_eq!(one.estimated_rows_label().as_deref(), Some("~1 row (est.)"));

        let empty = CteMeasurement::default();
        assert!(empty.is_empty());
        assert_eq!(empty.schema_chip_label(), None);
        assert_eq!(empty.estimated_rows_label(), None);
    }
}
