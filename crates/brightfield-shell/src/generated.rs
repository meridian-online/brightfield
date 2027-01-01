//! The steps arc generates, recognised from the model arc wrote, and the names
//! brightfield gives new ones.
//!
//! `arc operation record` writes a `filter-rows` or `sort-rows` step as a model
//! that opens with a `-- generated:` header and then follows a fixed template.
//! This module reads that template back, so a folder holding a data-file load
//! and steps arc generated opens as the chain it is. It is a parser of the
//! template and not a call to `arc sql recognise`, because opening must not
//! start the runner once per step, and because the open check must also match
//! the step's own name on the `CREATE` line, which that command does not see.
//! `parses_a_model_arc_actually_wrote` holds the parser to what arc writes.
//!
//! A `filter-rows` or `sort-rows` model that carries the header but departs
//! from the template (a hand edit under the header, a different table in the
//! `CREATE`) is refused with a message naming the step: brightfield will not
//! show a step as a condition or an order when its text says something else.
//! Another operation's model is checked for the table it makes and for no
//! more, since its preview runs the model as it is written.
//!
//! **A step of another operation is read by its header and the table it
//! makes** ([`parse_any_generated`]). arc writes one template per operation,
//! and some are several statements, so brightfield does not read each back
//! into its values. It reads the operation's long name and the tables the step
//! reads from the header, checks that the model makes the step's own table,
//! and keeps the model as written. The preview then runs that model
//! ([`brightfield_engine::PreviewOp::Model`]), so the rows shown are the ones
//! arc's SQL makes and not brightfield's reading of it.
//!
//! **What opens this way**: a folder whose first step is a data-file load and
//! whose other steps are each a step arc generated for an operation, or a
//! SQL step in the shape `arc sql record` writes ([`parse_sql_step`]): a
//! first line `CREATE OR REPLACE TABLE "<step>" AS` and then one query that
//! reads rows. Each step reads only tables the load or an earlier step makes.
//! It opens as a Protocol with its steps laid out and starts no run; each
//! step after the load reads *not run* until a run's record says otherwise,
//! and its grid shows a labelled first-page preview (see
//! [`crate::data_grid::PREVIEW_LABEL`]). A folder with no step of either
//! shape after the load is a hand-written Protocol, and is refused on open as
//! it was before generated steps opened, unless the offline variable is set.
//! A folder that mixes such steps with other steps after the load is refused
//! with a message naming the step that does not match.
//!
//! **Parsing a model yields the operation, the table it is on, and its
//! argument.** The open check reads all three, and the grid reads a
//! `sort-rows` step's order from it, because a table built with `ORDER BY`
//! keeps no order DuckDB promises on read.
//!
//! **New steps are named by their effect** ([`step_name_for`]):
//! `<table>_filtered_by_<column>` or `<table>_sorted_by_<column>`, where the
//! table is the one the data came from. A filter is named by the column its
//! condition names, found by DuckDB's parse rather than by the cell the cursor
//! started on, when it names exactly one; a sort is named by the first column
//! of its order. Otherwise the name is `<table>_filtered` or `<table>_sorted`.
//! Both parts are slugged, so the name passes arc's
//! step-name check, and a name already taken gets `_2`, `_3` and so on before
//! arc is asked, so a recording is not refused on its name.
//!
//! A step made from typed SQL is named the same way by [`sql_step_name_for`]:
//! `<table>_sql_by_<column>` when the statement turns on one column, otherwise
//! `<table>_sql`, with the same slug and the same suffixing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::one_step::{data_file_of_load, table_name, MODEL_PATH};

/// The line arc opens a generated model with.
pub(crate) const HEADER: &str = "-- generated:";

/// The optional one-line JSON record arc writes directly beneath [`HEADER`].
const OPERATION_RECORD: &str = "-- operation:";

/// The operations whose generated steps brightfield can read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownOperation {
    FilterRows,
    SortRows,
}

impl KnownOperation {
    /// The operation's long name, as arc prints it and writes it in the header.
    #[must_use]
    pub fn long_name(&self) -> &'static str {
        match self {
            Self::FilterRows => "filter-rows",
            Self::SortRows => "sort-rows",
        }
    }

    /// What the operation does, as a title says it.
    #[must_use]
    pub fn title(&self) -> &'static str {
        match self {
            Self::FilterRows => "Filter rows",
            Self::SortRows => "Sort rows",
        }
    }

    /// The word a step's name carries for what it does.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::FilterRows => "filtered",
            Self::SortRows => "sorted",
        }
    }

    /// The key of the one argument the operation takes.
    #[must_use]
    pub fn argument_key(&self) -> &'static str {
        match self {
            Self::FilterRows => "where",
            Self::SortRows => "order_by",
        }
    }

    /// The operation a header's long name says, when brightfield reads it.
    #[must_use]
    pub fn from_long_name(name: &str) -> Option<Self> {
        match name {
            "filter-rows" => Some(Self::FilterRows),
            "sort-rows" => Some(Self::SortRows),
            _ => None,
        }
    }

    /// The clause keyword arc writes before the argument.
    fn clause(self) -> &'static str {
        match self {
            Self::FilterRows => "WHERE ",
            Self::SortRows => "ORDER BY ",
        }
    }
}

/// How seriously a failing `check:` step is taken, matching arc's `severity:`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckSeverity {
    /// Returning any row fails the check and stops the run (arc's default).
    #[default]
    Error,
    /// Returning any row warns and lets the run carry on.
    Warn,
}

impl CheckSeverity {
    /// arc's YAML spelling for this severity.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
        }
    }

    /// Display label in the check form.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warn => "Warn",
        }
    }

    /// Convert arc's manifest severity enum (`None` means arc's default `error`).
    #[must_use]
    pub fn from_arc(severity: Option<arc::spec::Severity>) -> Self {
        match severity {
            Some(arc::spec::Severity::Warn) => Self::Warn,
            Some(arc::spec::Severity::Error) | None => Self::Error,
        }
    }
}

/// What a step does to make its table: an operation arc generated, a SQL
/// statement, a `check:` step returning failing rows, an `op:` operator step,
/// or a `command:` step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepEffect {
    /// A `filter-rows` or `sort-rows` arc generated, on the one table it reads.
    Operation(KnownOperation),
    /// A step arc generated for another operation, by its long name. Its
    /// argument is the model as arc wrote it.
    Generated(String),
    /// A statement, which reads the tables it names.
    Sql,
    /// A `check:` step: one query returning the rows that break a rule, making no table.
    Check {
        /// One line saying what goes wrong if the check fails.
        risk: String,
        /// `error` or `warn`.
        severity: CheckSeverity,
    },
    /// An `op:` operator step: executes on Run rather than in a live DuckDB preview.
    Operator {
        /// Operator reference as written in `op:` (for example `"parquet_export@1"`).
        op_ref: String,
        /// Table name produced by the operator, when it writes a table relation.
        produces_table: Option<String>,
    },
    /// A `command:` step: a line of shell arc runs when the Protocol does. No
    /// preview runs it, and it makes no table a later step's preview reads.
    Command,
}

/// One step after the load: one arc generated, as its model says, or one made
/// from typed SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedStep {
    /// The step's name, which is also the table it makes.
    pub name: String,
    pub effect: StepEffect,
    /// The table the step is on: the first it reads, and empty when it reads
    /// no table.
    pub on: String,
    /// Each table the step reads, in order: a filter's or a sort's one table,
    /// the tables another operation's header lists, or those a statement names.
    pub reads: Vec<String>,
    /// A `filter-rows` condition or a `sort-rows` ordering, another
    /// operation's whole model, or a statement, as written.
    pub argument: String,
    /// DuckDB extensions declared on this step (`step.extensions` in
    /// `arcform.yaml` or from [`crate::operation_ui::draft::DraftModel`]).
    pub extensions: Vec<String>,
}

/// A folder holding a data-file load and then steps arc generated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedProtocol {
    /// The data file the load reads.
    pub data: PathBuf,
    pub dir: PathBuf,
    /// The table the load makes.
    pub root_table: String,
    /// The generated steps, in manifest order.
    pub steps: Vec<GeneratedStep>,
    /// DuckDB extensions declared on the load step (or pre-existing own-files
    /// steps), if any.
    pub load_extensions: Vec<String>,
    /// Top-level `extensions:` SHA-256 pins from `arcform.yaml`.
    pub extension_pins: crate::extensions_ensure::ExtensionPins,
}

/// `name` as arc writes a quoted identifier.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A table as arc's `FROM` line spells it, bare or double-quoted, read back.
fn unspell_table(spelled: &str) -> Option<String> {
    match spelled.strip_prefix('"') {
        Some(rest) => {
            let inner = rest.strip_suffix('"')?;
            let mut out = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '"' && chars.next() != Some('"') {
                    return None;
                }
                out.push(c);
            }
            Some(out)
        }
        None => {
            let plain = !spelled.is_empty()
                && !spelled.starts_with(|c: char| c.is_ascii_digit())
                && spelled
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_');
            plain.then(|| spelled.to_string())
        }
    }
}

/// Split a table spelling off the front of `text`: a double-quoted name up to
/// its closing quote (a doubled quote inside is part of the name), or a bare
/// name up to the first space. Gives the spelling and what follows it.
fn split_spelling(text: &str) -> Option<(&str, &str)> {
    if !text.starts_with('"') {
        return Some(text.split_at(text.find(' ').unwrap_or(text.len())));
    }
    let bytes = text.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if bytes.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            return Some(text.split_at(i + 1));
        }
        i += 1;
    }
    None
}

/// Read the model arc wrote for the step `step_name`.
///
/// # Errors
///
/// A message naming the step and the first point where the text departs from
/// arc's template.
pub fn parse_generated(step_name: &str, model_sql: &str) -> Result<GeneratedStep, String> {
    let refuse = |what: &str| {
        Err(format!(
            "step {step_name:?} carries the generated header but {what}"
        ))
    };
    let model_sql = model_sql.replace("\r\n", "\n");
    let text = model_sql.strip_suffix('\n').unwrap_or(&model_sql);
    let (header, after_header) = text.split_once('\n').unwrap_or((text, ""));
    let Some(said) = header.strip_prefix(HEADER) else {
        return Err(format!(
            "step {step_name:?} is not a generated step: its model does not open with `{HEADER}`"
        ));
    };
    let said = said.trim();
    let (long, tables) = match said.split_once(" on ") {
        Some((long, tables)) => (long, Some(tables)),
        None => (said, None),
    };
    let is_long_name = !long.is_empty()
        && long
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !is_long_name {
        return refuse("its header does not say `<operation> on <table>`");
    }
    let Some(operation) = KnownOperation::from_long_name(long) else {
        // arc lists the tables a step reads after ` on `, a comma and a space
        // between them, and writes no table for an operation that reads no table.
        let tables: Vec<String> = tables
            .map(|t| t.split(", ").map(str::to_string).collect())
            .unwrap_or_default();
        return parse_any_generated(step_name, long, &tables, &model_sql);
    };
    let Some(on) = tables else {
        return refuse("its header does not say `<operation> on <table>`");
    };
    // arc writes a one-line `-- operation: <json>` record directly under the
    // generated header; older models carry no record line.
    let body = match after_header.split_once('\n') {
        Some((line, rest)) if line.starts_with(OPERATION_RECORD) => rest,
        None if after_header.starts_with(OPERATION_RECORD) => "",
        _ => after_header,
    };
    let mut lines = body.splitn(4, '\n');
    let want_create = format!("CREATE OR REPLACE TABLE {} AS", quoted(step_name));
    if lines.next() != Some(want_create.as_str()) {
        return refuse(&format!("its CREATE line is not `{want_create}`"));
    }
    if lines.next() != Some("SELECT *") {
        return refuse("its SELECT line is not `SELECT *`");
    }
    let from = lines.next().unwrap_or("");
    let Some(spelled) = from.strip_prefix("FROM ") else {
        return refuse("its FROM line is not `FROM <table>`");
    };
    if unspell_table(spelled).as_deref() != Some(on) {
        return refuse(&format!("it reads {spelled} where its header says {on:?}"));
    }
    let rest = lines.next().unwrap_or("");
    let Some(tail) = rest.strip_prefix(operation.clause()) else {
        return refuse(&format!(
            "its clause does not open with `{}`",
            operation.clause().trim_end()
        ));
    };
    let Some(argument) = tail.trim_end().strip_suffix(';') else {
        return refuse("its statement does not end with `;`");
    };
    if argument.trim().is_empty() {
        return refuse("its clause is empty");
    }
    // DuckDB ignores an empty statement after the last, so `x;;` and `x; -- n`
    // count as one on their own. Each argument is therefore probed in the form
    // the engine later reads it in: a condition inside `(\n…\n)`, as the
    // engine's filtered read wraps it, and an order followed by `\n, 1`, as the
    // window read follows it with its tie-break columns. A `;` left in either
    // then cuts the probe short and fails to parse, and the probe adds no
    // operand an unfinished clause (`BETWEEN 1`) could take as its own.
    let statements = match operation {
        KnownOperation::FilterRows => {
            brightfield_engine::condition_statement_count(&format!("(\n{argument}\n)"))
        }
        KnownOperation::SortRows => {
            brightfield_engine::order_statement_count(&format!("{argument}\n, 1"))
        }
    };
    match statements {
        Ok(1) => {}
        Ok(n) => return refuse(&format!("its clause reads as {n} statements, not one")),
        Err(e) => return refuse(&format!("DuckDB cannot read its clause: {e}")),
    }
    // The probe above judges the argument in the engine's form; this judges
    // the statement the model is, as arc wrote it. A clause can parse as one
    // statement and still turn the model into something else, such as a
    // `UNION` that returns the table twice, or close the engine's parenthesis
    // and open another (`1) OR (1`), so the whole query must read as a plain
    // `SELECT *` from `on` with the one clause the operation writes and no
    // other, as
    // `a_clause_that_turns_the_query_into_something_else_is_refused` reads.
    let query = format!(
        "SELECT *\nFROM {spelled}\n{}{argument}\n",
        operation.clause()
    );
    let shape = match brightfield_engine::plain_select(&query) {
        Ok(shape) => shape,
        Err(e) => return refuse(&format!("its query is not a plain `SELECT *`: {e}")),
    };
    if shape.table != on {
        return refuse(&format!("its query reads {:?}, not {on:?}", shape.table));
    }
    let clause_only = match operation {
        KnownOperation::FilterRows => shape.has_where && shape.modifiers.is_empty(),
        KnownOperation::SortRows => !shape.has_where && shape.modifiers == ["ORDER_MODIFIER"],
    };
    if !clause_only {
        return refuse(&format!(
            "its query carries more than its `{}` clause",
            operation.clause().trim_end()
        ));
    }
    Ok(GeneratedStep {
        name: step_name.to_string(),
        effect: StepEffect::Operation(operation),
        on: on.to_string(),
        reads: vec![on.to_string()],
        argument: argument.to_string(),
        extensions: Vec::new(),
    })
}

/// Read the model arc generated for the step `step_name` by the operation
/// `long_name`, which is neither `filter-rows` nor `sort-rows`, reading
/// `tables` as its header lists them.
///
/// The model is kept as written and is not read back into the operation's
/// values. What is checked is that it makes the step's own table: after the
/// header, arc's optional `-- operation:` record line, optional `LOAD`
/// statements, and an optional exact `SET geometry_always_xy = true;` line
/// (while other `SET` statements are refused,
/// `parse_generated_accepts_geometry_always_xy_and_refuses_other_set`), the
/// model opens with `CREATE OR REPLACE TABLE "<step_name>" AS`,
/// `BEGIN TRANSACTION;` (with optional pre-checks ahead of the `CREATE`, as
/// `patch-rows` and `encode-column` write), `SET VARIABLE …` (as
/// `promote-headers` and `read-html-table` write), or a `SELECT CASE WHEN …;`
/// guard ahead of `BEGIN TRANSACTION;` or `CREATE` (as `read-google-sheet`,
/// `overlay-geometry`, `geocode-address`, `join-spatial`, `classify-text`, and
/// `search-text` write, with `search-text`'s own temporary FTS scratch table
/// and `PRAGMA create_fts_index` ahead of its transaction), and its sole
/// `CREATE OR REPLACE TABLE` line makes `step_name`
/// (`parse_any_generated_accepts_set_variable_and_guarded_transactions`,
/// `parse_generated_reads_the_google_sheet_and_html_table_models_arc_writes`,
/// `parse_generated_reads_the_text_and_vector_models_arc_writes`,
/// `parse_generated_accepts_geometry_always_xy_and_refuses_other_set`).
/// The step reads `tables`, and is on the first of them, or on no table for an
/// operation that reads no table.
///
/// A step that writes a file ([`is_sink_model`]) makes no table and is read
/// as it stands.
///
/// # Errors
///
/// A message naming the step, when the model does not make its table there
/// (`a_generated_model_edited_away_from_its_step_is_refused_naming_it` in
/// `tests/generated_any_operation.rs`).
pub fn parse_any_generated(
    step_name: &str,
    long_name: &str,
    tables: &[String],
    model_sql: &str,
) -> Result<GeneratedStep, String> {
    let model_sql = model_sql.replace("\r\n", "\n");
    let want_create = format!("CREATE OR REPLACE TABLE {} AS", quoted(step_name));
    let want_create_inline = format!("{want_create} ");
    let want_create_def = format!("CREATE OR REPLACE TABLE {} (", quoted(step_name));
    let is_target_create = |line: &str| {
        line == want_create || line.starts_with(&want_create_inline) || line == want_create_def
    };
    let mut lines = model_sql.lines().skip(1);
    let first_sql = match lines.next() {
        Some(line) if line.starts_with(OPERATION_RECORD) => lines.next(),
        other => other,
    };
    let rest: Vec<&str> = lines.collect();
    let all_sql: Vec<&str> = first_sql.into_iter().chain(rest).collect();
    if long_name == "manage-ddl" {
        let first = all_sql.first().copied().unwrap_or("").trim_start();
        let upper = first.to_ascii_uppercase();
        let valid_ddl = [
            "CREATE OR REPLACE TABLE ",
            "CREATE TABLE ",
            "CREATE OR REPLACE VIEW ",
            "CREATE VIEW ",
            "ALTER TABLE ",
            "TRUNCATE TABLE ",
            "DROP TABLE ",
            "DROP VIEW ",
            "CREATE INDEX ",
            "CREATE UNIQUE INDEX ",
            "DROP INDEX ",
        ]
        .iter()
        .any(|prefix| upper.starts_with(prefix));
        let extra_create = all_sql.iter().skip(1).any(|line| {
            line.trim_start()
                .to_ascii_uppercase()
                .starts_with("CREATE ")
        });
        if !valid_ddl || extra_create {
            return Err(format!(
                "step {step_name:?} carries the generated header but its model is not a valid manage-ddl statement"
            ));
        }
        let reads = if !tables.is_empty() {
            tables.to_vec()
        } else {
            operation_record_args(&model_sql)
                .map(|args| manage_ddl_referenced_tables_from_args(&args))
                .unwrap_or_default()
        };
        return Ok(GeneratedStep {
            name: step_name.to_string(),
            effect: StepEffect::Generated(long_name.to_string()),
            on: reads.first().cloned().unwrap_or_default(),
            reads,
            argument: model_sql,
            extensions: Vec::new(),
        });
    }
    if is_sink_model(&model_sql) {
        return Ok(GeneratedStep {
            name: step_name.to_string(),
            effect: StepEffect::Generated(long_name.to_string()),
            on: tables.first().cloned().unwrap_or_default(),
            reads: tables.to_vec(),
            argument: model_sql,
            extensions: Vec::new(),
        });
    }
    let mut idx = 0usize;
    // Skip any leading `LOAD <ext> [FROM <repo>];` statements arc emits at
    // the head of extension-backed operation models.
    while idx < all_sql.len() {
        let trimmed = all_sql[idx].trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        let stmts = brightfield_engine::extensions::statements(trimmed);
        if stmts.len() == 1
            && stmts[0].verb == brightfield_engine::extensions::Verb::Load
            && trimmed.ends_with(';')
        {
            idx += 1;
            continue;
        }
        break;
    }
    // Accept arc's exact `SET geometry_always_xy = true;` line right after
    // `LOAD` lines for earth-surface map steps, while still refusing any other
    // `SET` (outside `SET VARIABLE`).
    if all_sql
        .get(idx)
        .is_some_and(|line| line.trim() == brightfield_engine::GEOMETRY_ALWAYS_XY_LINE)
    {
        idx += 1;
        while idx < all_sql.len() && all_sql[idx].trim().is_empty() {
            idx += 1;
        }
    }
    // Certain operations emit one `SELECT CASE WHEN …;` pre-check ahead of
    // their `CREATE`, `BEGIN TRANSACTION;`, or scratch table (Google Sheets'
    // sign-in guard, and the map and text/search operations' working-column
    // clash guard).
    let allows_leading_precheck = matches!(
        long_name,
        "read-google-sheet"
            | "overlay-geometry"
            | "geocode-address"
            | "join-spatial"
            | "classify-text"
            | "search-text"
    );
    if allows_leading_precheck
        && all_sql
            .get(idx)
            .is_some_and(|line| line.trim_start().starts_with("SELECT CASE WHEN "))
    {
        while idx < all_sql.len() && !all_sql[idx].trim_end().ends_with(';') {
            idx += 1;
        }
        idx += 1;
        while idx < all_sql.len() && all_sql[idx].trim().is_empty() {
            idx += 1;
        }
    }
    let mut makes_it = false;
    if long_name == "search-text" {
        let want_temp = format!(
            "CREATE OR REPLACE TEMP TABLE {} AS",
            quoted(&format!("__arc_search_{step_name}"))
        );
        if all_sql.get(idx).copied() == Some(want_temp.as_str()) {
            while idx < all_sql.len() && !all_sql[idx].trim_end().ends_with(';') {
                idx += 1;
            }
            idx += 1;
            if all_sql
                .get(idx)
                .is_some_and(|line| line.starts_with("PRAGMA create_fts_index("))
            {
                while idx < all_sql.len() && !all_sql[idx].trim_end().ends_with(';') {
                    idx += 1;
                }
                idx += 1;
                if all_sql.get(idx).copied() == Some("BEGIN TRANSACTION;") {
                    idx += 1;
                    if all_sql.get(idx).copied().is_some_and(is_target_create) {
                        makes_it = true;
                        idx += 1;
                    }
                }
            }
        }
    } else if all_sql.get(idx).copied().is_some_and(is_target_create) {
        makes_it = true;
        idx += 1;
    } else if all_sql.get(idx).is_some_and(|line| {
        *line == "BEGIN TRANSACTION;"
            || line.starts_with("SET VARIABLE ")
            || line.starts_with("SELECT setseed(")
    }) {
        let mut saw_begin = false;
        if all_sql[idx] == "BEGIN TRANSACTION;" {
            saw_begin = true;
            idx += 1;
        }
        // Only `SET VARIABLE …;`, `SELECT setseed(…);`, `SELECT CASE WHEN …;`
        // pre-check statements, and at most one `BEGIN TRANSACTION;` (as
        // `apply-model` writes after its `SET VARIABLE`s) may sit ahead of
        // the step's `CREATE OR REPLACE TABLE`.
        while idx < all_sql.len() {
            let trimmed = all_sql[idx].trim();
            if trimmed.is_empty() {
                idx += 1;
                continue;
            }
            if !saw_begin && trimmed == "BEGIN TRANSACTION;" {
                saw_begin = true;
                idx += 1;
                continue;
            }
            if trimmed.starts_with("SET VARIABLE ")
                || trimmed.starts_with("SELECT setseed(")
                || trimmed.starts_with("SELECT CASE WHEN ")
            {
                while idx < all_sql.len() && !all_sql[idx].trim_end().ends_with(';') {
                    idx += 1;
                }
                idx += 1;
                continue;
            }
            if is_target_create(all_sql[idx]) {
                makes_it = true;
                idx += 1;
            }
            break;
        }
    }
    if makes_it {
        let extra_create = all_sql[idx..].iter().any(|line| {
            line.trim_start()
                .to_ascii_uppercase()
                .starts_with("CREATE ")
        });
        if extra_create {
            makes_it = false;
        }
    }
    if !makes_it {
        return Err(format!(
            "step {step_name:?} carries the generated header but its model does not make {step_name:?}"
        ));
    }
    Ok(GeneratedStep {
        name: step_name.to_string(),
        effect: StepEffect::Generated(long_name.to_string()),
        on: tables.first().cloned().unwrap_or_default(),
        reads: tables.to_vec(),
        argument: model_sql,
        extensions: Vec::new(),
    })
}

#[cfg(test)]
thread_local! {
    /// How many times [`parse_sql_step`] ran on this thread.
    static SQL_STEP_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Read the model `arc sql record` wrote for the SQL step `step_name`: an
/// optional single leading `-- brightfield-join:` or
/// `-- brightfield-clean-keys:` comment line, then
/// `CREATE OR REPLACE TABLE "<step_name>" AS`, and then the statement as typed,
/// which must be exactly one query that reads rows
/// ([`brightfield_engine::read_only_statement`]). The step reads the tables
/// [`brightfield_engine::statement_reading`] finds, and its argument is the
/// statement without the final newline arc adds.
///
/// # Errors
///
/// A message naming the step, when the `CREATE` line is not that line, or the
/// statement is not one query that reads rows.
pub fn parse_sql_step(step_name: &str, model_sql: &str) -> Result<GeneratedStep, String> {
    #[cfg(test)]
    SQL_STEP_PARSES.with(|n| n.set(n.get() + 1));
    let refuse = |what: &str| Err(format!("step {step_name:?} is not a SQL step: {what}"));
    let model_sql = model_sql.replace("\r\n", "\n");
    let body = match model_sql.split_once('\n') {
        Some((line, rest))
            if line.starts_with(crate::join_sql::BRIGHTFIELD_JOIN_HEADER)
                || line.starts_with(crate::join_sql::BRIGHTFIELD_CLEAN_KEYS_HEADER) =>
        {
            rest
        }
        _ => model_sql.as_str(),
    };
    let want_create = format!("CREATE OR REPLACE TABLE {} AS", quoted(step_name));
    let Some((first, rest)) = body.split_once('\n') else {
        return refuse(&format!("its model is not `{want_create}` and a statement"));
    };
    if first != want_create {
        return refuse(&format!("its first line is not `{want_create}`"));
    }
    let statement = rest.strip_suffix('\n').unwrap_or(rest);
    if let Err(e) = brightfield_engine::read_only_statement(statement) {
        return refuse(&e);
    }
    let reads = match brightfield_engine::statement_reading(statement) {
        Ok(reading) => reading.tables,
        Err(e) => return refuse(&e),
    };
    Ok(GeneratedStep {
        name: step_name.to_string(),
        effect: StepEffect::Sql,
        on: reads.first().cloned().unwrap_or_default(),
        reads,
        argument: statement.to_string(),
        extensions: Vec::new(),
    })
}

/// Read a `check:` step's SQL file: one read-only query returning the rows that
/// break the check's rule, with its `risk:` and `severity:` from the manifest.
///
/// # Errors
///
/// A message naming the step when the step lacks a non-empty single-line `risk:`
/// or its file is not one read-only query.
pub fn parse_check_step(
    step: &brightfield_protocol::Step,
    check_sql: &str,
) -> Result<GeneratedStep, String> {
    let step_name = &step.name;
    let refuse = |what: &str| Err(format!("step {step_name:?} is not a check step: {what}"));
    let risk = step
        .risk
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && !r.contains('\n') && !r.contains('\r'))
        .ok_or_else(|| {
            format!("step {step_name:?} is not a check step: risk must be one non-empty line")
        })?;
    let sql = check_sql.replace("\r\n", "\n");
    let query = sql.strip_suffix('\n').unwrap_or(&sql);
    if let Err(e) = brightfield_engine::read_only_statement(query) {
        return refuse(&e);
    }
    let reads = match brightfield_engine::statement_reading(query) {
        Ok(reading) => reading.tables,
        Err(e) => return refuse(&e),
    };
    Ok(GeneratedStep {
        name: step_name.clone(),
        effect: StepEffect::Check {
            risk: risk.to_string(),
            severity: CheckSeverity::from_arc(step.severity),
        },
        on: reads.first().cloned().unwrap_or_default(),
        reads,
        argument: query.to_string(),
        extensions: step.extensions.clone(),
    })
}

/// Read an `op:` operator step from a manifest into a [`GeneratedStep`],
/// extracting any table reads and produced table from arc's operator roles.
///
/// # Errors
///
/// A message naming the step if it carries no `op:` field.
pub fn parse_operator_step(step: &brightfield_protocol::Step) -> Result<GeneratedStep, String> {
    let op_ref = step
        .op
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("step {:?} is not an operator step", step.name))?;
    let assets = brightfield_protocol::graph::operator_step_assets(op_ref, step.with.as_ref());
    let reads = assets
        .as_ref()
        .map(|a| a.read_tables.clone())
        .unwrap_or_default();
    let produces_table = assets.and_then(|a| a.write_tables.into_iter().next());
    let on = reads.first().cloned().unwrap_or_default();
    Ok(GeneratedStep {
        name: step.name.clone(),
        effect: StepEffect::Operator {
            op_ref: op_ref.to_string(),
            produces_table,
        },
        on,
        reads,
        argument: op_ref.to_string(),
        extensions: step.extensions.clone(),
    })
}

/// The step `name` that runs the line of shell `command`. It reads no table
/// for a preview to load: what a command reads and produces is declared on the
/// step in the Protocol file, and the graph is drawn from that.
#[must_use]
pub fn command_step(name: &str, command: &str) -> GeneratedStep {
    GeneratedStep {
        name: name.to_string(),
        effect: StepEffect::Command,
        on: String::new(),
        reads: Vec::new(),
        argument: command.to_string(),
        extensions: Vec::new(),
    }
}

/// Read a `command:` step from a manifest into a [`GeneratedStep`], so a
/// data-file Protocol that holds one reads back with its other steps.
///
/// # Errors
///
/// A message naming the step if it carries no `command:` field.
pub fn parse_command_step(step: &brightfield_protocol::Step) -> Result<GeneratedStep, String> {
    let command = step
        .command
        .as_deref()
        .ok_or_else(|| format!("step {:?} is not a command step", step.name))?;
    Ok(command_step(&step.name, command))
}

/// Declared `step.extensions` across `load_extensions` and the steps in
/// `steps` whose name appears in `chain` (matched ASCII case-insensitively),
/// deduplicated in order.
#[must_use]
pub fn declared_extensions_for_chain(
    load_extensions: &[String],
    steps: &[GeneratedStep],
    chain: &[(String, brightfield_engine::PreviewOp)],
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |ext: &str| {
        let lower = ext.trim().to_ascii_lowercase();
        if !lower.is_empty() && seen.insert(lower.clone()) {
            out.push(lower);
        }
    };
    for ext in load_extensions {
        push(ext);
    }
    for (chain_name, _) in chain {
        if let Some(step) = steps
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(chain_name))
        {
            for ext in &step.extensions {
                push(ext);
            }
            // The preview of a step that writes a file runs a query of its
            // own, which leaves out the `LOAD`s its model opens with.
            if writes_file(step) {
                for ext in crate::extensions_ensure::sql_loaded_extensions(&step.argument) {
                    push(&ext);
                }
            }
        }
    }
    out
}

/// **The steps a preview of `step` makes**: the steps it reads, and theirs,
/// in manifest order, ending with `step` itself, each with what it does. A
/// step `step` does not read, directly or through another, is left out, so a
/// preview does not run a statement its rows do not come from. `None` when no
/// step is named `step`, in any case.
///
/// A table is matched to the step that makes it without regard to case, as
/// DuckDB resolves a name; the load's table is made by no step here, and ends
/// the walk.
#[must_use]
pub fn preview_chain(
    protocol: &GeneratedProtocol,
    step: &str,
) -> Option<Vec<(String, brightfield_engine::PreviewOp)>> {
    let target = index_of(&protocol.steps, step)?;
    let needed = with_what_they_read(&protocol.steps, [target]);
    Some(chain_of(
        &protocol.root_table,
        &protocol.steps,
        needed,
        Some(&protocol.dir),
    ))
}

/// **The steps a statement reading `tables` is read after**: of `steps`,
/// which follow the load of `root_table`, each that makes a table in
/// `tables`, and the steps those read, and theirs, in the order of `steps`.
/// A step the statement does not read, directly or through another, is left
/// out, so a slow or failing step it has no use for does not hold up or
/// refuse its preview
/// (`a_statement_over_the_loaded_table_previews_past_a_failing_step` in
/// `tests/typed_sql_reads.rs`).
#[must_use]
pub fn preview_chain_reading(
    root_table: &str,
    steps: &[GeneratedStep],
    tables: &[String],
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    let read = tables.iter().filter_map(|t| step_for_table(steps, t));
    chain_of(root_table, steps, with_what_they_read(steps, read), None)
}

/// [`preview_chain_reading`] for a Protocol in the folder `dir`, which a
/// `read-file` step's relative path is read against.
#[must_use]
pub fn preview_chain_reading_in(
    dir: &Path,
    root_table: &str,
    steps: &[GeneratedStep],
    tables: &[String],
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    let read = tables.iter().filter_map(|t| step_for_table(steps, t));
    chain_of(
        root_table,
        steps,
        with_what_they_read(steps, read),
        Some(dir),
    )
}

/// Build the preview chain ending at the displayed step identified by `label`
/// (without pulling later mutating DDL steps that modify `label` downstream),
/// used when profiling a specific table or step already on screen. Returns an
/// empty chain for `root_table` itself.
#[must_use]
pub fn preview_chain_for_display(
    dir: Option<&Path>,
    root_table: &str,
    steps: &[GeneratedStep],
    label: &str,
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    let lower = label.to_lowercase();
    if root_table.to_lowercase() == lower {
        return Vec::new();
    }
    let idx = steps
        .iter()
        .rposition(|s| {
            !matches!(s.effect, StepEffect::Operator { .. } | StepEffect::Command)
                && step_produced_table(s).is_some_and(|t| t.to_lowercase() == lower)
        })
        .or_else(|| {
            steps.iter().rposition(|s| {
                !matches!(
                    s.effect,
                    StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command
                ) && s.name.to_lowercase() == lower
            })
        });
    let Some(idx) = idx else {
        return Vec::new();
    };
    chain_of(root_table, steps, with_what_they_read(steps, [idx]), dir)
}

/// Build the preview chain ending at the exact non-check step named `step_name`
/// (used when the caller already resolved the exact step on screen).
#[must_use]
pub fn preview_chain_for_exact_step(
    dir: Option<&Path>,
    root_table: &str,
    steps: &[GeneratedStep],
    step_name: &str,
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    let lower = step_name.to_lowercase();
    let Some(idx) = steps.iter().rposition(|s| {
        !matches!(
            s.effect,
            StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command
        ) && s.name.to_lowercase() == lower
    }) else {
        return Vec::new();
    };
    chain_of(root_table, steps, with_what_they_read(steps, [idx]), dir)
}

/// The JSON `arguments` object on arc's optional `-- operation:` record line.
pub(crate) fn operation_record_args(
    model: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let record = model
        .lines()
        .nth(1)?
        .trim_start()
        .strip_prefix(OPERATION_RECORD)?
        .trim();
    let parsed: serde_json::Value = serde_json::from_str(record).ok()?;
    parsed.get("arguments")?.as_object().cloned()
}

/// What arc was asked to record for `model`, read from its `-- operation:`
/// line: the operation, the tables it reads and its values, each as the
/// command line takes it. A list is given as JSON, which arc reads back as the
/// list it was. `None` for a model with no such line.
#[must_use]
pub fn recorded_request(model: &str) -> Option<crate::operation::StepRequest> {
    let record = model
        .lines()
        .nth(1)?
        .trim_start()
        .strip_prefix(OPERATION_RECORD)?
        .trim();
    let record: serde_json::Value = serde_json::from_str(record).ok()?;
    let on = record
        .get("on")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let mut reads = Vec::new();
    for (role, tables) in record
        .get("reads")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
    {
        let tables = match tables {
            serde_json::Value::String(table) => vec![table.as_str()],
            serde_json::Value::Array(tables) => tables.iter().filter_map(|t| t.as_str()).collect(),
            _ => Vec::new(),
        };
        for table in tables {
            // The table a step is on is its `table` role, written once.
            if role == "table" && on.as_deref() == Some(table) {
                continue;
            }
            reads.push((role.clone(), table.to_string()));
        }
    }
    let args = record
        .get("arguments")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let text = match value {
                serde_json::Value::Null => return None,
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            Some((key.clone(), text))
        })
        .collect();
    Some(crate::operation::StepRequest {
        long_name: record.get("operation")?.as_str()?.to_string(),
        on,
        reads,
        args,
    })
}

/// Whether `model` is a step that writes a file, a folder or a remote address
/// and makes no table: one `COPY ... TO`, after any `LOAD`, `SET VARIABLE`,
/// `SET <option>`, and read-only `SELECT` guard statements (such as `write-xml`'s
/// working-column guard).
#[must_use]
pub fn is_sink_model(model: &str) -> bool {
    use brightfield_engine::extensions::{statement_kinds, StatementKind};
    // Asked of every step as the window draws, and most models hold no COPY.
    if !model
        .as_bytes()
        .windows(4)
        .any(|word| word.eq_ignore_ascii_case(b"copy"))
    {
        return false;
    }
    let kinds = statement_kinds(model);
    kinds.split_last().is_some_and(|(last, before)| {
        matches!(last, StatementKind::CopyTo(_))
            && before.iter().all(|kind| {
                matches!(
                    kind,
                    StatementKind::Load
                        | StatementKind::SetVariable
                        | StatementKind::SetOption
                        | StatementKind::Select
                )
            })
    })
}

/// Whether `step` is one arc generated that writes a file ([`is_sink_model`]).
#[must_use]
pub fn writes_file(step: &GeneratedStep) -> bool {
    matches!(step.effect, StepEffect::Generated(_)) && is_sink_model(&step.argument)
}

/// What the window says of a command that needs a table to `act` on, such as
/// `chart`, over the step `step`, which writes a file.
#[must_use]
pub fn no_table_to(step: &str, act: &str) -> String {
    format!("{step} writes a file and makes no table to {act}.")
}

/// What a step that writes a file says in place of its rows when its model is
/// no longer the one arc wrote for its record.
pub const SINK_EDITED: &str = "This export step was edited by hand; Run writes its output.";

/// What **Edit step** says of a step that writes a file and was edited by hand:
/// arc will not write over SQL it did not write, so no form opens on it.
pub const SINK_NOT_IN_A_FORM: &str =
    "This step's SQL was edited by hand, so it is changed in the SQL editor and not in a form.";

/// What a step that writes a file says in place of its rows when arc cannot
/// give them: this build holds no operation of its name, or refuses its record.
pub const SINK_UNREAD: &str =
    "Brightfield cannot preview the rows of this export step; Run writes its output.";

/// What arc gives for the operation that `model`, the step `step_name`'s,
/// records on its `-- operation:` line. `Ok(None)` when the model is not, byte
/// for byte, what arc writes for that record, or carries none: it was edited
/// by hand.
///
/// # Errors
///
/// arc's refusal of the record, such as an operation this build does not hold.
pub fn recorded_operation(
    step_name: &str,
    model: &str,
) -> Result<Option<arc::spec::OperationModel>, String> {
    let record = model
        .lines()
        .nth(1)
        .and_then(|line| line.strip_prefix(OPERATION_RECORD))
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok());
    let Some(record) = record else {
        return Ok(None);
    };
    let Some(long_name) = record.get("operation").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    let object = |key: &str| {
        record
            .get(key)
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let built = arc::spec::operation_model(&arc::spec::OperationRequest {
        long_name,
        on: record.get("on").and_then(serde_json::Value::as_str),
        reads: &object("reads"),
        name: step_name,
        arguments: &object("arguments"),
        description: None,
        stage: None,
        group: None,
        tags: &[],
        secrets: &[],
        connection: None,
    })
    .map_err(|e| e.to_string())?;
    Ok((built.model == model).then_some(built))
}

/// The preview of a step that writes `output`, the rows `preview_sql` returns,
/// or [`SINK_UNREAD`] when arc left either out.
#[must_use]
pub fn sink_preview(
    preview_sql: Option<&str>,
    output: Option<&arc::spec::DeclaredOutput>,
) -> brightfield_engine::PreviewOp {
    use arc::spec::OutputKind;
    use brightfield_engine::{PreviewOp, SinkOutputKind};
    let (Some(preview_sql), Some(output)) = (preview_sql, output) else {
        return PreviewOp::NotPreviewed(SINK_UNREAD.to_string());
    };
    let to = &output.path;
    let (output_kind, summary) = match output.kind {
        OutputKind::File => (SinkOutputKind::File, format!("Run writes the file {to}.")),
        OutputKind::Directory => (
            SinkOutputKind::Directory,
            format!("Run writes files into the folder {to}."),
        ),
        OutputKind::Url => (SinkOutputKind::Url, format!("Run writes to {to}.")),
    };
    PreviewOp::Sink {
        preview_sql: preview_sql.to_string(),
        destination: to.clone(),
        output_kind,
        summary,
    }
}

/// How a step that writes a file previews, from what [`recorded_operation`]
/// answered for its model.
#[must_use]
pub fn sink_op_of(
    recorded: Result<Option<arc::spec::OperationModel>, String>,
) -> brightfield_engine::PreviewOp {
    match recorded {
        Ok(Some(built)) => sink_preview(built.preview_sql.as_deref(), built.outputs.first()),
        Ok(None) => brightfield_engine::PreviewOp::NotPreviewed(SINK_EDITED.to_string()),
        Err(_) => brightfield_engine::PreviewOp::NotPreviewed(SINK_UNREAD.to_string()),
    }
}

/// How many answers of [`sink_op`] are kept.
const SINK_OPS_KEPT: usize = 32;

/// How the step `step_name`, whose `model` writes a file, previews.
///
/// arc opens a database in memory to answer, and the window asks for a step's
/// preview on every frame, so the last few answers are kept by the name and
/// the model, which are all arc is given.
fn sink_op(step_name: &str, model: &str) -> brightfield_engine::PreviewOp {
    type Kept = std::collections::VecDeque<(String, String, brightfield_engine::PreviewOp)>;
    static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(Kept::new());
    let kept = || {
        KEPT.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some((_, _, op)) = kept()
        .iter()
        .find(|(name, text, _)| name == step_name && text == model)
    {
        return op.clone();
    }
    let op = sink_op_of(recorded_operation(step_name, model));
    let mut kept = kept();
    kept.push_back((step_name.to_string(), model.to_string(), op.clone()));
    while kept.len() > SINK_OPS_KEPT {
        kept.pop_front();
    }
    op
}

/// Cached destination path/URI and [`brightfield_engine::SinkOutputKind`] for a
/// generated file-writing step, reusing [`sink_op`]'s `(step_name, model)`
/// cache so UI repaints do not re-run `arc::spec::operation_model`.
pub(crate) fn sink_destination(
    step_name: &str,
    model: &str,
) -> Option<(String, brightfield_engine::SinkOutputKind)> {
    match sink_op(step_name, model) {
        brightfield_engine::PreviewOp::Sink {
            destination,
            output_kind,
            ..
        } => Some((destination, output_kind)),
        _ => None,
    }
}

/// Table or view name produced by `step`, or `None` for checks, steps that
/// write a file, and non-producing `manage-ddl` actions (`drop_table`, `drop_view`,
/// `create_index`, `drop_index`, non-rename `alter_table`, `truncate_table`).
#[must_use]
pub fn step_produced_table(step: &GeneratedStep) -> Option<String> {
    match &step.effect {
        StepEffect::Check { .. } | StepEffect::Command => None,
        StepEffect::Operator { produces_table, .. } => produces_table.clone(),
        StepEffect::Generated(long) if long == "manage-ddl" => {
            manage_ddl_produced_table(&step.name, &step.argument)
        }
        _ if writes_file(step) => None,
        _ => Some(step.name.clone()),
    }
}

/// Table or view whose rows `step`'s grid displays: `inspect` for `manage-ddl`
/// (the created, renamed, altered, or truncated relation, or `None` for
/// `drop_*` and `*_index` steps that display a calm Run summary), `None` for
/// checks, operator steps (which execute on Run rather than in preview) and
/// steps that write a file (whose rows are a query's and no table's),
/// and `Some(step.name)` otherwise.
#[must_use]
pub fn step_display_table(step: &GeneratedStep) -> Option<String> {
    match &step.effect {
        StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command => None,
        StepEffect::Generated(long) if long == "manage-ddl" => {
            match manage_ddl_op(&step.name, &step.argument) {
                brightfield_engine::PreviewOp::Ddl { inspect, .. } => inspect,
                _ => None,
            }
        }
        _ if writes_file(step) => None,
        _ => Some(step.name.clone()),
    }
}

/// Find the latest non-check, non-operator step in `steps` owning a lowercased
/// graph node `label`. Recorded steps (`!is_typed(s)`) are matched by
/// [`step_produced_table`] first (so a later recorded DDL step that replaces a
/// table wins, matching [`preview_chain_reading`]), then any non-check,
/// non-operator step is matched by `step.name` (pre-save kept steps whose spine
/// node is named after `step.name`, and non-producing DDL steps).
#[must_use]
pub fn find_step_for_label<'a>(
    steps: &'a [GeneratedStep],
    label_lower: &str,
    is_typed: impl Fn(&GeneratedStep) -> bool,
) -> Option<&'a GeneratedStep> {
    steps
        .iter()
        .rfind(|s| {
            !is_typed(s)
                && !matches!(s.effect, StepEffect::Operator { .. } | StepEffect::Command)
                && step_produced_table(s).is_some_and(|t| t.to_lowercase() == label_lower)
        })
        .or_else(|| {
            steps.iter().rfind(|s| {
                !matches!(
                    s.effect,
                    StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command
                ) && s.name.to_lowercase() == label_lower
            })
        })
}

/// A non-empty trimmed string value from `args` under `key`.
fn json_str_arg(args: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Existing table referenced by a `manage-ddl` operation's arguments, matching
/// arcform's record-time table validation (`source` for `create_view`, `target`
/// for `alter_table`, `truncate_table`, `create_index`, `drop_index`, and
/// non-`if_exists` `drop_table`/`drop_view`). Shared by `tables_read` and
/// `parse_any_generated` so drafts and reopened Protocols agree.
pub(crate) fn manage_ddl_referenced_table<'a>(
    get_str: impl Fn(&str) -> Option<&'a str>,
    get_bool: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    match get_str("action") {
        Some("create_view") => get_str("source"),
        Some("alter_table" | "truncate_table" | "create_index" | "drop_index") => get_str("target"),
        Some("drop_table" | "drop_view") if !get_bool("if_exists") => get_str("target"),
        _ => None,
    }
}

/// Existing tables referenced by a `manage-ddl` operation's JSON arguments.
pub(crate) fn manage_ddl_referenced_tables_from_args(
    args: &serde_json::Map<String, serde_json::Value>,
) -> Vec<String> {
    manage_ddl_referenced_table(
        |key| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        },
        |key| {
            args.get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        },
    )
    .map(str::to_string)
    .into_iter()
    .collect()
}

/// The table or view created or renamed-to by a `manage-ddl` step, if any.
fn manage_ddl_produced_table(step_name: &str, model: &str) -> Option<String> {
    if let Some(args) = operation_record_args(model) {
        return match json_str_arg(&args, "action").as_deref() {
            Some("create_table" | "create_view") => {
                Some(json_str_arg(&args, "target").unwrap_or_else(|| step_name.to_string()))
            }
            Some("alter_table")
                if json_str_arg(&args, "alter_action").as_deref() == Some("rename_table") =>
            {
                json_str_arg(&args, "new_name")
            }
            _ => None,
        };
    }
    let first_sql = model
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .unwrap_or("");
    let upper = first_sql.to_ascii_uppercase();
    for prefix in [
        "CREATE OR REPLACE TABLE ",
        "CREATE TABLE IF NOT EXISTS ",
        "CREATE TABLE ",
        "CREATE OR REPLACE VIEW ",
        "CREATE VIEW IF NOT EXISTS ",
        "CREATE VIEW ",
    ] {
        if upper.starts_with(prefix) {
            return Some(
                parse_leading_quoted_ident(&first_sql[prefix.len()..])
                    .map_or_else(|| step_name.to_string(), |(ident, _)| ident),
            );
        }
    }
    if upper.starts_with("ALTER TABLE ") {
        if let Some((_, rest)) = parse_leading_quoted_ident(&first_sql["ALTER TABLE ".len()..]) {
            let rest_trimmed = rest.trim_start();
            if rest_trimmed.to_ascii_uppercase().starts_with("RENAME TO ") {
                return parse_leading_quoted_ident(&rest_trimmed["RENAME TO ".len()..])
                    .map(|(ident, _)| ident);
            }
        }
    }
    None
}

/// Whether a `manage-ddl` step mutates `table` in place (`alter_table` other
/// than `rename_table`, `truncate_table`, or `create_index`), so a later step
/// reading `table` must include this DDL step in its preview chain.
fn manage_ddl_mutates_table(model: &str, table: &str) -> bool {
    if let Some(args) = operation_record_args(model) {
        let Some(target) = json_str_arg(&args, "target") else {
            return false;
        };
        if !target.eq_ignore_ascii_case(table) {
            return false;
        }
        return match json_str_arg(&args, "action").as_deref() {
            Some("alter_table") => {
                json_str_arg(&args, "alter_action").as_deref() != Some("rename_table")
            }
            Some("truncate_table" | "create_index") => true,
            _ => false,
        };
    }
    let first_sql = model
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .unwrap_or("");
    let upper = first_sql.to_ascii_uppercase();
    if upper.starts_with("ALTER TABLE ") {
        if let Some((target, rest)) = parse_leading_quoted_ident(&first_sql["ALTER TABLE ".len()..])
        {
            return target.eq_ignore_ascii_case(table)
                && !rest
                    .trim_start()
                    .to_ascii_uppercase()
                    .starts_with("RENAME TO ");
        }
    }
    if upper.starts_with("TRUNCATE TABLE ") {
        if let Some((target, _)) = parse_leading_quoted_ident(&first_sql["TRUNCATE TABLE ".len()..])
        {
            return target.eq_ignore_ascii_case(table);
        }
    }
    if upper.starts_with("CREATE INDEX ") || upper.starts_with("CREATE UNIQUE INDEX ") {
        if let Some(on_pos) = upper.find(" ON ") {
            if let Some((target, _)) = parse_leading_quoted_ident(&first_sql[on_pos + 4..]) {
                return target.eq_ignore_ascii_case(table);
            }
        }
    }
    false
}

/// Locate the first `<func>('<path>'` literal in `model`, returning the
/// unescaped path, its resolved path against `dir`, and a copy of `model` with
/// any relative path resolved against `dir`.
fn resolve_sql_func_path(
    model: &str,
    func: &str,
    dir: Option<&Path>,
) -> Option<(String, std::path::PathBuf, String)> {
    let needle = format!("{func}('");
    let start = model.find(&needle)? + needle.len();
    let bytes = model.as_bytes();
    let mut i = start;
    let mut spelled = String::new();
    let mut end = None;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                spelled.push('\'');
                i += 2;
                continue;
            }
            end = Some(i);
            break;
        }
        let ch = model[i..].chars().next()?;
        spelled.push(ch);
        i += ch.len_utf8();
    }
    let end = end?;
    let path = Path::new(&spelled);
    let resolved = match dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path.to_path_buf(),
    };
    let escaped = resolved.to_string_lossy().replace('\'', "''");
    let mut rewritten = String::with_capacity(model.len() + escaped.len());
    rewritten.push_str(&model[..start]);
    rewritten.push_str(&escaped);
    rewritten.push_str(&model[end..]);
    Some((spelled, resolved, rewritten))
}

/// How a `read-delimited` step previews: a local non-glob file runs arc's
/// `read_csv` or `read_text` model before external access is shut, held to the
/// preview file-size limit. A URL, glob, or `~` path is left to a Run.
pub(crate) fn read_delimited_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    let Some((spelled, resolved, rewritten)) = resolve_sql_func_path(model, "read_csv", dir)
        .or_else(|| resolve_sql_func_path(model, "read_text", dir))
    else {
        return PreviewOp::NotPreviewed(
            "Brightfield could not find the file this step reads in its model; Run reads it."
                .to_string(),
        );
    };
    let local =
        !spelled.contains("://") && !spelled.contains(['*', '?', '[']) && !spelled.starts_with('~');
    if !local {
        return PreviewOp::NotPreviewed(format!(
            "Brightfield previews a local file for read-delimited; Run reads {spelled}."
        ));
    }
    PreviewOp::ReadDelimited {
        path: resolved,
        model: rewritten,
    }
}

/// How a `list-files` step previews: a local path or glob runs arc's
/// `read_blob` model before external access is shut. A URL or `~` path is left
/// to a Run.
pub(crate) fn list_files_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    let Some((spelled, resolved, rewritten)) = resolve_sql_func_path(model, "read_blob", dir)
    else {
        return PreviewOp::NotPreviewed(
            "Brightfield could not find the path this step lists in its model; Run reads it."
                .to_string(),
        );
    };
    let local = !spelled.contains("://") && !spelled.starts_with('~');
    if !local {
        return PreviewOp::NotPreviewed(format!(
            "Brightfield previews a local path or glob for list-files; Run reads {spelled}."
        ));
    }
    PreviewOp::ListFiles {
        path: resolved,
        model: rewritten,
    }
}

/// How a `read-columnar` step previews: a local file or glob for Parquet, Avro,
/// ORC, or Arrow IPC runs arc's columnar reader (`read_parquet`, `read_avro`,
/// `read_orc`, or `read_arrow`) after pre-lock extension loading and before
/// external access is shut. Delta Lake and Apache Iceberg table scans (whose
/// metadata can reference external paths or URLs), URLs, and `~` paths are left
/// to a Run.
pub(crate) fn read_columnar_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    const FILE_FUNCS: [&str; 4] = ["read_parquet", "read_avro", "read_orc", "read_arrow"];
    if let Some((spelled, resolved, rewritten)) = FILE_FUNCS
        .iter()
        .find_map(|func| resolve_sql_func_path(model, func, dir))
    {
        let local = !spelled.contains("://") && !spelled.starts_with('~');
        if !local {
            return PreviewOp::NotPreviewed(format!(
                "Brightfield previews a local file or glob for read-columnar; Run reads {spelled}."
            ));
        }
        if !spelled.contains(['*', '?', '[']) && resolved.is_dir() {
            return PreviewOp::NotPreviewed(format!(
                "Brightfield previews a local file or glob for read-columnar, not a folder; Run reads {spelled}."
            ));
        }
        return PreviewOp::ReadColumnar {
            path: resolved,
            model: rewritten,
        };
    }
    for (func, label) in [
        ("delta_scan", "Delta Lake"),
        ("iceberg_scan", "Apache Iceberg"),
    ] {
        if let Some((spelled, _, _)) = resolve_sql_func_path(model, func, dir) {
            return PreviewOp::NotPreviewed(format!(
                "Brightfield leaves {label} table scans to Run because their metadata can reference external paths or URLs; Run reads {spelled}."
            ));
        }
    }
    PreviewOp::NotPreviewed(
        "Brightfield could not find the path this step reads in its model; Run reads it."
            .to_string(),
    )
}

/// How a step of one of [`brightfield_engine::LocalReader`]'s operations
/// previews, as [`read_columnar_op`] does for a columnar file: a local file or
/// glob runs arc's model, held to the reader's one table function, after
/// pre-lock extension loading and before external access is shut. A URL, a `~`
/// path, or a folder is left to a Run.
fn local_reader_op(
    reader: brightfield_engine::LocalReader,
    model: &str,
    dir: Option<&Path>,
) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    let long_name = reader.long_name();
    let Some((spelled, resolved, rewritten)) = resolve_sql_func_path(model, reader.function(), dir)
    else {
        return PreviewOp::NotPreviewed(
            "Brightfield could not find the path this step reads in its model; Run reads it."
                .to_string(),
        );
    };
    let local = !spelled.contains("://") && !spelled.starts_with('~');
    if !local {
        return PreviewOp::NotPreviewed(format!(
            "Brightfield previews a local file or glob for {long_name}; Run reads {spelled}."
        ));
    }
    if !spelled.contains(['*', '?', '[']) && resolved.is_dir() {
        return PreviewOp::NotPreviewed(format!(
            "Brightfield previews a local file or glob for {long_name}, not a folder; Run reads {spelled}."
        ));
    }
    PreviewOp::ReadLocal {
        reader,
        path: resolved,
        model: rewritten,
    }
}

/// How a `read-yaml` step previews: a local file or glob runs arc's
/// `read_yaml` model ([`local_reader_op`]).
pub(crate) fn read_yaml_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    local_reader_op(brightfield_engine::LocalReader::Yaml, model, dir)
}

/// How a `read-log` step previews: a local file or glob runs arc's model over
/// `read_text` ([`local_reader_op`]).
pub(crate) fn read_log_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    local_reader_op(brightfield_engine::LocalReader::Log, model, dir)
}

/// How a `read-ods` step previews: a local file or glob runs arc's
/// `read_sheet` model ([`local_reader_op`]).
pub(crate) fn read_ods_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    local_reader_op(brightfield_engine::LocalReader::Ods, model, dir)
}

/// How a `read-xml` step previews: a local file or glob runs arc's `read_xml`
/// model ([`local_reader_op`]).
pub(crate) fn read_xml_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    local_reader_op(brightfield_engine::LocalReader::Xml, model, dir)
}

/// How a `read-elements` step previews: a local file or glob runs arc's
/// `read_text` + `webbed` model ([`local_reader_op`]).
pub(crate) fn read_elements_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    local_reader_op(brightfield_engine::LocalReader::Elements, model, dir)
}

/// How a `read-google-sheet` step previews: it does not. The step reads the
/// sheet's export address, and a preview would ask Google for it at each
/// keystroke, so the read is left to a Run. `dir` is taken so the six readers
/// are called alike; an address has no folder to stand in.
pub(crate) fn read_google_sheet_op(
    model: &str,
    _dir: Option<&Path>,
) -> brightfield_engine::PreviewOp {
    let reads = resolve_sql_func_path(model, "read_csv", None)
        .map_or_else(|| "it".to_string(), |(spelled, _, _)| spelled);
    brightfield_engine::PreviewOp::NotPreviewed(format!(
        "Brightfield does not preview read-google-sheet, which reads the sheet from the web; Run reads {reads}."
    ))
}

/// How a `read-html-table` step previews: it does not. arc's model reads the
/// page into a variable in one statement and makes the table from it in
/// another, which is not the one read of one file the pre-shut preview admits,
/// so the read is left to a Run.
pub(crate) fn read_html_table_op(
    model: &str,
    _dir: Option<&Path>,
) -> brightfield_engine::PreviewOp {
    let reads = resolve_sql_func_path(model, "read_text", None)
        .map_or_else(|| "it".to_string(), |(spelled, _, _)| spelled);
    brightfield_engine::PreviewOp::NotPreviewed(format!(
        "Brightfield does not preview read-html-table; Run reads {reads}."
    ))
}

/// Whether the operation `long_name` reads a file, a folder or an address into
/// its step's table with no table upstream, and previews through
/// [`file_read_op`]. `read-file` is not among them: a draft of it answers in
/// words of its own.
pub(crate) fn is_file_read(long_name: &str) -> bool {
    matches!(
        long_name,
        "read-delimited"
            | "list-files"
            | "read-columnar"
            | "read-elements"
            | "read-yaml"
            | "read-log"
            | "read-ods"
            | "read-google-sheet"
            | "read-xml"
            | "read-html-table"
    )
}

/// How a step of the operation `long_name` previews from its `model`, for an
/// operation [`is_file_read`] names. A draft and a kept or saved step both ask
/// here, so a saved step previews as its draft did. An operation that is no
/// file read runs its model as any generated step does.
pub(crate) fn file_read_op(
    long_name: &str,
    model: &str,
    dir: Option<&Path>,
) -> brightfield_engine::PreviewOp {
    match long_name {
        "read-delimited" => read_delimited_op(model, dir),
        "list-files" => list_files_op(model, dir),
        "read-columnar" => read_columnar_op(model, dir),
        "read-elements" => read_elements_op(model, dir),
        "read-yaml" => read_yaml_op(model, dir),
        "read-log" => read_log_op(model, dir),
        "read-ods" => read_ods_op(model, dir),
        "read-google-sheet" => read_google_sheet_op(model, dir),
        "read-xml" => read_xml_op(model, dir),
        "read-html-table" => read_html_table_op(model, dir),
        _ => brightfield_engine::PreviewOp::Model(model.to_string()),
    }
}

/// Read a double-quoted SQL identifier at the start of `text`, unescaping `""`.
fn parse_leading_quoted_ident(text: &str) -> Option<(String, &str)> {
    let rest = text.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '"' {
            if let Some(&(_, '"')) = chars.peek() {
                chars.next();
                out.push('"');
                continue;
            }
            return Some((out, &rest[idx + 1..]));
        }
        out.push(ch);
    }
    None
}

fn manage_ddl_inspect_and_summary<'a>(
    step_name: &str,
    get_str: impl Fn(&str) -> Option<&'a str>,
) -> (Option<String>, String) {
    match get_str("action") {
        Some("create_table" | "create_view") => (
            Some(get_str("target").unwrap_or(step_name).to_string()),
            "DDL validated; Run creates the relation.".to_string(),
        ),
        Some("alter_table") if get_str("alter_action") == Some("rename_table") => (
            get_str("new_name").map(str::to_string),
            "DDL validated; Run renames the table.".to_string(),
        ),
        Some("alter_table") => (
            get_str("target").map(str::to_string),
            "DDL validated; Run alters the table.".to_string(),
        ),
        Some("truncate_table") => (
            get_str("target").map(str::to_string),
            "DDL validated; Run truncates the table.".to_string(),
        ),
        Some("drop_table") => (None, "DDL validated; Run drops the table.".to_string()),
        Some("drop_view") => (None, "DDL validated; Run drops the view.".to_string()),
        Some("create_index") => (None, "DDL validated; Run creates the index.".to_string()),
        Some("drop_index") => (None, "DDL validated; Run drops the index.".to_string()),
        _ => (None, "DDL validated; Run applies this step.".to_string()),
    }
}

fn manage_ddl_inspect_from_sql(step_name: &str, model: &str) -> (Option<String>, String) {
    let first_sql = model
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .unwrap_or("");
    let upper = first_sql.to_ascii_uppercase();
    for prefix in [
        "CREATE OR REPLACE TABLE ",
        "CREATE TABLE IF NOT EXISTS ",
        "CREATE TABLE ",
        "CREATE OR REPLACE VIEW ",
        "CREATE VIEW IF NOT EXISTS ",
        "CREATE VIEW ",
    ] {
        if upper.starts_with(prefix) {
            let target = parse_leading_quoted_ident(&first_sql[prefix.len()..])
                .map_or_else(|| step_name.to_string(), |(ident, _)| ident);
            return (
                Some(target),
                "DDL validated; Run creates the relation.".to_string(),
            );
        }
    }
    if upper.starts_with("ALTER TABLE ") {
        if let Some((target, rest)) = parse_leading_quoted_ident(&first_sql["ALTER TABLE ".len()..])
        {
            let rest_trimmed = rest.trim_start();
            if rest_trimmed.to_ascii_uppercase().starts_with("RENAME TO ") {
                let renamed = parse_leading_quoted_ident(&rest_trimmed["RENAME TO ".len()..])
                    .map(|(ident, _)| ident);
                return (renamed, "DDL validated; Run renames the table.".to_string());
            }
            return (
                Some(target),
                "DDL validated; Run alters the table.".to_string(),
            );
        }
    }
    if upper.starts_with("TRUNCATE TABLE ") {
        let target = parse_leading_quoted_ident(&first_sql["TRUNCATE TABLE ".len()..])
            .map(|(ident, _)| ident);
        return (
            target,
            "DDL validated; Run truncates the table.".to_string(),
        );
    }
    if upper.starts_with("DROP TABLE ") {
        return (None, "DDL validated; Run drops the table.".to_string());
    }
    if upper.starts_with("DROP VIEW ") {
        return (None, "DDL validated; Run drops the view.".to_string());
    }
    if upper.starts_with("CREATE INDEX ") || upper.starts_with("CREATE UNIQUE INDEX ") {
        return (None, "DDL validated; Run creates the index.".to_string());
    }
    if upper.starts_with("DROP INDEX ") {
        return (None, "DDL validated; Run drops the index.".to_string());
    }
    (
        manage_ddl_produced_table(step_name, model),
        "DDL validated; Run applies this step.".to_string(),
    )
}

/// How a `manage-ddl` step previews: `create_table`, `create_view`,
/// `alter_table`, and `truncate_table` inspect the resulting table or view,
/// while `drop_table`, `drop_view`, `create_index`, and `drop_index` validate
/// in DuckDB and report a calm Run summary.
pub(crate) fn manage_ddl_op(step_name: &str, model: &str) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    let (inspect, summary) = match operation_record_args(model) {
        Some(args) => manage_ddl_inspect_and_summary(step_name, |key| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        }),
        None => manage_ddl_inspect_from_sql(step_name, model),
    };
    PreviewOp::Ddl {
        model: model.to_string(),
        inspect,
        summary,
    }
}

/// [`manage_ddl_op`] for an in-flight draft request (whose preview SQL carries
/// no `-- operation:` record header).
pub(crate) fn manage_ddl_op_for_request(
    step_name: &str,
    request: &crate::operation::StepRequest,
    model: &str,
) -> brightfield_engine::PreviewOp {
    use brightfield_engine::PreviewOp;
    let (inspect, summary) = manage_ddl_inspect_and_summary(step_name, |key| {
        request
            .args
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.trim())
            .filter(|s| !s.is_empty())
    });
    PreviewOp::Ddl {
        model: model.to_string(),
        inspect,
        summary,
    }
}

/// The path a `read-file` model reads: the text between the quotes of its
/// `FROM '<path>';` line, a doubled quote inside read as one.
fn read_file_path(model: &str) -> Option<String> {
    let spelled = model
        .lines()
        .find_map(|line| line.strip_prefix("FROM '"))?
        .trim_end()
        .strip_suffix("';")?;
    Some(spelled.replace("''", "'"))
}

/// **How a `read-file` step previews**: a local CSV, Parquet, or JSON/NDJSON
/// file is loaded as a further root, its path read against `dir` when it is
/// relative ([`brightfield_engine::PreviewOp::ReadFile`]). A URL, a glob or a
/// file of another kind, or a path from the home folder (`~`), is left to a
/// run, and the preview says so: the preview's connection is shut to the
/// network, and the reader for another format is not one the preview loads with.
pub(crate) fn read_file_op(model: &str, dir: Option<&Path>) -> brightfield_engine::PreviewOp {
    use brightfield_engine::{FileReader, PreviewOp};
    let Some(spelled) = read_file_path(model) else {
        return PreviewOp::NotPreviewed(
            "Brightfield could not find the file this step reads in its model; Run reads it."
                .to_string(),
        );
    };
    // A path that opens with `~` is DuckDB's to expand at a run, and is not
    // a path inside the Protocol's folder.
    let local =
        !spelled.contains("://") && !spelled.contains(['*', '?', '[']) && !spelled.starts_with('~');
    let path = Path::new(&spelled);
    match FileReader::for_path(path).filter(|_| local) {
        Some(reader) => PreviewOp::ReadFile {
            path: match dir {
                Some(dir) if path.is_relative() => dir.join(path),
                _ => path.to_path_buf(),
            },
            reader,
        },
        None => PreviewOp::NotPreviewed(format!(
            "Brightfield previews a local CSV, Parquet, or JSON file; Run reads {spelled}."
        )),
    }
}

/// **`chain`, with each file of `roots` it reads loaded as a table ahead of
/// it**: how a table of the Protocol's model the spine picked for an operation,
/// which no step of the chain makes, is there for a preview to read. Each root
/// is a Parquet file Brightfield wrote, loaded from its path as given, so the
/// rules for a path an analyst typed into a `read-file` step ([`read_file_op`])
/// do not apply to it.
///
/// A root is read when `tables`, the tables the read itself names, holds it,
/// or when a step of `chain` reads it, as `steps` says each step does. A root
/// the read does not use is not loaded, so a chain that reads no root is
/// handed back as it came
/// (`a_picked_table_is_loaded_for_the_reads_that_name_it`). A root the chain
/// already makes, or named as `root_table` is, is left out too.
///
/// The engine runs a `where` or an `order by` on the table made just before
/// it, which for the first step of `chain` was `root_table` and would now be
/// the last root. That step is rewritten as the statement over `root_table`
/// that arc's template is, as a step that branches off an earlier table is.
pub(crate) fn with_file_roots(
    root_table: &str,
    steps: &[GeneratedStep],
    mut chain: Vec<(String, brightfield_engine::PreviewOp)>,
    tables: &[String],
    roots: &[(String, PathBuf)],
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    use brightfield_engine::{FileReader, PreviewOp};
    let named = |names: &[String], name: &str| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let mut loaded: Vec<(String, PreviewOp)> = Vec::new();
    for (name, path) in roots {
        let made = name.eq_ignore_ascii_case(root_table)
            || chain
                .iter()
                .any(|(step, _)| step.eq_ignore_ascii_case(name));
        let read = named(tables, name)
            || chain.iter().any(|(step, _)| {
                index_of(steps, step).is_some_and(|at| named(&steps[at].reads, name))
            });
        let held = loaded
            .iter()
            .any(|(held, _)| held.eq_ignore_ascii_case(name));
        if made || !read || held {
            continue;
        }
        loaded.push((
            name.clone(),
            PreviewOp::ReadFile {
                path: path.clone(),
                reader: FileReader::Parquet,
            },
        ));
    }
    if loaded.is_empty() {
        return chain;
    }
    let over_root = |operation: KnownOperation, argument: &str| {
        PreviewOp::Statement(format!(
            "SELECT *\nFROM {}\n{}{argument}\n",
            quoted(root_table),
            operation.clause(),
        ))
    };
    if let Some((_, first)) = chain.first_mut() {
        match first {
            PreviewOp::Where(condition) => {
                *first = over_root(KnownOperation::FilterRows, condition);
            }
            PreviewOp::OrderBy(order) => *first = over_root(KnownOperation::SortRows, order),
            _ => {}
        }
    }
    loaded.extend(chain);
    loaded
}

/// Whether `step` makes or mutates `name_lower` (compared case-insensitively).
fn step_makes_or_mutates(step: &GeneratedStep, name_lower: &str) -> bool {
    if matches!(
        step.effect,
        StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command
    ) {
        return false;
    }
    if matches!(&step.effect, StepEffect::Generated(long) if long == "manage-ddl") {
        if manage_ddl_produced_table(&step.name, &step.argument)
            .is_some_and(|produced| produced.to_lowercase() == name_lower)
        {
            return true;
        }
        return manage_ddl_mutates_table(&step.argument, name_lower);
    }
    step.name.to_lowercase() == name_lower && !writes_file(step)
}

/// The last step index in `steps[..before]` that makes or mutates `name` (in
/// any case), so a step reading a table after an `alter_table`,
/// `truncate_table`, or replacing `create_table` pulls that DDL step (and,
/// through its `reads`, the earlier creator) into the preview chain.
fn last_writer_before(steps: &[GeneratedStep], before: usize, name: &str) -> Option<usize> {
    let lower = name.to_lowercase();
    steps[..before]
        .iter()
        .rposition(|s| step_makes_or_mutates(s, &lower))
}

/// The index of the step a read of the table `table` follows: the last that
/// makes or mutates it, or one of its name. A step that writes a file is
/// never one, since a table that shares its name is another step's.
fn step_for_table(steps: &[GeneratedStep], table: &str) -> Option<usize> {
    last_writer_before(steps, steps.len(), table)
        .or_else(|| index_of(steps, table).filter(|&i| !writes_file(&steps[i])))
}

/// The index of the step of `steps` named `name` (or the last step that makes
/// or mutates `name`), in any case. A `check:` step makes no table and is
/// skipped.
fn index_of(steps: &[GeneratedStep], name: &str) -> Option<usize> {
    let lower = name.to_lowercase();
    steps
        .iter()
        .rposition(|s| {
            !matches!(
                s.effect,
                StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command
            ) && s.name.to_lowercase() == lower
        })
        .or_else(|| last_writer_before(steps, steps.len(), name))
}

/// The indices `from`, and those of each step of `steps` they read, directly
/// or through another.
fn with_what_they_read(
    steps: &[GeneratedStep],
    from: impl IntoIterator<Item = usize>,
) -> BTreeSet<usize> {
    let mut needed = BTreeSet::new();
    let mut todo = Vec::new();
    for i in from {
        if needed.insert(i) {
            todo.push(i);
        }
    }
    while let Some(i) = todo.pop() {
        for read in &steps[i].reads {
            // Walk to the last step before `i` that makes or mutates `read`,
            // so mutating DDL steps (`alter_table`, `truncate_table`) land in
            // the chain ahead of readers.
            if let Some(j) = last_writer_before(steps, i, read) {
                if needed.insert(j) {
                    todo.push(j);
                }
            }
        }
    }
    needed
}

/// The steps of `steps`, which follow the load of `root_table`, at
/// `indices`, in the order given, as a chain the engine previews. `dir` is the
/// Protocol's folder, when it is known.
///
/// The engine runs an operation on the table made just before it in the
/// chain. An operation whose own table is another, because it branches off a
/// table an earlier step of the chain made, is written as the statement over
/// its own table that arc's template is
/// (`a_statement_over_two_branches_previews_each_from_the_table_it_reads` in
/// `tests/typed_sql_nodes.rs`).
fn chain_of(
    root_table: &str,
    steps: &[GeneratedStep],
    indices: impl IntoIterator<Item = usize>,
    dir: Option<&Path>,
) -> Vec<(String, brightfield_engine::PreviewOp)> {
    use brightfield_engine::PreviewOp;
    let mut previous = root_table;
    let mut chain = Vec::new();
    for i in indices {
        let s = &steps[i];
        let in_line = s.on.to_lowercase() == previous.to_lowercase();
        let op = match &s.effect {
            StepEffect::Operation(operation) if !in_line => PreviewOp::Statement(format!(
                "SELECT *\nFROM {}\n{}{}\n",
                quoted(&s.on),
                operation.clause(),
                s.argument
            )),
            StepEffect::Operation(KnownOperation::FilterRows) => {
                PreviewOp::Where(s.argument.clone())
            }
            StepEffect::Operation(KnownOperation::SortRows) => {
                PreviewOp::OrderBy(s.argument.clone())
            }
            StepEffect::Sql => PreviewOp::Statement(s.argument.clone()),
            // arc's model names the tables it reads, so it stands wherever
            // it falls in the chain.
            StepEffect::Generated(long_name) if long_name == "read-file" => {
                read_file_op(&s.argument, dir)
            }
            StepEffect::Generated(long_name) if is_file_read(long_name) => {
                file_read_op(long_name, &s.argument, dir)
            }
            StepEffect::Generated(long_name) if long_name == "manage-ddl" => {
                manage_ddl_op(&s.name, &s.argument)
            }
            StepEffect::Generated(_) if writes_file(s) => {
                chain.push((s.name.clone(), sink_op(&s.name, &s.argument)));
                // It makes no table, so the step after it reads what it read.
                continue;
            }
            StepEffect::Generated(_) => PreviewOp::Model(s.argument.clone()),
            StepEffect::Check { .. } | StepEffect::Operator { .. } | StepEffect::Command => {
                continue
            }
        };
        chain.push((s.name.clone(), op));
        previous = &s.name;
    }
    chain
}

/// The table a load model makes: the target of its `CREATE OR REPLACE TABLE`.
pub(crate) fn load_table(model: &str) -> Option<String> {
    let rest = model
        .trim_start()
        .strip_prefix("CREATE OR REPLACE TABLE ")?;
    let (name, after) = split_spelling(rest)?;
    after.starts_with(" AS").then_some(())?;
    unspell_table(name)
}

/// Whether `model` opens with arc's generated header.
fn has_header(model: &str) -> bool {
    model
        .lines()
        .next()
        .is_some_and(|l| l.trim_start().starts_with(HEADER))
}

/// The folder at `dir`, whose manifest reads `manifest_text`, as a data-file
/// load followed by steps arc generated or recorded from SQL.
///
/// `Ok(None)` is a folder that is not that shape, so the caller goes on as it
/// did before: a manifest that is not a Protocol, fewer than two steps, no
/// step after the first that has the generated header or reads as a SQL step
/// ([`parse_sql_step`]), or a first step that is not
/// **brightfield's own load** of a data file in `dir` — a `sql:` step whose
/// model is [`MODEL_PATH`] and makes the table the data file opens as. A load
/// spelled any other way is a hand-written Protocol, and so is a load of a
/// file in another folder: brightfield keeps a data file's Protocol in that
/// file's own folder ([`crate::one_step`]). Both are decided before any step is
/// read against the template, so neither is refused for a step it does not
/// own.
///
/// # Errors
///
/// A message naming the step, when a step after the load has one of the two
/// shapes and a step does not match the template it carries, or reads a
/// table no earlier step makes.
pub fn generated_protocol_in(
    manifest_text: &str,
    dir: &Path,
) -> Result<Option<GeneratedProtocol>, String> {
    read_generated(manifest_text, dir, None, None)
}

/// [`generated_protocol_in`], for the data file `source` opened as: `Ok(None)`
/// too when the folder's load is another data file's, decided before any step
/// is read against the template, so a file is not refused for steps that are
/// not its own.
///
/// # Errors
///
/// As [`generated_protocol_in`], for a folder whose load is `source`'s.
pub fn generated_protocol_for(
    manifest_text: &str,
    dir: &Path,
    source: &crate::one_step::OneStepProtocol,
) -> Result<Option<GeneratedProtocol>, String> {
    read_generated(manifest_text, dir, Some(source), None)
}

/// [`generated_protocol_for`], reading the load's model as `load_model`
/// rather than from [`MODEL_PATH`] on disk: what the folder would be with
/// that model written, so a Save can tell a missing model it may write back
/// from a folder it must not touch before it writes the model
/// (`a_missing_load_model_is_written_back_by_save` in
/// `tests/save_records_operation.rs`).
///
/// # Errors
///
/// As [`generated_protocol_for`].
pub(crate) fn generated_protocol_with_load(
    manifest_text: &str,
    dir: &Path,
    source: &crate::one_step::OneStepProtocol,
    load_model: &str,
) -> Result<Option<GeneratedProtocol>, String> {
    read_generated(manifest_text, dir, Some(source), Some(load_model))
}

fn read_generated(
    manifest_text: &str,
    dir: &Path,
    source: Option<&crate::one_step::OneStepProtocol>,
    load_model: Option<&str>,
) -> Result<Option<GeneratedProtocol>, String> {
    if !brightfield_protocol::is_protocol_manifest(manifest_text) {
        return Ok(None);
    }
    let Ok(manifest) = brightfield_protocol::parse_manifest_str(manifest_text) else {
        return Ok(None);
    };
    if manifest.blocks().next().is_some()
        || manifest.leaves().iter().any(|step| step.wait.is_some())
    {
        return Ok(None);
    }
    // top level: Brightfield's generated Protocol shape is a flat load step followed by flat steps;
    // blocks and waits are rejected immediately above so only top-level non-wait steps exist here.
    let Some((load, rest)) = manifest.top_level_steps().split_first() else {
        return Ok(None);
    };
    if rest.is_empty() {
        return Ok(None);
    }
    let models: Vec<Option<String>> = rest
        .iter()
        .map(|s| {
            s.sql
                .as_ref()
                .or(s.check.as_ref())
                .and_then(|p| std::fs::read_to_string(dir.join(p)).ok())
        })
        .collect();
    // A step of any known shape makes the folder one of these; with none, it is
    // a hand-written Protocol, decided before any step is refused. A SQL or
    // check step's parse is kept for the walk below, so no step is parsed twice
    // (`a_folder_parses_each_sql_step_once`).
    let mut sql_parsed: Vec<Option<Result<GeneratedStep, String>>> = vec![None; rest.len()];
    let mut of_a_shape = false;
    for ((step, model), parsed) in rest.iter().zip(&models).zip(&mut sql_parsed) {
        if step.op.is_some() {
            let op = parse_operator_step(step);
            of_a_shape = op.is_ok();
            *parsed = Some(op);
            if of_a_shape {
                break;
            }
            continue;
        }
        if step.command.is_some() {
            // A command step is of a known shape whatever its line holds.
            of_a_shape = true;
            break;
        }
        let Some(model) = model.as_deref() else {
            continue;
        };
        if step.check.is_some() {
            let check = parse_check_step(step, model);
            of_a_shape = check.is_ok();
            *parsed = Some(check);
            if of_a_shape {
                break;
            }
            continue;
        }
        if has_header(model) {
            of_a_shape = true;
            break;
        }
        let sql = parse_sql_step(&step.name, model);
        of_a_shape = sql.is_ok();
        *parsed = Some(sql);
        if of_a_shape {
            break;
        }
    }
    if !of_a_shape {
        return Ok(None);
    }
    let Some(data) = data_file_of_load(load, dir).filter(|d| in_folder(d, dir)) else {
        return Ok(None);
    };
    if load
        .sql
        .as_deref()
        .is_none_or(|p| Path::new(p) != Path::new(MODEL_PATH))
    {
        return Ok(None);
    }
    if let Some(source) = source {
        let same_file = match (data.canonicalize(), source.data.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same_file {
            return Ok(None);
        }
    }
    let own = table_name(&data);
    let on_disk = || std::fs::read_to_string(dir.join(MODEL_PATH)).ok();
    let Some(root_table) = load_model
        .map(str::to_owned)
        .or_else(on_disk)
        .and_then(|m| load_table(&m))
        .filter(|t| t.eq_ignore_ascii_case(&own))
    else {
        return Ok(None);
    };
    let made: BTreeSet<String> = BTreeSet::from([root_table.to_lowercase()]);
    let steps = read_steps(rest.iter().zip(models).zip(sql_parsed), made)?;
    Ok(Some(GeneratedProtocol {
        data,
        dir: dir.to_path_buf(),
        root_table,
        steps,
        load_extensions: load.extensions.clone(),
        extension_pins: manifest.extensions,
    }))
}

/// Each of `steps` read as the step arc generated, with the model text it was given and, for a
/// SQL step already parsed, that parse; `made` the tables (case folded) the steps before them
/// make.
///
/// # Errors
///
/// A message naming the step, when a step has no model, does not match the template it carries,
/// or reads a table no earlier step makes.
fn read_steps<'a>(
    steps: impl Iterator<
        Item = (
            (&'a brightfield_protocol::Step, Option<String>),
            Option<Result<GeneratedStep, String>>,
        ),
    >,
    mut made: BTreeSet<String>,
) -> Result<Vec<GeneratedStep>, String> {
    let mut read = Vec::new();
    for ((step, model), sql) in steps {
        let mut parsed = if step.op.is_some() {
            sql.unwrap_or_else(|| parse_operator_step(step))?
        } else if step.command.is_some() {
            parse_command_step(step)?
        } else {
            let Some(model) = model else {
                return Err(format!(
                    "step {:?} has no model file to read beside the generated steps",
                    step.name
                ));
            };
            if step.check.is_some() {
                sql.unwrap_or_else(|| parse_check_step(step, &model))?
            } else if has_header(&model) {
                parse_generated(&step.name, &model)?
            } else {
                sql.unwrap_or_else(|| parse_sql_step(&step.name, &model))?
            }
        };
        parsed.extensions.clone_from(&step.extensions);
        // arc writes a header's tables bare, a comma and a space between them,
        // so a table whose own name holds those reads as two. The model
        // settles it: arc spells such a name in quotes there. When the header's
        // text read as one name is a table made, and the model spells it, the
        // step reads that one table
        // (`a_table_whose_name_holds_a_comma_is_read_as_one_table`). A header
        // of three names or more, two of them one table, is not settled here.
        if matches!(parsed.effect, StepEffect::Generated(_)) && parsed.reads.len() > 1 {
            let whole = parsed.reads.join(", ");
            if made.contains(&whole.to_lowercase()) && parsed.argument.contains(&quoted(&whole)) {
                parsed.on.clone_from(&whole);
                parsed.reads = vec![whole];
            }
        }
        // DuckDB resolves a table name without regard to case. A `check:` step
        // may also read arc's virtual `measures` and `measure_history` tables.
        let is_check = matches!(parsed.effect, StepEffect::Check { .. });
        if let Some(table) = parsed.reads.iter().find(|table| {
            let lower = table.to_lowercase();
            let virtual_check_table =
                is_check && matches!(lower.as_str(), "measures" | "measure_history");
            !virtual_check_table && !made.contains(&lower)
        }) {
            return Err(format!(
                "step {:?} reads {table:?}, which no earlier step makes",
                step.name
            ));
        }
        if let Some(produced) = step_produced_table(&parsed) {
            made.insert(produced.to_lowercase());
        }
        read.push(parsed);
    }
    Ok(read)
}

/// The steps recorded into the own-files Protocol of one source in `dir` after the steps it was
/// made with (`made_with`, by name), for `source`, the grid copy of its one table that the window
/// opened. `Ok(None)` when the folder's table is not `source`'s; a step recorded is read
/// (`cmd_s_on_a_one_source_protocol_shows_the_step_on_the_spine` in
/// `tests/cmd_s_saves_the_protocol.rs`).
///
/// A folder with no step recorded yet answers its made-with steps and no recorded one, rather
/// than `Ok(None)`: the window then reads the folder's manifest whole from the first open, so a
/// run of it, which runs those steps, is taken onto the strip
/// (`run_on_a_just_opened_csv_shows_its_run_on_the_strip`).
///
/// Their root is the table the Protocol's silver step makes, which is `source`'s table and the
/// rows its grid copy holds, so a grid over a recorded step previews it through its chain from
/// that copy as it does in a Protocol beside its data file.
///
/// # Errors
///
/// As [`generated_protocol_in`], for a recorded step.
pub fn generated_protocol_of_one_source(
    manifest_text: &str,
    dir: &Path,
    source: &crate::one_step::OneStepProtocol,
    table: &str,
    made_with: &std::collections::HashSet<String>,
) -> Result<Option<GeneratedProtocol>, String> {
    if !table.eq_ignore_ascii_case(&source.name) {
        return Ok(None);
    }
    let Ok(manifest) = brightfield_protocol::parse_manifest_str(manifest_text) else {
        return Ok(None);
    };
    let (own, recorded): (Vec<_>, Vec<_>) = manifest
        .leaves()
        .into_iter()
        .partition(|step| made_with.contains(&step.name));
    // Wait steps have no model file to preview in the data-file chain; keep them
    // in the manifest graph without passing them through `read_steps`.
    let recorded: Vec<_> = recorded
        .into_iter()
        .filter(|step| step.wait.is_none())
        .collect();
    let made: BTreeSet<String> = own
        .iter()
        .flat_map(|step| &step.produces)
        .map(|t| t.to_lowercase())
        .chain(
            manifest
                .blocks()
                .filter(|block| block.for_each.is_some())
                .map(|block| format!("{}_items", block.name.to_lowercase())),
        )
        .chain([source.name.to_lowercase()])
        .collect();
    let models = recorded.iter().map(|s| {
        s.sql
            .as_ref()
            .or(s.check.as_ref())
            .and_then(|p| std::fs::read_to_string(dir.join(p)).ok())
    });
    let steps = read_steps(
        recorded
            .iter()
            .copied()
            .zip(models)
            .zip(std::iter::repeat_with(|| None)),
        made,
    )?;
    Ok(Some(GeneratedProtocol {
        data: source.data.clone(),
        dir: dir.to_path_buf(),
        root_table: source.name.clone(),
        steps,
        load_extensions: Vec::new(),
        extension_pins: manifest.extensions,
    }))
}

/// **The steps recorded into the own-files Protocol of several tables in `dir` from the grid of
/// `source`'s table**: each step after the ones it was made with (`made_with`, by name) whose
/// chain starts at that table, in the manifest's order, rooted at the table.
///
/// A step recorded from another table's grid, and a step whose model is not one brightfield can
/// read, are another chain's and are left out: they are the Protocol's all the same, and the
/// grid of this table shows the steps that start at it. A step one listed here reads, directly or
/// through another, back to a table of the model, is listed too: a join of another table's filter
/// to this table is listed, so the filter is too, or a read of the join from this grid would read a
/// table no step of the chain makes
/// (`a_step_reading_a_step_of_another_table_reads_from_the_second_tables_grid` in
/// `tests/cmd_s_saves_the_protocol.rs`).
#[must_use]
pub fn generated_protocol_of_folder_table(
    manifest_text: &str,
    dir: &Path,
    source: &crate::one_step::OneStepProtocol,
    made_with: &std::collections::HashSet<String>,
) -> Option<GeneratedProtocol> {
    let manifest = brightfield_protocol::parse_manifest_str(manifest_text).ok()?;
    let mut chain: BTreeSet<String> = [source.name.to_lowercase()].into_iter().collect();
    let mut read = Vec::new();
    let mut listed = Vec::new();
    for step in manifest
        .leaves()
        .into_iter()
        .filter(|step| !made_with.contains(&step.name))
    {
        let parsed = if step.op.is_some() {
            parse_operator_step(step)
        } else if step.command.is_some() {
            parse_command_step(step)
        } else {
            let Some(model) = step
                .sql
                .as_ref()
                .or(step.check.as_ref())
                .and_then(|p| std::fs::read_to_string(dir.join(p)).ok())
            else {
                continue;
            };
            if step.check.is_some() {
                parse_check_step(step, &model)
            } else if has_header(&model) {
                parse_generated(&step.name, &model)
            } else {
                parse_sql_step(&step.name, &model)
            }
        };
        let Ok(mut parsed) = parsed else {
            continue;
        };
        parsed.extensions.clone_from(&step.extensions);
        if parsed
            .reads
            .iter()
            .any(|table| chain.contains(&table.to_lowercase()))
        {
            if let Some(produced) = step_produced_table(&parsed) {
                chain.insert(produced.to_lowercase());
            }
            listed.push(read.len());
        }
        read.push(parsed);
    }
    let needed = with_what_they_read(&read, listed);
    let steps = read
        .into_iter()
        .enumerate()
        .filter(|(i, _)| needed.contains(i))
        .map(|(_, step)| step)
        .collect();
    Some(GeneratedProtocol {
        data: source.data.clone(),
        dir: dir.to_path_buf(),
        root_table: source.name.clone(),
        steps,
        load_extensions: Vec::new(),
        extension_pins: manifest.extensions,
    })
}

/// **The steps arc recorded from the grid of `source`'s table into the Protocol in `dir`, which
/// Brightfield did not make**: each step whose model opens with arc's generated header and
/// whose chain starts at that table, as [`generated_protocol_of_folder_table`] lists them.
///
/// Every other step is its author's: it is drawn from arc's reading of the Protocol, and is
/// neither previewed nor read back as a step the window made, whatever its SQL reads.
#[must_use]
pub fn generated_protocol_of_hand_written_table(
    manifest: &brightfield_protocol::Manifest,
    dir: &Path,
    source: &crate::one_step::OneStepProtocol,
) -> Option<GeneratedProtocol> {
    let authors: std::collections::HashSet<String> = manifest
        .in_run_order()
        .into_iter()
        .filter(|step| {
            !step
                .sql
                .as_ref()
                .and_then(|p| std::fs::read_to_string(dir.join(p)).ok())
                .is_some_and(|model| has_header(&model))
        })
        .map(|step| step.name.clone())
        .collect();
    let text = std::fs::read_to_string(dir.join(brightfield_protocol::MANIFEST_FILENAME)).ok()?;
    generated_protocol_of_folder_table(&text, dir, source, &authors)
}

/// Whether the data file `data` sits in `dir`, the folder of the manifest that
/// names it. A Protocol opened through its data file is kept in the data
/// file's own folder ([`crate::one_step`]), so a manifest elsewhere naming it
/// is not that Protocol's, and is left to the route any other manifest takes.
fn in_folder(data: &Path, dir: &Path) -> bool {
    let folder = data
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    match (folder.canonicalize(), dir.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// `text` as a slug: a letter is lower-cased, a character outside
/// `[A-Za-z0-9_]` becomes `_`, a run of `_` collapses to one, and a leading or
/// trailing `_` is trimmed. A step's table is spelled case folded wherever the
/// window names it, as DuckDB resolves it, so a step named in lower case reads
/// the same as the table it makes.
/// `a_column_arc_would_refuse_in_a_name_is_slugged` holds the cases.
pub(crate) fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '_'
        };
        if c != '_' || !out.ends_with('_') {
            out.push(c);
        }
    }
    out.trim_matches('_').to_string()
}

/// A name for a `check:` step: `check_<table>_<column>` when started on a
/// column, `check_<table>` otherwise, slugged, lower-cased, and made free of
/// `taken`.
#[must_use]
pub fn check_step_name_for(
    table: Option<&str>,
    column: Option<&str>,
    taken: &BTreeSet<String>,
) -> String {
    let table = match slug(table.unwrap_or("")) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let base = match column.map(slug) {
        Some(col) if !col.is_empty() => format!("check_{table}_{col}"),
        _ => format!("check_{table}"),
    };
    free_name(base, taken)
}

/// A name for a step made from typed SQL: `<table>_sql_by_<column>` when the
/// statement turns on one column, `<table>_sql` otherwise, and a numeric suffix
/// when the name is taken, in any case. A missing or empty table is `table`.
/// The parts are slugged, so arc's step-name check admits the name.
#[must_use]
pub fn sql_step_name_for(
    read_table: Option<&str>,
    column: Option<&str>,
    taken: &BTreeSet<String>,
) -> String {
    effect_step_name("sql", read_table, column, true, taken)
}

/// **A name for a step by what it did**: `<table>_<word>_by_<column>` when
/// `with_by` is set, `<table>_<word>_<column>` when it is not, and
/// `<table>_<word>` with no column, with a numeric suffix when the name is
/// taken, in any case. A missing or empty table is `table`. The parts are
/// slugged, so arc's step-name check admits the name
/// (`an_operations_step_is_named_by_its_word_and_its_column`).
#[must_use]
pub fn effect_step_name(
    word: &str,
    table: Option<&str>,
    column: Option<&str>,
    with_by: bool,
    taken: &BTreeSet<String>,
) -> String {
    let table = match slug(table.unwrap_or("")) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let base = match column.map(slug) {
        Some(col) if !col.is_empty() && with_by => format!("{table}_{word}_by_{col}"),
        Some(col) if !col.is_empty() => format!("{table}_{word}_{col}"),
        _ => format!("{table}_{word}"),
    };
    free_name(base, taken)
}

/// `base`, or `base_2`, `base_3` and so on: the first the `taken` names do not
/// hold. DuckDB's table names are not case-sensitive, so `HOUSE_AGE` is taken
/// by a step named `house_age`.
fn free_name(base: String, taken: &BTreeSet<String>) -> String {
    let taken: BTreeSet<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    let free = |c: &String| !taken.contains(&c.to_lowercase());
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(free)
        .unwrap_or(base)
}

/// A name for a new step by its effect: `<root>_<word>_by_<column>` when a
/// filter's condition names exactly one column or a sort has any (its first),
/// `<root>_<word>` otherwise, and a
/// numeric suffix when the name is taken, in any case.
///
/// The column and the root are slugged first, so the name is one arc's step-name
/// check admits.
#[must_use]
pub fn step_name_for(
    operation: KnownOperation,
    root_table: &str,
    columns: &[String],
    taken: &BTreeSet<String>,
) -> String {
    let root = match slug(root_table) {
        s if s.is_empty() => "table".to_string(),
        s => s,
    };
    let named = match (operation, columns) {
        (KnownOperation::FilterRows, [one]) => Some(slug(one)),
        (KnownOperation::SortRows, [first, ..]) => Some(slug(first)),
        _ => None,
    };
    let base = match named {
        Some(col) if !col.is_empty() => format!("{root}_{}_by_{col}", operation.word()),
        _ => format!("{root}_{}", operation.word()),
    };
    free_name(base, taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table the spine picked is loaded from its path as given, brackets and
    /// all, ahead of a chain that reads it, and not ahead of one that does not.
    /// A first `where` is rewritten over the root table, since the table made
    /// just before it is now the last root.
    #[test]
    fn a_picked_table_is_loaded_for_the_reads_that_name_it() {
        use brightfield_engine::{FileReader, PreviewOp};
        let path = PathBuf::from("/data/Sales [2026]/.grid/stores.parquet");
        let roots = vec![
            ("stores".to_string(), path.clone()),
            // The root table and a table the chain makes are not loaded over.
            ("housing".to_string(), PathBuf::from("/x/housing.parquet")),
            ("OLD".to_string(), PathBuf::from("/x/old.parquet")),
            // A table picked earlier that this read does not name.
            (
                "customers".to_string(),
                PathBuf::from("/x/customers.parquet"),
            ),
        ];
        let step = |name: &str, reads: &[&str]| GeneratedStep {
            name: name.to_string(),
            effect: StepEffect::Sql,
            on: reads.first().map(|r| (*r).to_string()).unwrap_or_default(),
            reads: reads.iter().map(|r| (*r).to_string()).collect(),
            argument: String::new(),
            extensions: Vec::new(),
        };
        let steps = [
            step("old", &["housing"]),
            step("older", &["old"]),
            step("joined", &["older", "Stores"]),
        ];
        let filter =
            |name: &str, over: &str| (name.to_string(), PreviewOp::Where(over.to_string()));
        let chain = vec![
            filter("old", "house_age > 30"),
            filter("older", "house_age > 40"),
        ];
        let all = |tables: &[&str], chain: &[(String, PreviewOp)]| {
            let tables: Vec<String> = tables.iter().map(|t| (*t).to_string()).collect();
            with_file_roots("housing", &steps, chain.to_vec(), &tables, &roots)
        };
        let stores = (
            "stores".to_string(),
            PreviewOp::ReadFile {
                path,
                reader: FileReader::Parquet,
            },
        );
        let over_housing =
            |clause: &str| PreviewOp::Statement(format!("SELECT *\nFROM \"housing\"\n{clause}\n"));

        // A read that names no picked table gets the chain it had before any pick, its
        // first `where` as it was, though it names the root and a table the chain makes.
        assert_eq!(all(&["older"], &chain), chain);
        assert_eq!(all(&["housing", "old"], &chain), chain);
        assert_eq!(all(&[], &[]), []);

        // A read that names one, in any case, gets that one and no other.
        assert_eq!(
            all(&["STORES"], &chain),
            vec![
                stores.clone(),
                ("old".to_string(), over_housing("WHERE house_age > 30")),
                // The second filter still follows the first.
                chain[1].clone(),
            ]
        );
        // So does a chain one of whose steps reads it, as a kept join's does.
        let mut through = chain.clone();
        through.push(("joined".to_string(), PreviewOp::Model("m".to_string())));
        let with = all(&["joined"], &through);
        assert_eq!(with[0], stores);
        assert_eq!(with.len(), 4);
        assert!(!with.iter().any(|(name, _)| name == "customers"));

        // An order is rewritten as a `where` is, and a statement is left as written.
        let ordered = vec![(
            "old".to_string(),
            PreviewOp::OrderBy("house_age DESC".to_string()),
        )];
        assert_eq!(
            all(&["stores"], &ordered)[1].1,
            over_housing("ORDER BY house_age DESC")
        );
        let statement = vec![(
            "q".to_string(),
            PreviewOp::Statement("SELECT 1".to_string()),
        )];
        assert_eq!(all(&["stores"], &statement)[1], statement[0]);
    }

    /// A folder recorded with one SQL step after the load is read with that
    /// step parsed once: each parse opens an in-memory DuckDB database, and
    /// the folder is read on the UI thread.
    #[test]
    fn a_folder_parses_each_sql_step_once() {
        let dir =
            std::env::temp_dir().join(format!("bf-generated-parse-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory for the fixture");
        let data = dir.join(crate::starts::HOUSING_FILE);
        std::fs::write(
            &data,
            include_bytes!("../tests/data/california_housing.parquet"),
        )
        .expect("the housing file writes");
        let opened = crate::data_file::open(&data.to_string_lossy()).expect("the file opens");
        opened.protocol.save_to(&dir).expect("the Protocol saves");
        let manifest_path = dir.join("arcform.yaml");
        let mut manifest = std::fs::read_to_string(&manifest_path).expect("the manifest reads");
        manifest.push_str("  - name: t\n    sql: models/01_t.sql\n");
        std::fs::write(&manifest_path, &manifest).expect("the manifest writes");
        std::fs::write(
            dir.join("models").join("01_t.sql"),
            "CREATE OR REPLACE TABLE \"t\" AS\nfrom california_housing select house_age\n",
        )
        .expect("the model writes");
        SQL_STEP_PARSES.with(|n| n.set(0));
        let found = generated_protocol_in(&manifest, &dir);
        let parses = SQL_STEP_PARSES.with(std::cell::Cell::get);
        let _ = std::fs::remove_dir_all(&dir);
        let found = found
            .expect("the folder reads")
            .expect("it is of the shape");
        assert_eq!(found.steps.len(), 1);
        assert_eq!(parses, 1, "the SQL step was parsed {parses} times");
    }

    const FILTER: &str = "-- generated: filter-rows on california_housing\nCREATE OR REPLACE TABLE \"x\" AS\nSELECT *\nFROM california_housing\nWHERE house_age > 28;\n";

    #[test]
    fn parses_arcs_filter_template() {
        let s = parse_generated("x", FILTER).expect("arc's own text parses");
        assert_eq!(s.effect, StepEffect::Operation(KnownOperation::FilterRows));
        assert_eq!(s.on, "california_housing");
        assert_eq!(s.argument, "house_age > 28");
        assert_eq!(s.name, "x");

        let with_record = "-- generated: filter-rows on california_housing\n\
            -- operation: {\"arguments\":{\"where\":\"house_age > 28\"},\"on\":\"california_housing\",\"operation\":\"filter-rows\"}\n\
            CREATE OR REPLACE TABLE \"x\" AS\n\
            SELECT *\n\
            FROM california_housing\n\
            WHERE house_age > 28;\n";
        assert_eq!(
            parse_generated("x", with_record).expect("record line under header parses"),
            s
        );

        let any_with_record = "-- generated: hide-column on t\n\
            -- operation: {\"arguments\":{\"column\":\"c\"},\"on\":\"t\",\"operation\":\"hide-column\"}\n\
            CREATE OR REPLACE TABLE \"h\" AS\n\
            SELECT * EXCLUDE (\"c\") FROM t;\n";
        let hidden =
            parse_generated("h", any_with_record).expect("any generated with record parses");
        assert_eq!(hidden.effect, StepEffect::Generated("hide-column".into()));
        assert_eq!(hidden.on, "t");
    }

    #[test]
    fn parses_arcs_sort_template() {
        let text = "-- generated: sort-rows on my table\nCREATE OR REPLACE TABLE \"y\" AS\nSELECT *\nFROM \"my table\"\nORDER BY a DESC,\n  b;\n";
        let s = parse_generated("y", text).expect("the sort template parses");
        assert_eq!(s.effect, StepEffect::Operation(KnownOperation::SortRows));
        assert_eq!(s.on, "my table");
        assert_eq!(s.argument, "a DESC,\n  b");
    }

    #[test]
    fn a_hand_edited_body_under_the_header_is_refused() {
        let edited = FILTER.replace("SELECT *", "SELECT house_age");
        let err = parse_generated("x", &edited).expect_err("a hand edit is refused");
        assert!(err.contains("\"x\""), "{err}");
    }

    #[test]
    fn a_quoted_name_that_is_not_the_steps_own_is_refused() {
        let err = parse_generated("other", FILTER).expect_err("the CREATE names x, not other");
        assert!(err.contains("\"other\""), "{err}");
    }

    #[test]
    fn another_operation_in_the_header_is_read_by_the_table_it_makes() {
        let text = FILTER.replace("filter-rows", "join-rows");
        let s = parse_generated("x", &text).expect("the model makes x");
        assert_eq!(s.effect, StepEffect::Generated("join-rows".to_string()));
        assert_eq!(s.reads, ["california_housing"]);
        assert_eq!(s.on, "california_housing");
        assert_eq!(s.argument, text);
        // The same model under another step's name does not make that step.
        let err = parse_generated("y", &text).expect_err("the model makes x, not y");
        assert!(err.contains("does not make \"y\""), "{err}");
    }

    #[test]
    fn an_operations_step_is_named_by_its_word_and_its_column() {
        let none = BTreeSet::new();
        assert_eq!(
            effect_step_name("without", Some("housing"), Some("house_age"), false, &none),
            "housing_without_house_age"
        );
        assert_eq!(
            effect_step_name(
                "deduped",
                Some("housing"),
                Some("median income"),
                true,
                &none
            ),
            "housing_deduped_by_median_income"
        );
        assert_eq!(
            effect_step_name("appended", Some("housing"), None, false, &none),
            "housing_appended"
        );
        assert_eq!(
            effect_step_name("first", None, Some("--"), true, &none),
            "table_first"
        );
        let taken = taken(&["housing_appended", "Housing_Appended_2"]);
        assert_eq!(
            effect_step_name("appended", Some("housing"), None, false, &taken),
            "housing_appended_3"
        );
        assert_eq!(
            sql_step_name_for(Some("housing"), Some("house_age"), &none),
            "housing_sql_by_house_age"
        );
    }

    #[test]
    fn a_header_that_names_no_operation_is_refused() {
        let text = FILTER.replace("filter-rows", "Join Rows");
        let err = parse_generated("x", &text).expect_err("Join Rows is no long name");
        assert!(
            err.contains("does not say `<operation> on <table>`"),
            "{err}"
        );
    }

    #[test]
    fn a_read_file_step_previews_a_local_csv_parquet_or_json_and_leaves_the_rest_to_a_run() {
        use brightfield_engine::{FileReader, PreviewOp};
        let model = |path: &str| {
            format!("-- generated: read-file\nCREATE OR REPLACE TABLE \"f\" AS\nSELECT *\nFROM '{path}';\n")
        };
        let dir = Path::new("/protocols/p");
        assert_eq!(
            read_file_op(&model("data/it''s.csv"), Some(dir)),
            PreviewOp::ReadFile {
                path: dir.join("data/it's.csv"),
                reader: FileReader::Csv,
            }
        );
        assert_eq!(
            read_file_op(&model("/abs/x.parquet"), Some(dir)),
            PreviewOp::ReadFile {
                path: PathBuf::from("/abs/x.parquet"),
                reader: FileReader::Parquet,
            }
        );
        assert_eq!(
            read_file_op(&model("events.json"), Some(dir)),
            PreviewOp::ReadFile {
                path: dir.join("events.json"),
                reader: FileReader::Json,
            }
        );
        assert_eq!(
            read_file_op(&model("events.ndjson"), Some(dir)),
            PreviewOp::ReadFile {
                path: dir.join("events.ndjson"),
                reader: FileReader::Json,
            }
        );
        for other in [
            "https://example.com/x.csv",
            "data/*.csv",
            "x.xlsx",
            "~/data/x.csv",
        ] {
            assert_eq!(
                read_file_op(&model(other), Some(dir)),
                PreviewOp::NotPreviewed(format!(
                    "Brightfield previews a local CSV, Parquet, or JSON file; Run reads {other}."
                )),
            );
        }
    }

    fn taken(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| (*s).to_string()).collect()
    }

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn names_carry_the_one_column_the_condition_names() {
        let name = step_name_for(
            KnownOperation::FilterRows,
            "california_housing",
            &cols(&["house_age"]),
            &taken(&[]),
        );
        assert_eq!(name, "california_housing_filtered_by_house_age");
    }

    #[test]
    fn names_fall_back_without_a_single_column() {
        for columns in [cols(&[]), cols(&["a", "b"])] {
            let name = step_name_for(
                KnownOperation::FilterRows,
                "california_housing",
                &columns,
                &taken(&[]),
            );
            assert_eq!(name, "california_housing_filtered");
        }
    }

    #[test]
    fn a_column_arc_would_refuse_in_a_name_is_slugged() {
        let by = |c: &str| {
            step_name_for(
                KnownOperation::FilterRows,
                "california_housing",
                &cols(&[c]),
                &taken(&[]),
            )
        };
        assert_eq!(by("#rooms"), "california_housing_filtered_by_rooms");
        assert_eq!(by(" price "), "california_housing_filtered_by_price");
        assert_eq!(by("a - b"), "california_housing_filtered_by_a_b");
        assert_eq!(by("###"), "california_housing_filtered");
        assert_eq!(by("Survived"), "california_housing_filtered_by_survived");
        let rooted = step_name_for(
            KnownOperation::SortRows,
            "my data!",
            &cols(&[]),
            &taken(&[]),
        );
        assert_eq!(rooted, "my_data_sorted");
    }

    #[test]
    fn a_taken_name_gets_a_suffix() {
        let name = step_name_for(
            KnownOperation::SortRows,
            "x",
            &cols(&[]),
            &taken(&["x_sorted", "x_sorted_2"]),
        );
        assert_eq!(name, "x_sorted_3");
    }

    #[test]
    fn a_name_taken_in_another_case_gets_a_suffix() {
        let name = step_name_for(
            KnownOperation::FilterRows,
            "Housing",
            &cols(&["HOUSE_AGE"]),
            &taken(&[
                "housing_filtered_by_house_age",
                "HOUSING_FILTERED_BY_HOUSE_AGE_2",
            ]),
        );
        assert_eq!(name, "housing_filtered_by_house_age_3");
    }

    #[test]
    fn a_second_statement_smuggled_into_the_clause_is_refused() {
        let text = FILTER.replace("28;", "28;\nDELETE FROM california_housing;");
        let err = parse_generated("x", &text).expect_err("two statements are refused");
        assert!(err.contains("\"x\""), "{err}");
        for sneaky in [
            "x = E'\\''; DELETE FROM california_housing; SELECT 'x'",
            "x = $$'$$; DELETE FROM california_housing; SELECT 'x'",
        ] {
            let text = FILTER.replace("house_age > 28", sneaky);
            let err = parse_generated("x", &text).expect_err("a second statement is refused");
            assert!(err.contains("\"x\""), "{sneaky}: {err}");
        }
        let text = FILTER.replace("house_age > 28", "name = 'a;b' AND \"c;d\" > 1 /* ; */");
        let s = parse_generated("x", &text).expect("a `;` in a literal or comment is fine");
        assert_eq!(s.argument, "name = 'a;b' AND \"c;d\" > 1 /* ; */");
    }

    #[test]
    fn a_trailing_empty_statement_is_refused() {
        for tail in ["28;;", "28; -- note;"] {
            let text = FILTER.replace("28;", tail);
            let err = parse_generated("x", &text).expect_err("a trailing `;` is refused");
            assert!(err.contains("\"x\""), "{tail}: {err}");
        }
        let sort = "-- generated: sort-rows on t\nCREATE OR REPLACE TABLE \"y\" AS\nSELECT *\nFROM t\nORDER BY a;;\n";
        assert!(parse_generated("y", sort).is_err());
    }

    #[test]
    fn an_unfinished_between_is_refused() {
        for unfinished in [
            "house_age BETWEEN 1",
            "house_age NOT BETWEEN 1",
            "house_age BETWEEN SYMMETRIC 1",
        ] {
            let text = FILTER.replace("house_age > 28", unfinished);
            let err = parse_generated("x", &text).expect_err("an unfinished clause is refused");
            assert!(err.contains("\"x\""), "{unfinished}: {err}");
        }
    }

    #[test]
    fn a_condition_that_breaks_out_of_the_engines_parentheses_is_refused() {
        let text = FILTER.replace("house_age > 28", "1) OR (1");
        let err = parse_generated("x", &text).expect_err("an unbalanced condition is refused");
        assert!(err.contains("\"x\""), "{err}");
    }

    #[test]
    fn a_clause_that_turns_the_query_into_something_else_is_refused() {
        let text = FILTER.replace(
            "house_age > 28",
            "(SELECT true) UNION ALL SELECT * FROM california_housing",
        );
        let err = parse_generated("x", &text).expect_err("a UNION is refused");
        assert!(err.contains("\"x\""), "{err}");
        for order in [
            "a UNION SELECT * FROM t",
            "a LIMIT 5",
            "(SELECT 1) UNION ALL SELECT * FROM t ORDER BY a",
        ] {
            let text = format!(
                "-- generated: sort-rows on t\nCREATE OR REPLACE TABLE \"y\" AS\nSELECT *\nFROM t\nORDER BY {order};\n"
            );
            let err = parse_generated("y", &text).expect_err("more than an order is refused");
            assert!(err.contains("\"y\""), "{order}: {err}");
        }
        for condition in ["a > 1 GROUP BY ALL", "a > 1 LIMIT 5", "a > 1 QUALIFY true"] {
            let text = FILTER.replace("house_age > 28", condition);
            let err = parse_generated("x", &text).expect_err("more than a condition is refused");
            assert!(err.contains("\"x\""), "{condition}: {err}");
        }
    }

    #[test]
    fn a_clause_ending_in_a_line_comment_parses() {
        let text = FILTER.replace("house_age > 28", "house_age > 28 -- keep old");
        let s = parse_generated("x", &text).expect("a trailing line comment is fine");
        assert_eq!(s.argument, "house_age > 28 -- keep old");
        let sort = "-- generated: sort-rows on t\nCREATE OR REPLACE TABLE \"y\" AS\nSELECT *\nFROM t\nORDER BY a DESC -- newest first;\n";
        let s = parse_generated("y", sort).expect("a trailing line comment in a sort is fine");
        assert_eq!(s.argument, "a DESC -- newest first");
    }

    #[test]
    fn a_multi_line_sort_and_crlf_both_parse() {
        let text = "-- generated: sort-rows on t\r\nCREATE OR REPLACE TABLE \"y\" AS\r\nSELECT *\r\nFROM t\r\nORDER BY a DESC,\r\n  b;\r\n";
        let s = parse_generated("y", text).expect("CRLF is tolerated");
        assert_eq!(s.argument, "a DESC,\n  b");
    }

    #[test]
    fn a_bare_from_must_be_a_plain_identifier() {
        let text = FILTER
            .replace("on california_housing", "on my table")
            .replace("FROM california_housing", "FROM my table");
        assert!(parse_generated("x", &text).is_err());
    }

    #[test]
    fn a_load_table_name_is_split_at_its_closing_quote() {
        let got = load_table("CREATE OR REPLACE TABLE \"a AS b\" AS SELECT 1;\n");
        assert_eq!(got.as_deref(), Some("a AS b"));
        assert_eq!(
            load_table("CREATE OR REPLACE TABLE t AS SELECT 1;").as_deref(),
            Some("t")
        );
    }

    #[test]
    fn a_non_generated_step_is_not_called_a_generated_one() {
        let err = parse_generated("x", "SELECT 1;").expect_err("no header");
        assert!(err.contains("not a generated step"), "{err}");
    }

    #[test]
    fn a_sort_over_several_columns_names_the_first() {
        let name = step_name_for(
            KnownOperation::SortRows,
            "t",
            &cols(&["median_income", "house_age"]),
            &taken(&[]),
        );
        assert_eq!(name, "t_sorted_by_median_income");
        let empty_root = step_name_for(KnownOperation::SortRows, "!!", &cols(&["a"]), &taken(&[]));
        assert_eq!(empty_root, "table_sorted_by_a");
    }

    #[test]
    fn a_sort_names_its_first_column() {
        let name = step_name_for(
            KnownOperation::SortRows,
            "california_housing",
            &cols(&["median_income"]),
            &taken(&[]),
        );
        assert_eq!(name, "california_housing_sorted_by_median_income");
    }

    #[test]
    fn parse_any_generated_accepts_set_variable_and_guarded_transactions() {
        let promote = "-- generated: promote-headers on raw\n-- operation: {\"operation\":\"promote-headers\"}\nSET VARIABLE __arc_headers_sql = ('SELECT * FROM raw');\nCREATE OR REPLACE TABLE \"cleaned\" AS\nSELECT * FROM query(getvariable('__arc_headers_sql'));\n";
        let step = parse_generated("cleaned", promote).expect("promote-headers parses");
        assert_eq!(step.effect, StepEffect::Generated("promote-headers".into()));
        assert_eq!(step.reads, ["raw"]);

        let encode = "-- generated: encode-column on raw\n-- operation: {\"operation\":\"encode-column\"}\nBEGIN TRANSACTION;\nSELECT CASE WHEN false THEN error('clash') END;\nCREATE OR REPLACE TABLE \"encoded\" AS\nSELECT * FROM raw;\nCOMMIT;\n";
        let step = parse_generated("encoded", encode).expect("guarded encode-column parses");
        assert_eq!(step.effect, StepEffect::Generated("encode-column".into()));
        assert_eq!(step.reads, ["raw"]);

        let wrong_table = promote.replace("\"cleaned\"", "\"other\"");
        assert!(parse_generated("cleaned", &wrong_table).is_err());

        let extra_create = format!("{encode}CREATE OR REPLACE TABLE \"extra\" AS SELECT 1;\n");
        assert!(parse_generated("encoded", &extra_create).is_err());

        let indented_create = format!("{encode}  CREATE OR REPLACE TABLE \"extra\" AS SELECT 1;\n");
        assert!(parse_generated("encoded", &indented_create).is_err());

        let bare_create = format!("{encode}CREATE TABLE \"extra\" AS SELECT 1;\n");
        assert!(parse_generated("encoded", &bare_create).is_err());

        let drop_before = "-- generated: encode-column on raw\nBEGIN TRANSACTION;\nDROP TABLE raw;\nCREATE OR REPLACE TABLE \"encoded\" AS\nSELECT * FROM raw;\nCOMMIT;\n";
        assert!(parse_generated("encoded", drop_before).is_err());

        let merge = "-- generated: merge-tables on target, incoming\n-- operation: {\"operation\":\"merge-tables\"}\nBEGIN TRANSACTION;\nSELECT CASE WHEN EXISTS (SELECT 1 FROM incoming GROUP BY id HAVING count(*) > 1) THEN error('dup') END;\nCREATE OR REPLACE TABLE \"merged\" AS SELECT * FROM target;\nMERGE INTO \"merged\" AS __arc_target USING incoming AS __arc_source ON __arc_target.id = __arc_source.id WHEN MATCHED THEN UPDATE BY NAME;\nCOMMIT;\n";
        let step = parse_generated("merged", merge).expect("merge-tables inline CREATE parses");
        assert_eq!(step.effect, StepEffect::Generated("merge-tables".into()));
        assert_eq!(step.reads, ["target", "incoming"]);
    }

    #[test]
    fn parse_any_generated_accepts_setseed_empty_values_and_manage_ddl() {
        let seeded = "-- generated: generate-rows\n-- operation: {\"operation\":\"generate-rows\",\"arguments\":{\"mode\":\"repeat\",\"count\":5,\"seed\":0.5}}\nSELECT setseed(0.5);\nCREATE OR REPLACE TABLE \"gen\" AS\nSELECT __arc_i AS \"row_number\"\nFROM range(1, 6) AS __arc_t(__arc_i);\n";
        let step = parse_generated("gen", seeded).expect("seeded generate-rows parses");
        assert_eq!(step.effect, StepEffect::Generated("generate-rows".into()));

        let empty_values = "-- generated: generate-rows\n-- operation: {\"operation\":\"generate-rows\",\"arguments\":{\"mode\":\"values\",\"columns\":[{\"name\":\"id\",\"type\":\"INTEGER\"}]}}\nCREATE OR REPLACE TABLE \"empty_vals\" (\n    \"id\" INTEGER\n);\n";
        let step = parse_generated("empty_vals", empty_values).expect("empty values parses");
        assert_eq!(step.effect, StepEffect::Generated("generate-rows".into()));

        let view_ddl = "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_view\",\"source\":\"housing\"}}\nCREATE OR REPLACE VIEW \"v\" AS\nSELECT *\nFROM housing;\n";
        let step = parse_generated("v", view_ddl).expect("create_view manage-ddl parses");
        assert_eq!(step.effect, StepEffect::Generated("manage-ddl".into()));
        assert_eq!(step.reads, ["housing"]);
        assert_eq!(step.on, "housing");

        let drop_ddl = "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"drop_table\",\"target\":\"housing\"}}\nDROP TABLE \"housing\";\n";
        let step = parse_generated("drop_housing", drop_ddl).expect("drop_table manage-ddl parses");
        assert_eq!(step.reads, ["housing"]);
        assert!(matches!(
            manage_ddl_op("drop_housing", drop_ddl),
            brightfield_engine::PreviewOp::Ddl { inspect: None, .. }
        ));
    }

    #[test]
    fn read_delimited_and_list_files_ops_resolve_local_paths_and_leave_remote_to_run() {
        use brightfield_engine::PreviewOp;
        let dir = Path::new("/protocols/p");
        let csv_model = "-- generated: read-delimited\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM read_csv('data/it''s.csv', delim = ';');\n";
        assert_eq!(
            read_delimited_op(csv_model, Some(dir)),
            PreviewOp::ReadDelimited {
                path: dir.join("data/it's.csv"),
                model: "-- generated: read-delimited\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM read_csv('/protocols/p/data/it''s.csv', delim = ';');\n".to_string(),
            }
        );
        let glob_model = "-- generated: read-delimited\nCREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM read_csv('data/*.csv');\n";
        assert!(matches!(
            read_delimited_op(glob_model, Some(dir)),
            PreviewOp::NotPreviewed(_)
        ));
        let list_model = "-- generated: list-files\nCREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified\nFROM read_blob('data/*.csv')\nORDER BY filename;\n";
        assert_eq!(
            list_files_op(list_model, Some(dir)),
            PreviewOp::ListFiles {
                path: dir.join("data/*.csv"),
                model: "-- generated: list-files\nCREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified\nFROM read_blob('/protocols/p/data/*.csv')\nORDER BY filename;\n".to_string(),
            }
        );
        let remote_list = "-- generated: list-files\nCREATE OR REPLACE TABLE \"f\" AS\nSELECT filename, size, last_modified\nFROM read_blob('https://example.com/*.csv')\nORDER BY filename;\n";
        assert!(matches!(
            list_files_op(remote_list, Some(dir)),
            PreviewOp::NotPreviewed(_)
        ));
        let avro_model = "-- generated: read-columnar\nLOAD avro;\nCREATE OR REPLACE TABLE \"a\" AS\nSELECT *\nFROM read_avro('data/items.avro', filename = true);\n";
        assert_eq!(
            read_columnar_op(avro_model, Some(dir)),
            PreviewOp::ReadColumnar {
                path: dir.join("data/items.avro"),
                model: "-- generated: read-columnar\nLOAD avro;\nCREATE OR REPLACE TABLE \"a\" AS\nSELECT *\nFROM read_avro('/protocols/p/data/items.avro', filename = true);\n".to_string(),
            }
        );
        let delta_model = "-- generated: read-columnar\nLOAD delta;\nCREATE OR REPLACE TABLE \"d\" AS\nSELECT *\nFROM delta_scan('warehouse/orders');\n";
        assert!(matches!(
            read_columnar_op(delta_model, Some(dir)),
            PreviewOp::NotPreviewed(ref why) if why.contains("Delta Lake")
        ));
        let iceberg_model = "-- generated: read-columnar\nLOAD iceberg;\nCREATE OR REPLACE TABLE \"i\" AS\nSELECT *\nFROM iceberg_scan('warehouse/ice');\n";
        assert!(matches!(
            read_columnar_op(iceberg_model, Some(dir)),
            PreviewOp::NotPreviewed(ref why) if why.contains("Apache Iceberg")
        ));
        let remote_col = "-- generated: read-columnar\nCREATE OR REPLACE TABLE \"r\" AS\nSELECT *\nFROM read_parquet('s3://bucket/data.parquet');\n";
        assert!(matches!(
            read_columnar_op(remote_col, Some(dir)),
            PreviewOp::NotPreviewed(_)
        ));
        let folder_dir = tempfile::tempdir().expect("temp folder");
        let folder_model = format!(
            "-- generated: read-columnar\nCREATE OR REPLACE TABLE \"dir_pq\" AS\nSELECT *\nFROM read_parquet('{}');\n",
            folder_dir.path().display()
        );
        assert!(matches!(
            read_columnar_op(&folder_model, None),
            PreviewOp::NotPreviewed(ref why) if why.contains("not a folder")
        ));
    }

    #[test]
    fn mutating_ddl_steps_are_included_in_downstream_preview_chains() {
        let create = GeneratedStep {
            name: "items".to_string(),
            effect: StepEffect::Sql,
            on: "root".to_string(),
            reads: vec!["root".to_string()],
            argument: "SELECT 1 AS a".to_string(),
            extensions: Vec::new(),
        };
        let alter_sql = "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"alter_table\",\"target\":\"items\",\"alter_action\":\"add_column\",\"column\":\"b\",\"column_type\":\"INTEGER\"}}\nALTER TABLE \"items\" ADD COLUMN \"b\" INTEGER;\n";
        let alter = parse_generated("alter_items", alter_sql).expect("alter parses");
        let downstream = GeneratedStep {
            name: "filtered".to_string(),
            effect: StepEffect::Operation(KnownOperation::FilterRows),
            on: "items".to_string(),
            reads: vec!["items".to_string()],
            argument: "b IS NULL".to_string(),
            extensions: Vec::new(),
        };
        let chain = preview_chain_reading(
            "root",
            &[create.clone(), alter.clone(), downstream],
            &["filtered".to_string()],
        );
        let names: Vec<&str> = chain.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["items", "alter_items", "filtered"]);

        // Drafts and typed SQL reading `items` directly also pull the mutating DDL step.
        let direct =
            preview_chain_reading("root", &[create.clone(), alter], &["items".to_string()]);
        let direct_names: Vec<&str> = direct.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(direct_names, ["items", "alter_items"]);

        // Unsaved kept `manage-ddl` steps (no `-- operation:` header) pull in the same way.
        let unsaved_alter = GeneratedStep {
            name: "alter_items_unsaved".to_string(),
            effect: StepEffect::Generated("manage-ddl".to_string()),
            on: "items".to_string(),
            reads: vec!["items".to_string()],
            argument: "ALTER TABLE \"items\" ADD COLUMN \"b\" INTEGER;\n".to_string(),
            extensions: Vec::new(),
        };
        let unsaved =
            preview_chain_reading("root", &[create, unsaved_alter], &["items".to_string()]);
        let unsaved_names: Vec<&str> = unsaved.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(unsaved_names, ["items", "alter_items_unsaved"]);
    }

    #[test]
    fn folder_table_reopen_tracks_manage_ddl_produced_table_and_skips_non_producing_ddl() {
        let dir = std::env::temp_dir().join(format!(
            "bf-folder-ddl-reopen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("models")).expect("create models dir");
        let data = dir.join("orders.csv");
        std::fs::write(&data, "id,amount\n1,10\n").expect("write data");
        std::fs::write(
            dir.join("models/orders.sql"),
            "CREATE OR REPLACE TABLE \"orders\" AS SELECT * FROM read_csv('orders.csv');\n",
        )
        .expect("write root sql");
        std::fs::write(
            dir.join("models/orders_ddl_rename.sql"),
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"alter_table\",\"target\":\"orders\",\"alter_action\":\"rename_table\",\"new_name\":\"orders_v2\"}}\nALTER TABLE \"orders\" RENAME TO \"orders_v2\";\n",
        )
        .expect("write rename ddl");
        std::fs::write(
            dir.join("models/orders_ddl_index.sql"),
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_index\",\"target\":\"orders_v2\",\"index_name\":\"idx_id\",\"columns\":[\"id\"]}}\nCREATE INDEX \"idx_id\" ON \"orders_v2\" (\"id\");\n",
        )
        .expect("write index ddl");
        std::fs::write(
            dir.join("models/orders_filtered.sql"),
            "-- generated: filter-rows on orders_v2\n-- operation: {\"arguments\":{\"where\":\"amount > 5\"},\"on\":\"orders_v2\",\"operation\":\"filter-rows\"}\nCREATE OR REPLACE TABLE \"orders_filtered\" AS\nSELECT *\nFROM orders_v2\nWHERE amount > 5;\n",
        )
        .expect("write downstream filter");
        std::fs::write(
            dir.join("models/bogus_after_index.sql"),
            "-- generated: filter-rows on orders_ddl_index\n-- operation: {\"arguments\":{\"where\":\"amount > 5\"},\"on\":\"orders_ddl_index\",\"operation\":\"filter-rows\"}\nCREATE OR REPLACE TABLE \"bogus_after_index\" AS\nSELECT *\nFROM orders_ddl_index\nWHERE amount > 5;\n",
        )
        .expect("write bogus step reading index step name");

        let manifest = r#"
version: 1
name: orders_proto
steps:
  - name: orders
    sql: models/orders.sql
  - name: orders_ddl_rename
    sql: models/orders_ddl_rename.sql
  - name: orders_ddl_index
    sql: models/orders_ddl_index.sql
  - name: orders_filtered
    sql: models/orders_filtered.sql
  - name: bogus_after_index
    sql: models/bogus_after_index.sql
"#;
        let source = crate::one_step::OneStepProtocol::of(
            &data,
            &[],
            &crate::dashboard::Dashboard::of(&data, &[]),
        );
        let made_with: std::collections::HashSet<String> =
            ["orders".to_string()].into_iter().collect();
        let proto = generated_protocol_of_folder_table(manifest, &dir, &source, &made_with)
            .expect("folder table protocol parses");
        let names: Vec<&str> = proto.steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["orders_ddl_rename", "orders_ddl_index", "orders_filtered"],
            "downstream step reading renamed table is kept while bogus step reading non-producing index step name is excluded"
        );
        // `step_produced_table` and `find_step_for_label` resolve renamed/custom
        // DDL relations while omitting non-producing DDL steps (`create_index`).
        assert_eq!(
            step_produced_table(&proto.steps[0]).as_deref(),
            Some("orders_v2")
        );
        assert_eq!(step_produced_table(&proto.steps[1]), None);
        assert_eq!(
            step_display_table(&proto.steps[0]).as_deref(),
            Some("orders_v2")
        );
        assert_eq!(step_display_table(&proto.steps[1]), None);
        let alter_step = parse_generated(
            "table_ddl_alter_table",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"alter_table\",\"target\":\"orders\",\"alter_action\":\"add_column\",\"column\":\"tag\",\"column_type\":\"TEXT\"}}\nALTER TABLE \"orders\" ADD COLUMN \"tag\" TEXT;\n",
        )
        .expect("alter parses");
        assert_eq!(step_produced_table(&alter_step), None);
        assert_eq!(step_display_table(&alter_step).as_deref(), Some("orders"));
        assert_eq!(
            find_step_for_label(&proto.steps, "orders_v2", |_| false).map(|s| s.name.as_str()),
            Some("orders_ddl_rename")
        );
        // When a later `manage-ddl` step replaces an earlier step's table name,
        // `find_step_for_label` returns the replacing DDL step once recorded
        // (`!is_typed`), while pre-save (`is_typed == true`) does not shadow
        // the earlier step's distinct spine node.
        let replacing_view = parse_generated(
            "table_ddl_create_view",
            "-- generated: manage-ddl\n-- operation: {\"operation\":\"manage-ddl\",\"arguments\":{\"action\":\"create_view\",\"source\":\"orders_v2\",\"target\":\"orders_filtered\"}}\nCREATE OR REPLACE VIEW \"orders_filtered\" AS SELECT * FROM \"orders_v2\";\n",
        )
        .expect("replacing view parses");
        let mut with_replacement = proto.steps.clone();
        with_replacement.push(replacing_view);
        assert_eq!(
            find_step_for_label(&with_replacement, "orders_filtered", |_| false)
                .map(|s| s.name.as_str()),
            Some("table_ddl_create_view"),
            "recorded replacing DDL step wins for its produced table label"
        );
        assert_eq!(
            find_step_for_label(&with_replacement, "orders_filtered", |s| {
                s.name == "table_ddl_create_view"
            })
            .map(|s| s.name.as_str()),
            Some("orders_filtered"),
            "unsaved typed replacing DDL step does not shadow the earlier step node"
        );
        assert_eq!(
            find_step_for_label(&with_replacement, "table_ddl_create_view", |s| {
                s.name == "table_ddl_create_view"
            })
            .map(|s| s.name.as_str()),
            Some("table_ddl_create_view"),
            "unsaved typed replacing DDL step still matches its own step name"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_any_generated_accepts_leading_load_statements_and_collects_manifest_extensions() {
        let model = "-- generated: tokenise-text on docs\n\
                     -- operation: {\"operation\":\"tokenise-text\",\"on\":\"docs\",\"arguments\":{}}\n\
                     LOAD fts;\n\
                     LOAD textplot FROM query_farm;\n\
                     CREATE OR REPLACE TABLE \"docs_tokens\" AS\n\
                     SELECT * FROM \"docs\";\n";
        let step = parse_generated("docs_tokens", model).expect("leading LOADs parse cleanly");
        assert_eq!(step.name, "docs_tokens");
        assert_eq!(step.reads, vec!["docs".to_string()]);

        let dir = std::env::temp_dir().join(format!(
            "bf-generated-exts-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(dir.join("models")).expect("create models dir");
        std::fs::write(dir.join("docs.csv"), "id,body\n1,hello\n").expect("write csv");
        std::fs::write(
            dir.join(MODEL_PATH),
            "CREATE OR REPLACE TABLE \"docs\" AS SELECT * FROM read_csv('docs.csv');\n",
        )
        .expect("write load model");
        std::fs::write(dir.join("models/02_docs_tokens.sql"), model).expect("write step model");
        let manifest = format!(
            "name: ext_demo\n\
             extensions:\n\
             \x20 textplot:\n\
             \x20   v2.0.1:\n\
             \x20     osx_arm64: {}\n\
             steps:\n\
             \x20 - name: load\n\
             \x20   sql: {MODEL_PATH}\n\
             \x20   depends_on:\n\
             \x20     - docs.csv\n\
             \x20 - name: docs_tokens\n\
             \x20   sql: models/02_docs_tokens.sql\n\
             \x20   extensions:\n\
             \x20     - fts\n\
             \x20     - textplot\n",
            "a".repeat(64)
        );
        let proto = generated_protocol_in(&manifest, &dir)
            .expect("parse protocol")
            .expect("protocol recognised");
        assert_eq!(proto.steps.len(), 1);
        assert_eq!(
            proto.steps[0].extensions,
            vec!["fts".to_string(), "textplot".to_string()]
        );
        assert_eq!(
            crate::extensions_ensure::resolve_pin_for(
                &proto.extension_pins,
                "textplot",
                "v2.0.1",
                "osx_arm64"
            ),
            Some("a".repeat(64))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_generated_reads_the_text_and_vector_models_arc_writes() {
        let empty_reads = serde_json::Map::new();
        let mut model_reads = serde_json::Map::new();
        model_reads.insert("model".to_string(), serde_json::json!("topic_model"));

        let cases = [
            (
                "embed-text",
                "docs_embedded_body",
                &empty_reads,
                serde_json::json!({ "column": "body", "model_column": "embed_model" }),
                vec!["docs"],
            ),
            (
                "train-text-classifier",
                "docs_classifier_topic",
                &empty_reads,
                serde_json::json!({ "column": "body", "label_column": "topic" }),
                vec!["docs"],
            ),
            (
                "classify-text",
                "docs_classified_body",
                &empty_reads,
                serde_json::json!({ "column": "body", "categories": ["sport", "finance"] }),
                vec!["docs"],
            ),
            (
                "classify-text",
                "docs_classified_model",
                &model_reads,
                serde_json::json!({ "column": "body" }),
                vec!["docs", "topic_model"],
            ),
            (
                "search-text",
                "docs_searched",
                &empty_reads,
                serde_json::json!({ "columns": ["body"], "query": "climate policy", "limit": 10 }),
                vec!["docs"],
            ),
        ];

        for (long_name, step_name, reads, args, expected_reads) in cases {
            let args_map = args.as_object().expect("arguments object");
            let rendered = arc::spec::operation_model(&arc::spec::OperationRequest {
                long_name,
                name: step_name,
                on: Some("docs"),
                reads,
                arguments: args_map,
                description: None,
                stage: None,
                group: None,
                tags: &[],
                secrets: &[],
                connection: None,
            })
            .unwrap_or_else(|e| panic!("arc renders {long_name}: {e}"));
            let parsed = parse_generated(step_name, &rendered.model).unwrap_or_else(|e| {
                panic!(
                    "parse_generated accepts {long_name}: {e}\n{}",
                    rendered.model
                )
            });
            assert_eq!(parsed.name, step_name);
            assert_eq!(parsed.effect, StepEffect::Generated(long_name.to_string()));
            assert_eq!(parsed.reads, expected_reads);
        }
    }

    #[test]
    fn local_reader_ops_resolve_local_paths_and_leave_the_rest_to_run() {
        use brightfield_engine::{LocalReader, PreviewOp};
        let dir = Path::new("/protocols/p");
        let folder = tempfile::tempdir().expect("temp folder");
        for (long_name, reader, load) in [
            ("read-yaml", LocalReader::Yaml, "LOAD yaml;\n"),
            ("read-ods", LocalReader::Ods, "LOAD rusty_sheet;\n"),
            ("read-xml", LocalReader::Xml, "LOAD webbed;\n"),
            ("read-log", LocalReader::Log, ""),
            ("read-elements", LocalReader::Elements, "LOAD webbed;\n"),
        ] {
            let model = |path: &str| {
                format!(
                    "-- generated: {long_name}\n{load}CREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM {}('{path}');\n",
                    reader.function()
                )
            };
            assert!(is_file_read(long_name), "{long_name}");
            assert_eq!(
                file_read_op(long_name, &model("data/it''s.src"), Some(dir)),
                PreviewOp::ReadLocal {
                    reader,
                    path: dir.join("data/it's.src"),
                    model: model("/protocols/p/data/it''s.src"),
                },
                "{long_name}"
            );
            assert_eq!(
                file_read_op(long_name, &model("data/*.src"), Some(dir)),
                PreviewOp::ReadLocal {
                    reader,
                    path: dir.join("data/*.src"),
                    model: model("/protocols/p/data/*.src"),
                },
                "{long_name}"
            );
            for elsewhere in ["https://example.com/items.src", "~/items.src"] {
                assert!(
                    matches!(
                        file_read_op(long_name, &model(elsewhere), Some(dir)),
                        PreviewOp::NotPreviewed(ref why)
                            if why.contains(long_name)
                                && why.contains(&format!("Run reads {elsewhere}."))
                    ),
                    "{long_name} over {elsewhere}"
                );
            }
            assert!(
                matches!(
                    file_read_op(long_name, &model(&folder.path().to_string_lossy()), None),
                    PreviewOp::NotPreviewed(ref why)
                        if why.contains(long_name) && why.contains("not a folder")
                ),
                "{long_name} over a folder"
            );
            // Another reader's function is not this operation's read.
            assert!(
                matches!(
                    file_read_op(
                        long_name,
                        "CREATE OR REPLACE TABLE \"t\" AS\nSELECT *\nFROM read_parquet('a.parquet');\n",
                        Some(dir)
                    ),
                    PreviewOp::NotPreviewed(_)
                ),
                "{long_name} over another reader"
            );
        }
        assert!(!is_file_read("read-file"));
        assert!(!is_file_read("filter-rows"));
        assert_eq!(
            file_read_op("unpivot-columns", "SELECT 1", Some(dir)),
            PreviewOp::Model("SELECT 1".to_string())
        );
    }

    #[test]
    fn read_elements_arc_models_resolve_local_paths_for_html_and_xml() {
        use brightfield_engine::{LocalReader, PreviewOp};
        let dir = Path::new("/protocols/p");

        let html_model = arc_model(
            "read-elements",
            "table_elements",
            &serde_json::json!({
                "path": "raw/prices.html",
                "format": "html",
                "rows": "//table//tr",
                "fields": [
                    { "name": "item", "path": "td[1]" },
                    { "name": "price", "path": "td[2]", "type": "DOUBLE" }
                ]
            }),
        );
        let parsed_html =
            parse_generated("table_elements", &html_model).expect("html model parses");
        assert_eq!(
            parsed_html.effect,
            StepEffect::Generated("read-elements".to_string())
        );
        match file_read_op("read-elements", &html_model, Some(dir)) {
            PreviewOp::ReadLocal {
                reader,
                path,
                model,
            } => {
                assert_eq!(reader, LocalReader::Elements);
                assert_eq!(path, dir.join("raw/prices.html"));
                assert!(model.contains("read_text('/protocols/p/raw/prices.html')"));
            }
            other => panic!("expected ReadLocal for html, got {other:?}"),
        }

        let xml_model = arc_model(
            "read-elements",
            "table_xml_elements",
            &serde_json::json!({
                "path": "raw/catalog.xml",
                "format": "xml",
                "rows": "//ns:item",
                "fields": [
                    { "name": "sku", "path": "@sku" },
                    { "name": "title", "path": "ns:title" }
                ],
                "namespaces": [
                    { "prefix": "ns", "uri": "https://example.org/catalog" }
                ]
            }),
        );
        let parsed_xml =
            parse_generated("table_xml_elements", &xml_model).expect("xml model parses");
        assert_eq!(
            parsed_xml.effect,
            StepEffect::Generated("read-elements".to_string())
        );
        match file_read_op("read-elements", &xml_model, Some(dir)) {
            PreviewOp::ReadLocal {
                reader,
                path,
                model,
            } => {
                assert_eq!(reader, LocalReader::Elements);
                assert_eq!(path, dir.join("raw/catalog.xml"));
                assert!(model.contains("read_text('/protocols/p/raw/catalog.xml')"));
            }
            other => panic!("expected ReadLocal for xml, got {other:?}"),
        }

        let remote_model = arc_model(
            "read-elements",
            "table_remote",
            &serde_json::json!({
                "path": "https://example.org/page.html",
                "format": "html",
                "rows": "//tr",
                "fields": [{ "name": "val", "path": "." }]
            }),
        );
        assert!(matches!(
            file_read_op("read-elements", &remote_model, Some(dir)),
            PreviewOp::NotPreviewed(ref why) if why.contains("read-elements")
        ));
    }

    /// The model the pinned arc writes for the step `name` of `long_name`.
    fn arc_model(long_name: &str, name: &str, arguments: &serde_json::Value) -> String {
        let arguments = arguments.as_object().cloned().unwrap_or_default();
        arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name,
            on: None,
            reads: &serde_json::Map::new(),
            name,
            arguments: &arguments,
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
            connection: None,
        })
        .expect("arc writes the model")
        .model
    }

    #[test]
    fn parse_generated_reads_the_google_sheet_and_html_table_models_arc_writes() {
        use brightfield_engine::PreviewOp;
        const SHEET: &str = "1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs74OgvE2upms";
        let address =
            format!("https://docs.google.com/spreadsheets/d/{SHEET}/export?format=csv&gid=7");

        let sheet = arc_model(
            "read-google-sheet",
            "table_sheet",
            &serde_json::json!({ "sheet": SHEET, "gid": 7 }),
        );
        assert!(
            sheet.contains("LOAD httpfs;\nSELECT CASE WHEN "),
            "arc's model opens with its pre-check: {sheet}"
        );
        let step = parse_generated("table_sheet", &sheet).expect("read-google-sheet parses");
        assert_eq!(
            step.effect,
            StepEffect::Generated("read-google-sheet".into())
        );
        assert!(step.reads.is_empty());
        assert_eq!(step.on, "");
        assert!(matches!(
            file_read_op("read-google-sheet", &sheet, None),
            PreviewOp::NotPreviewed(ref why) if why.contains(&format!("Run reads {address}."))
        ));

        // The pre-check is admitted once, straight ahead of the step's own table.
        let create = "CREATE OR REPLACE TABLE \"table_sheet\" AS";
        let precheck = "SELECT CASE WHEN false THEN error('no') END;\n";
        let twice = sheet.replace(create, &format!("{precheck}{create}"));
        assert_ne!(twice, sheet);
        assert!(parse_generated("table_sheet", &twice).is_err());
        let dropped = sheet.replace(create, &format!("DROP TABLE raw;\n{create}"));
        assert!(parse_generated("table_sheet", &dropped).is_err());
        let other_table = sheet.replace("\"table_sheet\"", "\"other\"");
        assert!(parse_generated("table_sheet", &other_table).is_err());
        let second_create = format!("{sheet}CREATE OR REPLACE TABLE \"extra\" AS SELECT 1;\n");
        assert!(parse_generated("table_sheet", &second_create).is_err());
        // No other operation's model may open with a pre-check.
        let renamed = sheet.replace("-- generated: read-google-sheet", "-- generated: read-yaml");
        assert_ne!(renamed, sheet);
        assert!(parse_generated("table_sheet", &renamed).is_err());

        let page = arc_model(
            "read-html-table",
            "table_html",
            &serde_json::json!({ "path": "pages/rates.html", "table_number": 2 }),
        );
        assert!(
            page.contains("LOAD webbed;\nSET VARIABLE __arc_html = ("),
            "arc's model opens with its variable: {page}"
        );
        let step = parse_generated("table_html", &page).expect("read-html-table parses");
        assert_eq!(step.effect, StepEffect::Generated("read-html-table".into()));
        assert!(step.reads.is_empty());
        assert!(matches!(
            file_read_op("read-html-table", &page, Some(Path::new("/protocols/p"))),
            PreviewOp::NotPreviewed(ref why) if why.contains("Run reads pages/rates.html.")
        ));
        let other_table = page.replace("\"table_html\"", "\"other\"");
        assert!(parse_generated("table_html", &other_table).is_err());
    }

    #[test]
    fn parse_generated_accepts_geometry_always_xy_and_refuses_other_set() {
        let earth_measure = "\
-- generated: measure-geometry on places
LOAD spatial;
SET geometry_always_xy = true;
BEGIN TRANSACTION;
CREATE OR REPLACE TABLE \"places_measured_geom\" AS
SELECT *, ST_Area_Spheroid(geom) AS __arc_new_0
FROM places;
ALTER TABLE \"places_measured_geom\" RENAME COLUMN __arc_new_0 TO area;
COMMIT;
";
        let step = parse_generated("places_measured_geom", earth_measure)
            .expect("earth measure-geometry parses");
        assert_eq!(
            step.effect,
            StepEffect::Generated("measure-geometry".into())
        );
        assert_eq!(step.reads, vec!["places"]);

        let reverse_geocode = "\
-- generated: geocode-address on places, known
LOAD spatial;
SET geometry_always_xy = true;
SELECT CASE WHEN count(*) > 0 THEN error('clash') END
FROM duckdb_columns()
WHERE lower(table_name) = 'places';
BEGIN TRANSACTION;
CREATE OR REPLACE TABLE \"places_geocoded\" AS
SELECT *, 'x' AS __arc_new_0 FROM places;
ALTER TABLE \"places_geocoded\" RENAME COLUMN __arc_new_0 TO address;
COMMIT;
";
        let step = parse_generated("places_geocoded", reverse_geocode)
            .expect("reverse geocode-address parses");
        assert_eq!(step.effect, StepEffect::Generated("geocode-address".into()));
        assert_eq!(step.reads, vec!["places", "known"]);

        let bad_set = earth_measure.replace("SET geometry_always_xy = true;", "SET threads = 1;");
        assert!(
            parse_generated("places_measured_geom", &bad_set).is_err(),
            "arbitrary SET must still be refused"
        );
    }
}
