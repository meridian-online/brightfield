//! The operations `arc` holds, reached through the child runner.
//!
//! brightfield draws no operation's panel from its own knowledge. It asks
//! `arc operation describe <long name>` what the operation reads and takes,
//! and records a step with `arc operation record`, so the words, the
//! comparisons and the refusals are arc's. Each call runs the runner with an
//! argument list ([`arc_with_args`]), reads JSON from stdout, and treats
//! stderr as the refusal.
//!
//! **A description is read with its shapes.** [`describe`] keeps each value's shape
//! ([`ValueShape`]: a kind of SQL, a column's name, a list of them, a whole
//! number with its bounds, one word of a few, a path, or plain text), whether
//! it is required, which values go together
//! (`dedupe_rows_needs_its_key_and_order_together`), and, of each
//! table a step reads, whether it is one table or a list of them. A form reads
//! these, and what an operation takes stays arc's to say.
//!
//! **Save records through arc.** [`record_step`] runs `arc operation record`
//! for a [`StepRequest`]: the operation, the table it is recorded on, each
//! other table it reads under the role arc names for it (`--read
//! <role>=<table>`, a list role once per table, in order), and its values. arc
//! writes notes to stderr even when it records, and they are kept with what it
//! said ([`Recorded`]). [`record`] is the same call for a step that reads one
//! table. Each view applied in the grid's foot row is
//! recorded by [`record`] as `filter-rows` for the condition, then `sort-rows`
//! for the order on the condition's new table, so the same operation writes
//! the same file however it is recorded, and the Protocol's history shows who
//! recorded what. `--on` is the table the node in view makes (for a data file,
//! the load's table, not the step). Save asks for no name: the window names
//! each step by its effect, `<table>_<effect>_by_<column>`, with the column
//! DuckDB finds in the condition (see [`crate::generated::step_name_for`]).
//! A refusal is shown in arc's words and leaves the view applied and unsaved;
//! a part arc already recorded stays recorded, and the next Save records the
//! rest on the table it must go on.
//!
//! **Save also records the statements kept from the palette**, each through
//! [`record_sql`] (`arc sql record --name <name> -- <sql>`) under the name it
//! was kept with, in the order the views and statements were made. The
//! statement comes after `--`, which ends arc's options, so arc takes it as the
//! statement whatever text it opens with. arc writes a statement it reads as
//! an operation as that operation's generated step, and any other as
//! `models/NN_<name>.sql`: `CREATE OR REPLACE TABLE "<name>" AS` on its first
//! line, the statement as typed after it, and a final newline when it had
//! none.
//!
//! **A typed statement is asked of arc too, in this process.** [`recognise`]
//! calls arc's library for the answer `arc sql recognise` prints, and reports
//! whether arc reads the statement as a `filter-rows` (with its table and
//! condition as typed) or as another kind of statement, so the window leaves
//! the judging of SQL to arc. It is asked at each pause in the typing, and
//! starting a process for each would cost more than the reading does.
//!
//! **A description is fetched once per operation for the session**, off the
//! UI thread ([`Descriptions`]), because it cannot change while arc's pin is
//! fixed. With no runner, or a describe that fails, the foot row still asks
//! and the operation panel says why it has nothing to show.
//!
//! **An operator step's values are asked of arc per Protocol revision**
//! ([`describe_step`] and [`StepDescriptions`]): `arc step describe <step>`
//! returns the operator's description, each value set or in force, any data
//! bound worked out on the step's input, and what the step reads and writes
//! by role. Because editing the manifest or running the Protocol can change
//! those values and bounds, each ask carries a revision and an answer for an
//! older revision is dropped rather than returned.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::run::{arc_with_args, arc_with_args_unless_cancelled, Runner};

/// What `arc operation describe` says an operation is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationDescription {
    /// The operation's long name, as `arc operation list` prints it.
    pub long_name: String,
    /// The name an analyst reads, such as "Fill in missing values".
    pub title: String,
    /// One sentence saying what the operation gives the analyst.
    pub sentence: String,
    /// The words other tools use for the operation, in arc's order.
    pub aliases: Vec<arc::words::Alias>,
    /// One sentence saying what the operation does.
    pub summary: String,
    /// What the step reads: the table and the column.
    pub reads: Vec<Role>,
    /// What the operation takes, in the order of `serde_json::Map`: by key
    /// unless the build enables its `preserve_order` feature, which this crate
    /// does not ask for.
    pub parameters: Vec<Parameter>,
    /// The values arc takes together: each key with the keys it needs
    /// beside it, in key order, from the schema's `dependentRequired`.
    pub needed_together: Vec<(String, Vec<String>)>,
}

/// One thing a step reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    /// The role's name, such as `table`.
    pub name: String,
    /// What kind of thing it is, such as `table` or `column`.
    pub kind: String,
    /// Whether the step needs it.
    pub required: bool,
    /// arc's sentence for it.
    pub description: String,
    /// Whether the role takes several, given in order, and not one.
    pub list: bool,
    /// The fewest a list role takes; 0 when arc names no floor.
    pub min_items: usize,
}

/// The kind of SQL a value is, as arc's `x-kind` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlKind {
    /// A condition, as after `WHERE` or `ON`.
    Condition,
    /// An `ORDER BY` clause.
    Order,
    /// One expression.
    Expression,
    /// A list of expressions, as after `SELECT` or `GROUP BY`.
    SelectList,
    /// A list of expressions with no alias, as after `PARTITION BY`.
    Partition,
    /// A type's name.
    Type,
}

/// The shape of a value an operation takes, read from its JSON Schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueShape {
    /// SQL of one kind, recorded as written.
    Sql(SqlKind),
    /// One column's name: a name, not SQL, so it is given without quotes.
    Column,
    /// Several columns' names, which the command line joins with `,`.
    Columns,
    /// A whole number, with the bounds arc gives.
    Integer {
        /// The least it may be.
        minimum: Option<i64>,
        /// The most it may be.
        maximum: Option<i64>,
    },
    /// One word of those arc lists.
    Choice {
        /// The words, in arc's order.
        words: Vec<String>,
        /// The word arc takes when none is given.
        default: Option<String>,
    },
    /// A path or a URL to a file.
    Path,
    /// Where the step writes: a path or an address of a file or a folder.
    OutputPath,
    /// Text arc gives no kind.
    Text,
}

/// One value an operation takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    /// The key `--arg` takes, such as `where`.
    pub key: String,
    /// arc's sentence for it.
    pub description: String,
    /// The words arc offers for it: `x-comparisons` or `x-directions`, in
    /// arc's order. Empty when it offers none.
    pub offered: Vec<Offered>,
    /// What the value is.
    pub shape: ValueShape,
    /// Whether the step needs it.
    pub required: bool,
}

/// A word arc offers for a value, with the sign it is written as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    /// The word, such as `is not` or `ascending`.
    pub word: String,
    /// The sign it is written as, such as `!=` or `asc`.
    pub sign: String,
}

/// arc's refusal from its stderr: the text without its `error: ` prefix and
/// without surrounding whitespace.
fn refusal(stderr: &str) -> String {
    let trimmed = stderr.trim();
    trimmed
        .strip_prefix("error: ")
        .unwrap_or(trimmed)
        .to_string()
}

/// A directory the child may stand in for calls that read no Protocol:
/// `operation list` and `operation describe` ignore it, but a child needs one.
fn neutral_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// The long name of each SQL operation arc holds.
///
/// # Errors
///
/// arc's refusal, or why the runner could not be started or its answer read.
pub fn list_operations(runner: &Runner) -> Result<Vec<String>, String> {
    list_catalogue_by_kind(runner, "operation")
}

/// The name of each explorer-facing operator arc lists in `arc operation list`.
///
/// # Errors
///
/// arc's refusal, or why the runner could not be started or its answer read.
pub fn list_operators(runner: &Runner) -> Result<Vec<String>, String> {
    list_catalogue_by_kind(runner, "operator")
}

fn list_catalogue_by_kind(runner: &Runner, want_kind: &str) -> Result<Vec<String>, String> {
    let out = arc_with_args(runner, &neutral_dir(), &["operation", "list", "--json"]);
    if !out.succeeded {
        return Err(refusal(&out.stderr));
    }
    let value: serde_json::Value = serde_json::from_str(&out.stdout)
        .map_err(|e| format!("arc's list of operations did not read as JSON: {e}"))?;
    let entries = value
        .as_array()
        .ok_or("arc's list of operations was not an array")?;
    Ok(entries
        .iter()
        .filter(|e| {
            e.get("kind")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("operation")
                == want_kind
        })
        .filter_map(|e| e.get("long_name")?.as_str().map(str::to_string))
        .collect())
}

fn text(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn offered_in(property: &serde_json::Value) -> Vec<Offered> {
    ["x-comparisons", "x-directions"]
        .iter()
        .filter_map(|key| property.get(key)?.as_array())
        .flatten()
        .map(|o| Offered {
            word: text(o, "word"),
            sign: text(o, "sign"),
        })
        .collect()
}

/// A whole number of `property` under `key`. arc writes `limit-rows`' ceiling as
/// 9223372036854775807, which is `i64::MAX`; a bound past an `i64` is read as
/// no bound.
fn whole(property: &serde_json::Value, key: &str) -> Option<i64> {
    property.get(key).and_then(serde_json::Value::as_i64)
}

/// The shape a property's schema gives its value: its `enum` first, then its
/// `type` with its `x-kind`, and an array by its items' `x-kind`. A string
/// whose `x-kind` this build does not know is [`ValueShape::Text`], so a kind
/// a later arc adds is still typed and recorded as written.
fn shape_of(property: &serde_json::Value) -> ValueShape {
    if let Some(words) = property.get("enum").and_then(serde_json::Value::as_array) {
        return ValueShape::Choice {
            words: words
                .iter()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect(),
            default: property
                .get("default")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        };
    }
    let kind = |value: &serde_json::Value| {
        value
            .get("x-kind")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    match property.get("type").and_then(serde_json::Value::as_str) {
        Some("integer") => ValueShape::Integer {
            minimum: whole(property, "minimum"),
            maximum: whole(property, "maximum"),
        },
        Some("array") => match property.get("items").and_then(kind).as_deref() {
            Some("column") => ValueShape::Columns,
            _ => ValueShape::Text,
        },
        _ => match kind(property).as_deref() {
            Some("condition") => ValueShape::Sql(SqlKind::Condition),
            Some("order") => ValueShape::Sql(SqlKind::Order),
            Some("expression") => ValueShape::Sql(SqlKind::Expression),
            Some("select-list") => ValueShape::Sql(SqlKind::SelectList),
            Some("partition") => ValueShape::Sql(SqlKind::Partition),
            Some("type") => ValueShape::Sql(SqlKind::Type),
            Some("column") => ValueShape::Column,
            Some("path") => ValueShape::Path,
            Some("output_path") => ValueShape::OutputPath,
            _ => ValueShape::Text,
        },
    }
}

/// The strings of the array under `key`, or none.
fn strings(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_roles(value: &serde_json::Value, key: &str) -> Vec<Role> {
    value
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|roles| {
            roles
                .iter()
                .map(|r| Role {
                    name: text(r, "name"),
                    kind: text(r, "kind"),
                    required: r
                        .get("required")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    description: text(r, "description"),
                    list: r
                        .get("list")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    min_items: r
                        .get("min_items")
                        .and_then(serde_json::Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_aliases(value: &serde_json::Value) -> Vec<arc::words::Alias> {
    value
        .get("aliases")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let word = item.get("word")?.as_str()?.to_string();
                    let source = item
                        .get("source")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string);
                    Some(arc::words::Alias { word, source })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One upstream tool or library an operator wraps, as `arc operation describe`
/// reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorWrap {
    /// Short identifier (e.g. `"duckdb"`, `"splink"`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Upstream project URL.
    pub url: String,
    /// One-line explanation of how the operator uses it.
    pub use_text: String,
}

/// What `arc operation describe <operator>` says a packaged operator (`op:`
/// step) is, reads, writes, and takes in its `with:` JSON Schema.
#[derive(Clone, Debug, PartialEq)]
pub struct OperatorDescription {
    /// Bare operator name (e.g. `"parquet_export"`).
    pub long_name: String,
    /// Kind tag from arc (`"operator"`).
    pub kind: String,
    /// Stage tag from arc (`"connect"`, `"shape"`, `"model"`, or `"publish"`).
    pub stage: String,
    /// Installed major version string (e.g. `"1"`), empty if not reported.
    pub version: String,
    /// Catalogue title when explorer-facing; empty for internal operators.
    pub title: String,
    /// Catalogue one-line sentence when explorer-facing.
    pub sentence: String,
    /// Catalogue aliases when explorer-facing.
    pub aliases: Vec<arc::words::Alias>,
    /// Operator summary sentence.
    pub summary: String,
    /// Roles the operator reads.
    pub reads: Vec<Role>,
    /// Roles the operator writes.
    pub writes: Vec<Role>,
    /// Complete JSON Schema of the operator's `with:` block.
    pub with_schema: serde_json::Value,
    /// Upstream tools wrapped by the operator.
    pub wraps: Vec<OperatorWrap>,
    /// Example YAML snippet from arc's operator description.
    pub example: String,
}

impl OperatorDescription {
    /// Parse the JSON emitted by `arc operation describe <operator>`.
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` is not valid JSON, is not an object, does not
    /// carry `"kind": "operator"`, or lacks a `"with_schema"` object.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|e| format!("arc's operator description did not read as JSON: {e}"))?;
        if !value.is_object() {
            return Err("arc's operator description was not a JSON object".to_string());
        }
        let kind = text(&value, "kind");
        if kind != "operator" {
            let name = text(&value, "long_name");
            return Err(format!(
                "expected an operator description for {name}, got kind {kind:?}"
            ));
        }
        let with_schema = value
            .get("with_schema")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or_else(|| {
                let name = text(&value, "long_name");
                format!("arc's description of operator {name} lacked a with_schema object")
            })?;
        let wraps = value
            .get("wraps")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|w| OperatorWrap {
                        id: text(w, "id"),
                        name: text(w, "name"),
                        url: text(w, "url"),
                        use_text: text(w, "use"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            long_name: text(&value, "long_name"),
            kind,
            stage: text(&value, "stage"),
            version: text(&value, "version"),
            title: text(&value, "title"),
            sentence: text(&value, "sentence"),
            aliases: parse_aliases(&value),
            summary: text(&value, "summary"),
            reads: parse_roles(&value, "reads"),
            writes: parse_roles(&value, "writes"),
            with_schema,
            wraps,
            example: text(&value, "example"),
        })
    }
}

/// Ask `arc operation describe <op>` for an operator's description, including
/// its complete `with_schema`. Accepts either a bare name (`parquet_export`) or
/// a versioned reference (`parquet_export@1`, stripping `@...` for the describe
/// lookup).
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses, or why the
/// runner could not be started or its answer did not parse as an operator
/// description.
pub fn describe_operator(runner: &Runner, op_ref: &str) -> Result<OperatorDescription, String> {
    let bare = op_ref.split('@').next().unwrap_or(op_ref);
    let out = arc_with_args(runner, &neutral_dir(), &["operation", "describe", bare]);
    parse_operator_describe_output(&out)
}

fn describe_operator_unless_cancelled(
    runner: &Runner,
    op_ref: &str,
    cancelled: &AtomicBool,
) -> Option<Result<OperatorDescription, String>> {
    let bare = op_ref.split('@').next().unwrap_or(op_ref);
    let out = arc_with_args_unless_cancelled(
        runner,
        &neutral_dir(),
        &["operation", "describe", bare],
        cancelled,
    )?;
    Some(parse_operator_describe_output(&out))
}

fn parse_operator_describe_output(
    out: &crate::run::ArcOutput,
) -> Result<OperatorDescription, String> {
    if !out.succeeded {
        return Err(refusal(&out.stderr));
    }
    OperatorDescription::parse(&out.stdout)
}

/// What `long_name` reads and takes, as `arc operation describe` says.
///
/// Run with the system temp directory as its working directory, since the call
/// reads no Protocol.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (an unknown name),
/// or why the runner could not be started or its answer read.
pub fn describe(runner: &Runner, long_name: &str) -> Result<OperationDescription, String> {
    let out = arc_with_args(
        runner,
        &neutral_dir(),
        &["operation", "describe", long_name],
    );
    parse_operation_describe_output(long_name, &out)
}

fn describe_unless_cancelled(
    runner: &Runner,
    long_name: &str,
    cancelled: &AtomicBool,
) -> Option<Result<OperationDescription, String>> {
    let out = arc_with_args_unless_cancelled(
        runner,
        &neutral_dir(),
        &["operation", "describe", long_name],
        cancelled,
    )?;
    Some(parse_operation_describe_output(long_name, &out))
}

fn parse_operation_describe_output(
    long_name: &str,
    out: &crate::run::ArcOutput,
) -> Result<OperationDescription, String> {
    if !out.succeeded {
        return Err(refusal(&out.stderr));
    }
    let value: serde_json::Value = serde_json::from_str(&out.stdout)
        .map_err(|e| format!("arc's description of {long_name} did not read as JSON: {e}"))?;
    let reads = parse_roles(&value, "reads");
    let schema = value.get("parameters").unwrap_or(&serde_json::Value::Null);
    let required = strings(schema, "required");
    let needed_together = schema
        .get("dependentRequired")
        .and_then(serde_json::Value::as_object)
        .map(|needs| {
            needs
                .iter()
                .map(|(key, beside)| {
                    let beside = beside.as_array().into_iter().flatten();
                    (
                        key.clone(),
                        beside
                            .filter_map(|b| b.as_str().map(str::to_string))
                            .collect(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let parameters = value
        .pointer("/parameters/properties")
        .and_then(serde_json::Value::as_object)
        .map(|props| {
            props
                .iter()
                .map(|(key, p)| Parameter {
                    key: key.clone(),
                    description: text(p, "description"),
                    offered: offered_in(p),
                    shape: shape_of(p),
                    required: required.contains(key),
                })
                .collect()
        })
        .unwrap_or_default();
    let aliases = parse_aliases(&value);
    Ok(OperationDescription {
        long_name: text(&value, "long_name"),
        title: text(&value, "title"),
        sentence: text(&value, "sentence"),
        aliases,
        summary: text(&value, "summary"),
        reads,
        parameters,
        needed_together,
    })
}

/// What arc makes of a typed SQL statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recognised {
    /// A filter of one table: the table it reads and the condition as typed.
    FilterRows {
        /// The table the statement reads.
        on: String,
        /// The `WHERE` condition, as arc echoes it.
        condition: String,
    },
    /// An operation brightfield does not hand to the foot row, or none.
    Other,
}

/// How long arc may take to say what a statement is. It parses the text and
/// reads no data, so only a very long statement could take this long.
pub const RECOGNISE_DEADLINE: Duration = Duration::from_secs(10);

/// Ask arc whether `sql` is an operation it holds, waiting no longer than
/// [`RECOGNISE_DEADLINE`].
///
/// arc is asked through its library, in this process, and gives the answer
/// `arc sql recognise` prints. It parses the text and runs none of it. A
/// caller on the UI thread would hold up a frame, so ask from a worker.
///
/// # Errors
///
/// arc's refusal (text DuckDB cannot parse, or more than one statement), that
/// it did not answer in time, or that a `filter-rows` answer lacked its
/// condition.
pub fn recognise(sql: &str) -> Result<Recognised, String> {
    recognise_until(sql, RECOGNISE_DEADLINE, || false)
}

/// [`recognise`], waiting no longer than `deadline`, and ending the reading
/// once `stopped` answers true. arc asks between one parse and the next.
///
/// # Errors
///
/// As [`recognise`], and when it was stopped.
pub(crate) fn recognise_until(
    sql: &str,
    deadline: Duration,
    stopped: impl Fn() -> bool,
) -> Result<Recognised, String> {
    let started = Instant::now();
    let ended = || stopped() || started.elapsed() >= deadline;
    let read = arc::spec::recognise_statement(sql, &ended).map_err(|e| {
        if ended() {
            "arc did not say what the statement is in time".to_string()
        } else {
            e.to_string()
        }
    })?;
    match read {
        Some(read) if read.long_name == "filter-rows" => {
            match read
                .arguments
                .get("where")
                .and_then(serde_json::Value::as_str)
            {
                Some(condition) => Ok(Recognised::FilterRows {
                    on: read.on,
                    condition: condition.to_string(),
                }),
                None => {
                    Err("arc read the statement as filter-rows without its condition".to_string())
                }
            }
        }
        _ => Ok(Recognised::Other),
    }
}

/// One step asked of `arc operation record`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRequest {
    /// The operation's long name.
    pub long_name: String,
    /// The table the step is recorded on (`--on`); `None` for an operation
    /// that reads no table, as `read-file` does.
    pub on: Option<String>,
    /// Each other table the step reads, as `(role, table)`. A list role is
    /// given once per table, in the order arc is to read them.
    pub reads: Vec<(String, String)>,
    /// The values, as `(key, value)`. A list of columns is its names joined by
    /// `,`, arc's command-line form.
    pub args: Vec<(String, String)>,
}

/// What arc said when it recorded a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    /// arc's stdout, trimmed.
    pub said: String,
    /// The lines of arc's stderr that open with `note: `, without that prefix,
    /// in arc's order.
    pub notes: Vec<String>,
}

/// The notes in `stderr`: each line that opens with `note: `, without it.
fn notes_in(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|line| line.trim().strip_prefix("note: "))
        .map(str::to_string)
        .collect()
}

/// Optional manifest metadata passed to `arc operation record` or `arc sql record`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepMetadata<'a> {
    /// Analytical stage written as `stage:`.
    pub stage: Option<&'a str>,
    /// Optional group written as `group:`.
    pub group: Option<&'a str>,
    /// Short tags written under `tags:`.
    pub tags: &'a [&'a str],
}

impl StepMetadata<'_> {
    fn push_args<'b>(&'b self, argv: &mut Vec<&'b str>) {
        if let Some(stage) = self.stage {
            argv.push("--stage");
            argv.push(stage);
        }
        if let Some(group) = self.group {
            argv.push("--group");
            argv.push(group);
        }
        for tag in self.tags {
            argv.push("--tag");
            argv.push(tag);
        }
    }
}

/// Record `request` as a step named `name` in the Protocol in `dir`: `arc
/// operation record <long name> [--on <table>] [--read <role>=<table>]… --name
/// <name> [--arg <key>=<value>]…`. arc runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses, with the folder
/// untouched (`a_refused_request_returns_arcs_words_and_writes_nothing`), or
/// why the runner could not be started.
pub fn record_step(
    runner: &Runner,
    dir: &Path,
    name: &str,
    request: &StepRequest,
) -> Result<Recorded, String> {
    record_step_with_history(runner, dir, name, request, None)
}

/// [`record_step`], attaching optional manifest metadata (`stage`, `group`, `tags`).
///
/// # Errors
///
/// As [`record_step`].
pub fn record_step_with_metadata(
    runner: &Runner,
    dir: &Path,
    name: &str,
    request: &StepRequest,
    metadata: &StepMetadata<'_>,
) -> Result<Recorded, String> {
    record_step_with_history_and_metadata(runner, dir, name, request, None, metadata, &[])
}

/// [`record_step`], naming each top-level secret the step reads when it runs
/// (`--secret <name>`), which arc writes on the step under `secrets:`. arc
/// refuses a name the Protocol file does not declare under its own `secrets:`.
///
/// # Errors
///
/// As [`record_step`].
pub fn record_step_with_secrets(
    runner: &Runner,
    dir: &Path,
    name: &str,
    request: &StepRequest,
    secrets: &[String],
) -> Result<Recorded, String> {
    record_step_with_history_and_metadata(
        runner,
        dir,
        name,
        request,
        None,
        &StepMetadata::default(),
        secrets,
    )
}

/// The variable arc reads the folder of its history snapshots from, in place
/// of the one under the home folder.
const HISTORY_DIR_ENV: &str = "ARCFORM_HISTORY_DIR";

/// [`record_step`], with arc's history snapshots of the Protocol kept under
/// `history` when one is given, in place of the folder under the home folder
/// arc keeps them in. A recording into a folder that is thrown away gives a
/// folder inside it, so its snapshots go with it
/// (`a_recording_keeps_its_history_where_it_is_told` in
/// `tests/operation_descriptions.rs`).
///
/// # Errors
///
/// As [`record_step`].
#[doc(hidden)]
pub fn record_step_with_history(
    runner: &Runner,
    dir: &Path,
    name: &str,
    request: &StepRequest,
    history: Option<&Path>,
) -> Result<Recorded, String> {
    record_step_with_history_and_metadata(
        runner,
        dir,
        name,
        request,
        history,
        &StepMetadata::default(),
        &[],
    )
}

fn record_step_with_history_and_metadata(
    runner: &Runner,
    dir: &Path,
    name: &str,
    request: &StepRequest,
    history: Option<&Path>,
    metadata: &StepMetadata<'_>,
    secrets: &[String],
) -> Result<Recorded, String> {
    let reads: Vec<String> = request
        .reads
        .iter()
        .map(|(role, table)| format!("{role}={table}"))
        .collect();
    let pairs: Vec<String> = request
        .args
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let mut argv: Vec<&str> = vec!["operation", "record", &request.long_name];
    if let Some(on) = &request.on {
        argv.push("--on");
        argv.push(on);
    }
    for read in &reads {
        argv.push("--read");
        argv.push(read);
    }
    argv.push("--name");
    argv.push(name);
    for pair in &pairs {
        argv.push("--arg");
        argv.push(pair);
    }
    metadata.push_args(&mut argv);
    for secret in secrets {
        argv.push("--secret");
        argv.push(secret);
    }
    let store = history.map_or(brightfield_protocol::HistoryStore::Arcform, |h| {
        brightfield_protocol::HistoryStore::At(h.to_path_buf())
    });
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(&store, dir);
    // No `--dir`: the child stands in `dir`, and arc's default is its working
    // directory. Passing `dir` too would resolve a relative one twice.
    let env: Vec<(&str, &Path)> = history.map(|h| (HISTORY_DIR_ENV, h)).into_iter().collect();
    let out = crate::run::arc_with_args_and_env(runner, dir, &argv, &env);
    if out.succeeded {
        snap.finish();
        Ok(Recorded {
            said: out.stdout.trim().to_string(),
            notes: notes_in(&out.stderr),
        })
    } else {
        Err(refusal(&out.stderr))
    }
}

/// Record `operation` as a step named `name` on the table `on`, in the
/// Protocol in `dir`, with `args` as `--arg key=value`: [`record_step`] for a
/// step that reads one table. arc runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses, with the folder
/// untouched, or why the runner could not be started.
pub fn record(
    runner: &Runner,
    dir: &Path,
    operation: &str,
    on: &str,
    name: &str,
    args: &[(&str, &str)],
) -> Result<String, String> {
    let request = StepRequest {
        long_name: operation.to_string(),
        on: Some(on.to_string()),
        reads: Vec::new(),
        args: args
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    };
    record_step(runner, dir, name, &request).map(|recorded| recorded.said)
}

/// Record the statement `sql` as the step `name` at the end of the Protocol in
/// `dir`, as `arc sql record` writes it. arc runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses, with the folder
/// untouched, or why the runner could not be started.
pub fn record_sql(runner: &Runner, dir: &Path, sql: &str, name: &str) -> Result<String, String> {
    record_sql_with_metadata(runner, dir, sql, name, &StepMetadata::default())
}

/// Record the statement `sql` as the step `name` with optional manifest
/// metadata (`stage`, `group`, `tags`) at the end of the Protocol in `dir`.
///
/// # Errors
///
/// As [`record_sql`].
pub fn record_sql_with_metadata(
    runner: &Runner,
    dir: &Path,
    sql: &str,
    name: &str,
    metadata: &StepMetadata<'_>,
) -> Result<String, String> {
    // No `--dir`, for the reason `record` gives. The statement follows `--`,
    // so text that opens with `-` is not read as a flag.
    let mut argv: Vec<&str> = vec!["sql", "record", "--name", name];
    metadata.push_args(&mut argv);
    argv.push("--");
    argv.push(sql);
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(
        &brightfield_protocol::HistoryStore::Arcform,
        dir,
    );
    let out = arc_with_args(runner, dir, &argv);
    if out.succeeded {
        snap.finish();
        Ok(out.stdout.trim().to_string())
    } else {
        Err(refusal(&out.stderr))
    }
}

/// Rewrite the SQL model file for an existing `sql:`, `check:`, or `measure:`
/// step named `step` in the Protocol in `dir` through
/// `arc sql rewrite --step <step> -- <sql>`. Preserves the step's name, its
/// position in `arcform.yaml`, and a history checkpoint of the replaced file.
/// Runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (with the folder
/// untouched), or why the runner could not be started.
pub fn rewrite_sql(runner: &Runner, dir: &Path, step: &str, sql: &str) -> Result<String, String> {
    // No `--dir`, for the reason `record` gives. The statement follows `--`,
    // so text that opens with `-` (such as a leading SQL comment) is not read
    // as a flag.
    let out = arc_with_args(runner, dir, &["sql", "rewrite", "--step", step, "--", sql]);
    if out.succeeded {
        Ok(out.stdout.trim().to_string())
    } else {
        Err(refusal(&out.stderr))
    }
}

/// Move the step named `step` immediately before `before` in `arcform.yaml`
/// through `arc edit-protocol reorder steps name=<step> before=<before>`.
/// Preserves every other byte of the manifest and records a history checkpoint.
/// Runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (with the folder
/// untouched), or why the runner could not be started.
pub fn reorder_step_before(
    runner: &Runner,
    dir: &Path,
    step: &str,
    before: &str,
) -> Result<String, String> {
    let from = format!("name={step}");
    let to = format!("before={before}");
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(
        &brightfield_protocol::HistoryStore::Arcform,
        dir,
    );
    let out = arc_with_args(
        runner,
        dir,
        &["edit-protocol", "reorder", "steps", &from, &to],
    );
    if out.succeeded {
        snap.finish();
        Ok(out.stdout.trim().to_string())
    } else {
        Err(refusal(&out.stderr))
    }
}
/// Record an operator step (`op: <op_ref>`) named `name` with `with:` JSON into
/// the Protocol in `dir` through `arc operator record`. Runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (with the folder
/// untouched), or why `with` could not be serialised or the runner could not be
/// started.
pub fn record_operator(
    runner: &Runner,
    dir: &Path,
    op_ref: &str,
    name: &str,
    with: &serde_json::Value,
    description: Option<&str>,
) -> Result<Recorded, String> {
    record_operator_with_history(runner, dir, op_ref, name, with, description, None)
}

/// [`record_operator`], directing arc's history snapshots into `history` when
/// given.
///
/// # Errors
///
/// As [`record_operator`].
#[doc(hidden)]
pub fn record_operator_with_history(
    runner: &Runner,
    dir: &Path,
    op_ref: &str,
    name: &str,
    with: &serde_json::Value,
    description: Option<&str>,
    history: Option<&Path>,
) -> Result<Recorded, String> {
    let with_json = serde_json::to_string(with)
        .map_err(|e| format!("could not serialise operator with: block: {e}"))?;
    let mut argv: Vec<&str> = vec![
        "operator", "record", op_ref, "--name", name, "--with", &with_json,
    ];
    if let Some(desc) = description.map(str::trim).filter(|d| !d.is_empty()) {
        argv.push("--description");
        argv.push(desc);
    }
    let store = history.map_or(brightfield_protocol::HistoryStore::Arcform, |h| {
        brightfield_protocol::HistoryStore::At(h.to_path_buf())
    });
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(&store, dir);
    let env: Vec<(&str, &Path)> = history.map(|h| (HISTORY_DIR_ENV, h)).into_iter().collect();
    let out = crate::run::arc_with_args_and_env(runner, dir, &argv, &env);
    if out.succeeded {
        snap.finish();
        Ok(Recorded {
            said: out.stdout.trim().to_string(),
            notes: notes_in(&out.stderr),
        })
    } else {
        Err(refusal(&out.stderr))
    }
}

/// How [`update_operator`] handles an existing operator step's `description:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptionUpdate<'a> {
    /// Preserve any existing `description:` line untouched.
    Keep,
    /// Set or replace `description:` with this one-line text.
    Set(&'a str),
    /// Clear any existing `description:` (`--clear-description`).
    Clear,
}

/// Update an existing operator step's `with:` block (and optionally its
/// `description:`) in place through `arc operator update`, preserving
/// surrounding manifest comments and sibling steps. Runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (with the folder
/// untouched), or why `with` could not be serialised or the runner could not be
/// started.
pub fn update_operator(
    runner: &Runner,
    dir: &Path,
    step: &str,
    with: &serde_json::Value,
    description: DescriptionUpdate<'_>,
) -> Result<Recorded, String> {
    update_operator_with_history(runner, dir, step, with, description, None)
}

/// [`update_operator`], directing arc's history snapshots into `history` when
/// given.
///
/// # Errors
///
/// As [`update_operator`].
#[doc(hidden)]
pub fn update_operator_with_history(
    runner: &Runner,
    dir: &Path,
    step: &str,
    with: &serde_json::Value,
    description: DescriptionUpdate<'_>,
    history: Option<&Path>,
) -> Result<Recorded, String> {
    let with_json = serde_json::to_string(with)
        .map_err(|e| format!("could not serialise operator with: block: {e}"))?;
    let mut argv: Vec<&str> = vec!["operator", "update", "--step", step, "--with", &with_json];
    match description {
        DescriptionUpdate::Keep => {}
        DescriptionUpdate::Set(desc) => {
            argv.push("--description");
            argv.push(desc);
        }
        DescriptionUpdate::Clear => {
            argv.push("--clear-description");
        }
    }
    let store = history.map_or(brightfield_protocol::HistoryStore::Arcform, |h| {
        brightfield_protocol::HistoryStore::At(h.to_path_buf())
    });
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(&store, dir);
    let env: Vec<(&str, &Path)> = history.map(|h| (HISTORY_DIR_ENV, h)).into_iter().collect();
    let out = crate::run::arc_with_args_and_env(runner, dir, &argv, &env);
    if out.succeeded {
        snap.finish();
        Ok(Recorded {
            said: out.stdout.trim().to_string(),
            notes: notes_in(&out.stderr),
        })
    } else {
        Err(refusal(&out.stderr))
    }
}

/// What [`update_step`] does with the `secrets:` of the step it rewrites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretsUpdate<'a> {
    /// Leave the step's `secrets:` as they are.
    Keep,
    /// Name these top-level secrets in place of any the step names
    /// (`--secret`).
    Set(&'a [String]),
    /// Name none (`--clear-secrets`). The Protocol file's own `secrets:` are
    /// left as they are, since another step may read them.
    Clear,
}

/// Rewrite the saved step `step`, one an operation made, as `request` asks:
/// `arc operation update --step <step> --operation <long name> [--on <table>]
/// [--read <role>=<table>]… [--arg <key>=<value>]…`. The step keeps its name,
/// its place in the Protocol file and its model's file, and the comments
/// round it are kept. Naming the operation makes `request` the whole of what
/// the step records, so a value `request` leaves out is one the step no longer
/// holds. arc runs nothing.
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses, with the folder
/// untouched: a step whose SQL is no longer what arc wrote for it is one, or
/// why the runner could not be started.
pub fn update_step(
    runner: &Runner,
    dir: &Path,
    step: &str,
    request: &StepRequest,
    secrets: SecretsUpdate<'_>,
) -> Result<Recorded, String> {
    update_step_with_history(runner, dir, step, request, secrets, None)
}

/// [`update_step`], directing arc's history snapshots into `history` when
/// given.
///
/// # Errors
///
/// As [`update_step`].
#[doc(hidden)]
pub fn update_step_with_history(
    runner: &Runner,
    dir: &Path,
    step: &str,
    request: &StepRequest,
    secrets: SecretsUpdate<'_>,
    history: Option<&Path>,
) -> Result<Recorded, String> {
    let reads: Vec<String> = request
        .reads
        .iter()
        .map(|(role, table)| format!("{role}={table}"))
        .collect();
    let pairs: Vec<String> = request
        .args
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let mut argv: Vec<&str> = vec![
        "operation",
        "update",
        "--step",
        step,
        "--operation",
        &request.long_name,
    ];
    if let Some(on) = &request.on {
        argv.push("--on");
        argv.push(on);
    }
    for read in &reads {
        argv.push("--read");
        argv.push(read);
    }
    for pair in &pairs {
        argv.push("--arg");
        argv.push(pair);
    }
    match secrets {
        SecretsUpdate::Keep => {}
        SecretsUpdate::Set(names) => {
            for name in names {
                argv.push("--secret");
                argv.push(name);
            }
        }
        SecretsUpdate::Clear => argv.push("--clear-secrets"),
    }
    let store = history.map_or(brightfield_protocol::HistoryStore::Arcform, |h| {
        brightfield_protocol::HistoryStore::At(h.to_path_buf())
    });
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(&store, dir);
    let env: Vec<(&str, &Path)> = history.map(|h| (HISTORY_DIR_ENV, h)).into_iter().collect();
    let out = crate::run::arc_with_args_and_env(runner, dir, &argv, &env);
    if out.succeeded {
        snap.finish();
        Ok(Recorded {
            said: out.stdout.trim().to_string(),
            notes: notes_in(&out.stderr),
        })
    } else {
        Err(refusal(&out.stderr))
    }
}

/// Format `text` as a double-quoted single-line YAML scalar, escaping control
/// characters and Unicode line separators so the value round-trips verbatim on
/// one line.
fn yaml_double_quoted(text: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Format `text` as a safe single-line YAML scalar: bare when it starts with
/// an ASCII letter or underscore, uses plain identifier/path bytes, and is not
/// a YAML boolean or null keyword; double-quoted with escapes when it contains
/// a control character or line separator; single-quoted otherwise so
/// numeric-looking strings such as `2024`, `1.5`, `0x10`, or `1e3` stay
/// strings rather than deserialising as numbers.
pub(crate) fn yaml_scalar(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let reserved = matches!(
        lower.as_str(),
        "" | "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "y" | "n" | "~"
    );
    let starts_word = text
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_');
    let plain = !reserved
        && starts_word
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'));
    if plain {
        text.to_string()
    } else if text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        yaml_double_quoted(text)
    } else {
        format!("'{}'", text.replace('\'', "''"))
    }
}

/// Detect the leading spaces before `- ` on the first block-sequence item under
/// top-level `steps:` in `manifest_text`, defaulting to two spaces.
pub(crate) fn steps_sequence_indent(manifest_text: &str) -> String {
    let mut in_steps = false;
    for line in manifest_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_steps {
            if line == "steps:" || line.starts_with("steps: ") {
                in_steps = true;
            }
            continue;
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if line[spaces..].starts_with("- ") || line[spaces..] == *"-" {
            return " ".repeat(spaces);
        }
        if spaces == 0 {
            break;
        }
    }
    "  ".to_string()
}

/// Choose a free relative path under `checks/` for the check step `name`,
/// never overwriting an existing file on disk.
fn free_check_file(dir: &Path, name: &str) -> Result<String, String> {
    let mut stem: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while stem.contains("__") {
        stem = stem.replace("__", "_");
    }
    let stem = stem.trim_matches('_');
    let stem = if stem.is_empty() { "check" } else { stem };
    for suffix in 1u32.. {
        let rel = if suffix == 1 {
            format!("checks/{stem}.sql")
        } else {
            format!("checks/{stem}_{suffix}.sql")
        };
        let path = own_file(dir, &rel).ok_or_else(|| format!("invalid check file path: {rel}"))?;
        if !path.exists() {
            return Ok(rel);
        }
    }
    Err("could not pick a free path under checks/".to_string())
}

/// **Record a `check:` step into the Protocol in `dir` through arc**: writes
/// `checks/<name>.sql` with the query and appends the step (`name`, `check`,
/// `risk`, and `severity: warn` when warning) to `arcform.yaml` via
/// `arc edit-protocol`, which validates the manifest and records a history
/// checkpoint while preserving every other byte.
///
/// If arc refuses the manifest edit, the newly written SQL file is removed so
/// no orphan file is left behind.
///
/// # Errors
///
/// Validation errors (empty/invalid name, multiline or empty risk, non-query
/// SQL), I/O errors, or arc's refusal without its `error: ` prefix.
pub fn record_check(
    runner: &Runner,
    dir: &Path,
    name: &str,
    sql: &str,
    risk: &str,
    severity: crate::generated::CheckSeverity,
) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.contains(':') || name.chars().any(char::is_whitespace) {
        return Err("check step name must be non-empty and contain no spaces or ':'".to_string());
    }
    let risk = risk.trim();
    if risk.is_empty() || risk.contains('\n') || risk.contains('\r') {
        return Err("risk must be one non-empty line".to_string());
    }
    let sql = sql.trim();
    if sql.is_empty() {
        return Err("check query cannot be empty".to_string());
    }
    brightfield_engine::read_only_statement(sql)?;

    let manifest_path = dir.join("arcform.yaml");
    let manifest_text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest = brightfield_protocol::parse_manifest_str(&manifest_text)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;

    let rel_path = free_check_file(dir, name)?;
    let full_path =
        own_file(dir, &rel_path).ok_or_else(|| format!("invalid check file path: {rel_path}"))?;
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let body = format!("{sql}\n");
    std::fs::write(&full_path, &body).map_err(|e| format!("{}: {e}", full_path.display()))?;

    let indent = steps_sequence_indent(&manifest_text);
    let mut item = format!(
        "{indent}- name: {}\n{indent}  check: {}\n{indent}  risk: {}\n",
        yaml_scalar(name),
        yaml_scalar(&rel_path),
        yaml_scalar(risk),
    );
    if severity == crate::generated::CheckSeverity::Warn {
        item.push_str(&format!("{indent}  severity: warn\n"));
    }

    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(
        &brightfield_protocol::HistoryStore::Arcform,
        dir,
    );
    // top level: a new check step appends to the top-level step list (replacing an empty list).
    let out = if manifest.top_level_steps().is_empty() {
        let replacement = format!("\n{}", item.trim_end_matches('\n'));
        arc_with_args(
            runner,
            dir,
            &["edit-protocol", "replace", "steps", &replacement],
        )
    } else {
        arc_with_args(runner, dir, &["edit-protocol", "append", "steps", &item])
    };
    if out.succeeded {
        snap.finish();
        Ok(rel_path)
    } else {
        let _ = std::fs::remove_file(&full_path);
        Err(refusal(&out.stderr))
    }
}

/// What [`remove_step`] did to the Protocol.
#[derive(Debug, PartialEq, Eq)]
pub enum StepRemoval {
    /// The step was not in `arcform.yaml`, such as one an agent took out meanwhile, and nothing
    /// was written.
    Gone,
    /// `arcform.yaml` changed while the step was being removed, so the steps read after arc's
    /// delete are not the steps read before it less the step, and the manifest could not be put
    /// back as arc found it. No file was deleted. `missing` names the steps of the read before that
    /// the read after does not hold, in their earlier order, or is `None` when the read after does
    /// not load.
    NotPutBack {
        /// The steps missing now compared with the read before, when the read after loads.
        missing: Option<Vec<String>>,
    },
    /// The step is out of `arcform.yaml`, and no other step was added or taken out. `left_behind`
    /// says why its SQL file could not be deleted, naming it, when it could not: the removal stands
    /// even then (`a_sql_file_that_cannot_be_deleted_is_left_with_a_notice`).
    Removed {
        /// The file left behind and why, when its delete failed.
        left_behind: Option<String>,
    },
}

/// The sentence a removal says when `arcform.yaml` changed under it, so that arc's delete did not
/// take out exactly the step it was asked for, and the manifest was put back as arc found it.
pub const CHANGED_MEANWHILE: &str = "The Protocol changed while the step was being removed, so it was not removed. Save again to remove it from the Protocol as it is now.";

/// The `SpecEdit` path to the step (or block) named `step` in `manifest`:
/// `steps[name=<step>]` for a top-level entry, and
/// `steps[name=<block>].steps[name=<step>]` for a step inside a block.
/// `None` when `manifest` holds no such step.
#[must_use]
pub fn step_path(manifest: &arc::spec::Manifest, step: &str) -> Option<Vec<arc::spec::PathPart>> {
    if let Some(block) = manifest.block_of(step) {
        return Some(vec![
            arc::spec::PathPart::from("steps"),
            arc::spec::PathPart::Named(block.name.clone()),
            arc::spec::PathPart::from("steps"),
            arc::spec::PathPart::Named(step.to_string()),
        ]);
    }
    // top level: checks whether `step` is a top-level step or block after checking nested steps.
    manifest
        .top_level_steps()
        .iter()
        .any(|s| s.name == step)
        .then(|| {
            vec![
                arc::spec::PathPart::from("steps"),
                arc::spec::PathPart::Named(step.to_string()),
            ]
        })
}

/// Format a `PathPart` slice as the `arc edit-protocol` CLI path string.
fn cli_path(parts: &[arc::spec::PathPart]) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            arc::spec::PathPart::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(k);
            }
            arc::spec::PathPart::Index(i) => {
                out.push('[');
                out.push_str(&i.to_string());
                out.push(']');
            }
            arc::spec::PathPart::Named(name) => {
                out.push_str("[name=");
                out.push_str(name);
                out.push(']');
            }
        }
    }
    out
}

/// **Remove the step `name` from the Protocol in `dir`, through arc**: `arc edit-protocol delete
/// steps[name=<name>]` (or `steps[name=<block>].steps[name=<name>]` for a step inside a block),
/// which takes the step's entry out of `arcform.yaml` with the comment flush above it,
/// leaves every other byte as it was, checks the result still loads before it writes, and keeps the
/// state it replaces in the Protocol's history. arc refuses a result a later step's `depends_on`
/// breaks, and the folder is then left as it was.
///
/// An agent may write `arcform.yaml` between our read and arc's own read, or after arc's write.
/// So the manifest is read immediately before arc is asked, and read again after, and there are
/// three outcomes:
///
/// - **Removed.** The steps read after are exactly the steps read before, in order, less `name`:
///   [`StepRemoval::Removed`] (`removing_a_typed_sql_step_is_a_draft_until_save`). The SQL file
///   `name` named in the read before is deleted, unless a step still in the manifest names it too.
///   A file outside the Protocol's folder is never deleted: only a path inside it, written relative
///   to it, is the step's own.
/// - **Refused and put back.** Any other read after, when arc's history holds exactly two entries
///   new since before the delete and the file is byte-identical to the newer of them, which is
///   arc's save of what it wrote. The manifest is restored from the older, arc's checkpoint of what
///   it read, which holds any write that landed before arc read
///   (`a_removal_is_not_applied_when_the_manifest_changes_under_it`). No file is deleted.
/// - **Refused and not put back.** Any other read after, when the history does not show that or
///   the file has been written since arc's save: [`StepRemoval::NotPutBack`], with the steps
///   missing now (`an_agent_write_after_the_delete_is_not_put_back`). No file is deleted.
///
/// # Errors
///
/// Why the manifest could not be read before the delete, arc's refusal without its `error: `
/// prefix, or [`CHANGED_MEANWHILE`] when the delete was refused and the manifest was put back.
pub fn remove_step(runner: &Runner, dir: &Path, name: &str) -> Result<StepRemoval, String> {
    let manifest_path = dir.join("arcform.yaml");
    let read = || -> Result<brightfield_protocol::Manifest, String> {
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
        brightfield_protocol::parse_manifest_str(&text)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))
    };
    let before = read()?;
    // Removing the only step inside a block would leave an empty block (which arc
    // refuses), so delete the enclosing block entry instead.
    let target_name = before
        .block_of(name)
        .filter(|block| block.steps.as_ref().is_some_and(|inner| inner.len() <= 1))
        .map_or(name, |block| block.name.as_str());
    let Some(parts) = step_path(&before, target_name) else {
        return Ok(StepRemoval::Gone);
    };
    let before_steps = before.in_run_order();
    // Removing a block removes both the block and its inner steps.
    let removed_names: std::collections::BTreeSet<&str> = before_steps
        .iter()
        .filter(|s| {
            s.name == target_name
                || before
                    .block_of(&s.name)
                    .is_some_and(|block| block.name == target_name)
        })
        .map(|s| s.name.as_str())
        .collect();
    // The history as it stands, so the entries arc's delete adds are known for its own.
    let snap = brightfield_protocol::protocol_history::ProtocolSnapshot::begin(
        &brightfield_protocol::HistoryStore::Arcform,
        dir,
    );
    let history_before = history_ids(runner, dir);
    let path = cli_path(&parts);
    let out = arc_with_args(runner, dir, &["edit-protocol", "delete", &path]);
    if !out.succeeded {
        // Another writer may have removed or renamed the step between our read
        // and arc's delete by name; report the concurrent edit plainly.
        if read()
            .ok()
            .is_some_and(|now| step_path(&now, name).is_none())
        {
            return Err(CHANGED_MEANWHILE.to_string());
        }
        return Err(refusal(&out.stderr));
    }
    let after = read().ok();
    let expected: Vec<&str> = before_steps
        .iter()
        .map(|s| s.name.as_str())
        .filter(|n| !removed_names.contains(*n))
        .collect();
    if let Some(after) = &after {
        let after_steps = after.in_run_order();
        let left: Vec<&str> = after_steps.iter().map(|s| s.name.as_str()).collect();
        let block_unchanged = target_name == name
            || block_still_held_sole_step(
                runner,
                dir,
                history_before.as_deref(),
                target_name,
                name,
            );
        if left == expected && block_unchanged {
            let mut left_behind = None;
            for step in before_steps
                .iter()
                .filter(|s| removed_names.contains(s.name.as_str()))
            {
                let model = step
                    .sql
                    .as_deref()
                    .or(step.check.as_deref())
                    .or(step.measure.as_deref());
                let still_named = after_steps.iter().any(|s| {
                    s.sql.as_deref() == model
                        || s.check.as_deref() == model
                        || s.measure.as_deref() == model
                });
                if let Some(why) = delete_model(dir, model.filter(|_| !still_named)) {
                    if left_behind.is_none() {
                        left_behind = Some(why);
                    }
                }
            }
            snap.finish();
            return Ok(StepRemoval::Removed { left_behind });
        }
    }
    if restore_before_delete(runner, dir, history_before.as_deref()) {
        return Err(CHANGED_MEANWHILE.to_string());
    }
    let missing = after.map(|after| {
        let after_steps = after.in_run_order();
        before_steps
            .iter()
            .filter(|s| !after_steps.iter().any(|a| a.name == s.name))
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    });
    eprintln!(
        "{}: the Protocol changed while {name} was being removed, and it could not be put back",
        manifest_path.display()
    );
    Ok(StepRemoval::NotPutBack { missing })
}

/// Delete the SQL file `model` names inside `dir`, when it names one: why it could not be, naming
/// it, when the delete failed. A file already gone is no failure.
fn delete_model(dir: &Path, model: Option<&str>) -> Option<String> {
    let file = own_file(dir, model?)?;
    match std::fs::remove_file(&file) {
        Ok(()) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("{}: {e}", file.display())),
    }
}

/// The ids of the Protocol's history entries, oldest first, or `None` when the history cannot be
/// read.
fn history_ids(runner: &Runner, dir: &Path) -> Option<Vec<String>> {
    let out = arc_with_args(runner, dir, &["history", "list", "--json"]);
    if !out.succeeded {
        return None;
    }
    let entries = serde_json::from_str::<Vec<serde_json::Value>>(&out.stdout).ok()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| entry.get("id").and_then(serde_json::Value::as_str))
            .map(str::to_owned)
            .collect(),
    )
}

/// Verify from arc's pre-delete history checkpoint that deleting `block` on behalf
/// of removing its sole inner step `step` did not also sweep away another inner step
/// added concurrently between our read and arc's delete.
fn block_still_held_sole_step(
    runner: &Runner,
    dir: &Path,
    before: Option<&[String]>,
    block: &str,
    step: &str,
) -> bool {
    let Some(before) = before else {
        return false;
    };
    let Some(ids) = history_ids(runner, dir) else {
        return false;
    };
    let Some(checkpoint) = delete_checkpoint(before, &ids) else {
        return false;
    };
    let shown = arc_with_args(runner, dir, &["history", "show", checkpoint]);
    if !shown.succeeded {
        return false;
    }
    let Ok(manifest) = brightfield_protocol::parse_manifest_str(&shown.stdout) else {
        return false;
    };
    let sole = manifest
        .blocks()
        .find(|b| b.name == block)
        .and_then(|b| b.steps.as_deref())
        .is_some_and(|inner| inner.len() == 1 && inner[0].name == step);
    sole
}

/// **Put `arcform.yaml` back as arc found it before the delete**, through `arc history restore`,
/// which checkpoints what it replaces. Answers whether the manifest was put back.
///
/// It restores when the history shows the delete's own two entries and no other new one
/// ([`delete_entries`], `a_wrong_step_removed_is_put_back_when_the_history_is_full`), and the file is still byte-identical to the newer of them, arc's save of
/// what it wrote: any other history or file means someone else wrote too, and nothing is restored.
/// The restore is from the older, arc's checkpoint of what it read.
fn restore_before_delete(runner: &Runner, dir: &Path, before: Option<&[String]>) -> bool {
    let Some(before) = before else {
        return false;
    };
    let Some(ids) = history_ids(runner, dir) else {
        return false;
    };
    let Some((checkpoint, save)) = delete_entries(before, &ids) else {
        return false;
    };
    let saved = arc_with_args(runner, dir, &["history", "show", save]);
    if !saved.succeeded {
        return false;
    }
    let Ok(now) = std::fs::read(dir.join("arcform.yaml")) else {
        return false;
    };
    if now != saved.stdout.as_bytes() {
        return false;
    }
    arc_with_args(runner, dir, &["history", "restore", checkpoint]).succeeded
}

/// **The two history entries a single edit added**, older then newer, when the history read
/// before it was `before` and is `ids` now: exactly two ids are new, they are the last two, and the
/// ids before them are a suffix of `before`. arc keeps a bounded history and prunes it from the
/// oldest end, so the entries an edit pushed out are missing from the front, never from the middle.
/// `None` when the history shows another edit's entries as well, or one new entry, or an entry gone
/// from the middle (`any_other_history_shows_no_single_edit`).
fn delete_entries<'a>(before: &[String], ids: &'a [String]) -> Option<(&'a str, &'a str)> {
    let [kept @ .., older, newer] = ids else {
        return None;
    };
    let new = |id: &String| !before.contains(id);
    (new(older) && new(newer) && before.ends_with(kept)).then_some((older, newer))
}

/// The pre-delete history checkpoint id for a single `arc edit-protocol delete`
/// (`delete_checkpoint_handles_deduplicated_checkpoint`).
///
/// Normally `arc` records two new entries (checkpoint then save, [`delete_entries`]).
/// When `arcform.yaml` already matched the newest history entry before the delete,
/// `arc` skips the duplicate checkpoint and records a single new save entry; in that
/// case the entry right before the save (the newest entry of `before`) holds the
/// text `arc` read.
fn delete_checkpoint<'a>(before: &[String], ids: &'a [String]) -> Option<&'a str> {
    if let Some((checkpoint, _)) = delete_entries(before, ids) {
        return Some(checkpoint);
    }
    let [kept @ .., save] = ids else {
        return None;
    };
    let is_new = !before.contains(save);
    (is_new && !kept.is_empty() && before.ends_with(kept))
        .then(|| kept.last().map(String::as_str))
        .flatten()
}

/// The file `relative` names inside `dir`, when it is a path inside it written relative to it:
/// no root, no drive, and no `..`.
fn own_file(dir: &Path, relative: &str) -> Option<std::path::PathBuf> {
    use std::path::Component;
    let path = Path::new(relative);
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        .then(|| dir.join(path))
}

/// What `arc step describe` says about one operator step of a Protocol:
/// the operator's summary, every value the operator takes (what the step
/// sets, what is in force, its range, choices, end labels and any data
/// bound), and what the step reads and writes by role.
#[derive(Clone, Debug, PartialEq)]
pub struct StepValues {
    /// The step's name in `arcform.yaml`.
    pub step: String,
    /// The operator's name, such as `umap_project`.
    pub operator: String,
    /// One sentence saying what the operator does.
    pub summary: String,
    /// The values the operator takes, in the order of `serde_json::Map`
    /// (arc's order when the build enables `preserve_order`, else by key).
    pub values: Vec<StepValue>,
    /// What the step reads, by role, with the value given in `with:`.
    pub reads: Vec<RoleGiven>,
    /// What the step writes, by role, with the value given in `with:`.
    pub writes: Vec<RoleGiven>,
}

/// One value an operator takes, alongside what a step sets and what arc
/// works out will be in force when it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct StepValue {
    /// The key under `with:`, such as `neighbors`.
    pub key: String,
    /// The first sentence of arc's description of the value.
    pub sentence: String,
    /// The rest of arc's description after the first sentence, when there is more.
    pub more: Option<String>,
    /// The value the step sets in `with:`, or `None` when left out.
    pub set: Option<serde_json::Value>,
    /// The value arc will run with (the set value, or the default bounded by the data).
    pub in_force: Option<serde_json::Value>,
    /// Numeric limits from the operator's JSON Schema, when it states a lower limit.
    pub range: Option<Range>,
    /// The options of an `enum` value, in arc's order; empty when not a choice.
    pub choices: Vec<String>,
    /// Two words naming the low and high ends of a range (`x-ends`), when arc gives them.
    pub ends: Option<(String, String)>,
    /// A data-dependent upper limit worked out on the input the step reads, when applicable.
    pub bound: Option<Bound>,
    /// arc's refusal sentence when the set value exceeds `bound`.
    pub past_bound: Option<String>,
}

/// Numeric limits declared on a parameter's JSON Schema.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    /// The lower limit (`minimum`).
    pub lower: f64,
    /// The upper limit (`maximum` or `exclusiveMaximum`), when the schema states one.
    pub upper: Option<f64>,
    /// Whether `upper` comes from `exclusiveMaximum` rather than `maximum`.
    pub upper_exclusive: bool,
}

/// A data-dependent upper limit arc works out on a step's input file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    /// The upper limit worked out from the input's rows, or `None` when it could not be counted.
    pub at_most: Option<u64>,
    /// The row count of the input file, or `None` when it could not be counted.
    pub rows: Option<u64>,
    /// The input path the step names for the bounded role.
    pub path: String,
    /// The step in the Protocol that writes `path`, when one does.
    pub writer: Option<String>,
    /// Whether a run would run `writer` now: `Some(true)` when stale, `Some(false)` when clean,
    /// or `None` when no step writes `path` or a precondition or locked run state leaves it
    /// undecided.
    pub writer_stale: Option<bool>,
    /// Why the bound could not be counted (for example a remote URL or glob), when `at_most` is
    /// `None`.
    pub reason: Option<String>,
}

/// One role a step reads or writes, with the path or columns the step gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleGiven {
    /// The role's name, such as `input`, `columns` or `fit`.
    pub name: String,
    /// What kind of thing the role names, such as `file` or `column`.
    pub kind: String,
    /// Whether the operator requires the role.
    pub required: bool,
    /// The value written under the role's key in `with:`, or `None` when left out.
    pub given: Option<serde_json::Value>,
}

/// Split `raw` into its first sentence and the remainder after it, if any.
///
/// A sentence ends at `.`, `?` or `!` followed by whitespace, skipping
/// `e.g.` and `i.e.` so abbreviations do not cut a sentence in half.
fn split_first_sentence(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    for (i, ch) in trimmed.char_indices() {
        if !matches!(ch, '.' | '?' | '!') {
            continue;
        }
        let next = i + ch.len_utf8();
        let Some(after) = trimmed.get(next..) else {
            continue;
        };
        if !after.starts_with(char::is_whitespace) {
            continue;
        }
        if ch == '.' && ends_with_abbreviation(&trimmed[..=i]) {
            continue;
        }
        let rest = after.trim_start();
        if rest.is_empty() {
            return (trimmed.to_string(), None);
        }
        return (trimmed[..=i].to_string(), Some(rest.to_string()));
    }
    (trimmed.to_string(), None)
}

fn ends_with_abbreviation(prefix: &str) -> bool {
    for abbr in ["e.g.", "i.e."] {
        if prefix.len() < abbr.len() {
            continue;
        }
        let start = prefix.len() - abbr.len();
        if !prefix.is_char_boundary(start) {
            continue;
        }
        if prefix[start..].eq_ignore_ascii_case(abbr) {
            let before = prefix[..start].chars().next_back();
            if before.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | ',' | ';')) {
                return true;
            }
        }
    }
    false
}

fn range_of(property: &serde_json::Value) -> Option<Range> {
    let lower = property
        .get("minimum")
        .and_then(serde_json::Value::as_f64)?;
    let (upper, upper_exclusive) = match (
        property.get("maximum").and_then(serde_json::Value::as_f64),
        property
            .get("exclusiveMaximum")
            .and_then(serde_json::Value::as_f64),
    ) {
        (Some(max), Some(ex)) if ex <= max => (Some(ex), true),
        (Some(max), _) => (Some(max), false),
        (None, Some(ex)) => (Some(ex), true),
        (None, None) => (None, false),
    };
    Some(Range {
        lower,
        upper,
        upper_exclusive,
    })
}

fn ends_of(property: &serde_json::Value) -> Option<(String, String)> {
    let items = property.get("x-ends")?.as_array()?;
    if items.len() != 2 {
        return None;
    }
    Some((
        items[0].as_str()?.to_string(),
        items[1].as_str()?.to_string(),
    ))
}

fn bound_of(entry: &serde_json::Value) -> Option<Bound> {
    let obj = entry.get("bound")?.as_object()?;
    Some(Bound {
        at_most: obj.get("at_most").and_then(serde_json::Value::as_u64),
        rows: obj.get("rows").and_then(serde_json::Value::as_u64),
        path: obj
            .get("path")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        writer: obj
            .get("writer")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        writer_stale: obj.get("writer_stale").and_then(serde_json::Value::as_bool),
        reason: obj
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    })
}

fn roles_given(
    description: &serde_json::Value,
    direction: &str,
    roles: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Vec<RoleGiven> {
    description
        .get(direction)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|r| {
                    let name = text(r, "name");
                    let given = roles
                        .and_then(|map| map.get(&name))
                        .filter(|v| !v.is_null())
                        .cloned();
                    RoleGiven {
                        name,
                        kind: text(r, "kind"),
                        required: r
                            .get("required")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        given,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_step_values(step: &str, stdout: &str) -> Result<StepValues, String> {
    let value: serde_json::Value = serde_json::from_str(stdout)
        .map_err(|e| format!("arc's description of step {step} did not read as JSON: {e}"))?;
    if !value.is_object() {
        return Err(format!(
            "arc's description of step {step} was not a JSON object"
        ));
    }
    let description = value.get("description").unwrap_or(&serde_json::Value::Null);
    let roles = value.get("roles").and_then(serde_json::Value::as_object);
    let value_entries = value.get("values").and_then(serde_json::Value::as_object);

    let values = description
        .pointer("/parameters/properties")
        .and_then(serde_json::Value::as_object)
        .map(|props| {
            props
                .iter()
                .map(|(key, prop)| {
                    let (sentence, more) = split_first_sentence(&text(prop, "description"));
                    let entry = value_entries
                        .and_then(|map| map.get(key))
                        .unwrap_or(&serde_json::Value::Null);
                    StepValue {
                        key: key.clone(),
                        sentence,
                        more,
                        set: entry.get("set").filter(|v| !v.is_null()).cloned(),
                        in_force: entry.get("in_force").filter(|v| !v.is_null()).cloned(),
                        range: range_of(prop),
                        choices: strings(prop, "enum"),
                        ends: ends_of(prop),
                        bound: bound_of(entry),
                        past_bound: entry
                            .get("past_bound")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(StepValues {
        step: text(&value, "step"),
        operator: text(&value, "operator"),
        summary: text(description, "summary"),
        values,
        reads: roles_given(description, "reads", roles),
        writes: roles_given(description, "writes", roles),
    })
}

/// What `arc step describe` says about the operator step `step` of the
/// Protocol in `dir`: the operator's description, each value set or in force,
/// any data bound worked out on its input, and its read and write roles
/// (`the_runner_answers_for_the_fixture` in `tests/step_values_read.rs`).
///
/// # Errors
///
/// arc's stderr without its `error: ` prefix when it refuses (a missing step,
/// a non-operator step, an unknown operator, or a Protocol that does not load),
/// or why the runner could not be started or its answer read.
pub fn describe_step(runner: &Runner, dir: &Path, step: &str) -> Result<StepValues, String> {
    // No `--dir`: the child stands in `dir`, and arc's default is its working
    // directory. Passing `dir` too would resolve a relative one twice.
    let out = arc_with_args(runner, dir, &["step", "describe", step]);
    if !out.succeeded {
        return Err(refusal(&out.stderr));
    }
    parse_step_values(step, &out.stdout)
}

fn describe_step_unless_cancelled(
    runner: &Runner,
    dir: &Path,
    step: &str,
    cancelled: &AtomicBool,
) -> Option<Result<StepValues, String>> {
    let out = arc_with_args_unless_cancelled(runner, dir, &["step", "describe", step], cancelled)?;
    if !out.succeeded {
        return Some(Err(refusal(&out.stderr)));
    }
    Some(parse_step_values(step, &out.stdout))
}

/// Where one description stands, as [`Descriptions::get`] and
/// [`StepDescriptions::get`] report it.
#[derive(Debug, PartialEq, Eq)]
pub enum DescriptionState<'a, T = OperationDescription> {
    /// The child has been asked and has not answered. A caller draws nothing
    /// for it yet and asks again on a later frame.
    Pending,
    /// arc's description.
    Ready(&'a T),
    /// Why there is none: arc's refusal, or why the runner could not be
    /// started. Kept for the session in [`Descriptions`], or for the revision
    /// in [`StepDescriptions`].
    Failed(&'a str),
}

enum Entry<T> {
    Asked(Receiver<Result<T, String>>),
    Answered(Result<T, String>),
}

/// Upper bound on concurrent background `arc describe` workers per cache, so
/// frame-1 prefetching does not spawn dozens of simultaneous `arc` child
/// processes while still keeping a single hanging runner from stalling siblings.
const MAX_DESCRIPTION_WORKERS: usize = 4;

/// Bounded wait when dropping a [`DescriptionPool`]: long enough for workers
/// killing an active `arc` child to exit cleanly, and short enough that a
/// worker held in external I/O does not stall process exit
/// (`descriptions_drop_cancels_children_and_does_not_block_on_held_model_check`
/// in `tests/finetype_helper.rs`).
const DESCRIPTION_DROP_GRACE: Duration = Duration::from_millis(250);

type PoolJob = Box<dyn FnOnce(&AtomicBool) + Send>;

struct PoolInner {
    queue: VecDeque<PoolJob>,
    /// Workers currently executing a job (not idle waiting on `cv`).
    busy_workers: usize,
}

struct PoolState {
    inner: Mutex<PoolInner>,
    cv: Condvar,
    cancelled: AtomicBool,
}

/// Decrements [`PoolInner::busy_workers`] when a job returns or unwinds.
struct BusyGuard<'a>(&'a PoolState);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        let mut inner = self
            .0
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.busy_workers = inner.busy_workers.saturating_sub(1);
    }
}

/// Small on-demand worker pool for background `arc describe` calls, cancelling
/// queued asks and killing active `arc` children on drop.
struct DescriptionPool {
    state: Arc<PoolState>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl DescriptionPool {
    fn new() -> Self {
        Self {
            state: Arc::new(PoolState {
                inner: Mutex::new(PoolInner {
                    queue: VecDeque::new(),
                    busy_workers: 0,
                }),
                cv: Condvar::new(),
                cancelled: AtomicBool::new(false),
            }),
            workers: Vec::new(),
        }
    }

    fn enqueue(&mut self, job: PoolJob) {
        let (queue_len, busy_workers) = {
            let mut inner = self
                .state
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.state.cancelled.load(Ordering::Acquire) {
                return;
            }
            inner.queue.push_back(job);
            (inner.queue.len(), inner.busy_workers)
        };
        self.workers.retain(|w| !w.is_finished());
        let idle_or_starting = self.workers.len().saturating_sub(busy_workers);
        if self.workers.len() < MAX_DESCRIPTION_WORKERS && queue_len > idle_or_starting {
            let state = Arc::clone(&self.state);
            if let Ok(handle) = std::thread::Builder::new()
                .name("operation-describe".to_string())
                .spawn(move || loop {
                    let job = {
                        let mut inner = state
                            .inner
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        loop {
                            if state.cancelled.load(Ordering::Acquire) {
                                return;
                            }
                            if let Some(job) = inner.queue.pop_front() {
                                inner.busy_workers += 1;
                                break job;
                            }
                            inner = state
                                .cv
                                .wait(inner)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                    };
                    let _busy = BusyGuard(&state);
                    job(&state.cancelled);
                })
            {
                self.workers.push(handle);
            }
        }
        self.state.cv.notify_one();
    }

    fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::SeqCst);
        let mut inner = self
            .state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.queue.clear();
        self.state.cv.notify_all();
    }
}

impl Drop for DescriptionPool {
    fn drop(&mut self) {
        self.cancel();
        let until = Instant::now() + DESCRIPTION_DROP_GRACE;
        for worker in self.workers.drain(..) {
            while !worker.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

/// The descriptions fetched this session, one per operation.
///
/// `arc` does not change what it says of an operation while the pin is fixed,
/// so each is asked once. A failed describe is kept too, with its message.
///
/// The ask runs on a bounded worker pool, because [`Descriptions::get`] is
/// called once a frame and a runner that hangs must not freeze the window. The
/// wake given to [`Descriptions::with_wake`] is called when an answer arrives,
/// so a window can ask egui for a repaint; with none, callers poll.
/// A child that hangs stays [`DescriptionState::Pending`] while the window goes on drawing.
#[derive(Default)]
pub struct Descriptions {
    by_name: BTreeMap<String, Entry<OperationDescription>>,
    operators_by_name: BTreeMap<String, Entry<OperatorDescription>>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pool: Option<DescriptionPool>,
}

impl std::fmt::Debug for Descriptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Descriptions")
            .field("asked", &self.by_name.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Descriptions {
    /// A cache that calls `wake` from the worker when an answer arrives.
    #[must_use]
    pub fn with_wake(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            by_name: BTreeMap::new(),
            operators_by_name: BTreeMap::new(),
            wake: Some(Arc::new(wake)),
            pool: None,
        }
    }

    /// A cache pre-populated with descriptions already read from the pinned
    /// runner, so a test process that opens many windows does not spawn a
    /// fresh `arc describe` child per operation on every window's first frame.
    #[must_use]
    pub fn from_ready(ready: BTreeMap<String, OperationDescription>) -> Self {
        Self {
            by_name: ready
                .into_iter()
                .map(|(name, desc)| (name, Entry::Answered(Ok(desc))))
                .collect(),
            operators_by_name: BTreeMap::new(),
            wake: None,
            pool: None,
        }
    }

    /// Signal queued and in-flight description asks to stop without blocking.
    pub fn cancel(&mut self) {
        if let Some(pool) = &self.pool {
            pool.cancel();
        }
    }

    /// The state of `long_name`'s description, starting the ask on the first
    /// call (`descriptions_are_pending_then_ready_and_a_failure_is_kept`).
    pub fn get(&mut self, runner: &Runner, long_name: &str) -> DescriptionState<'_> {
        if !self.by_name.contains_key(long_name) {
            let (tx, rx) = mpsc::channel();
            let runner = runner.clone();
            let name = long_name.to_string();
            let wake = self.wake.clone();
            self.pool
                .get_or_insert_with(DescriptionPool::new)
                .enqueue(Box::new(move |cancelled| {
                    if let Some(answer) = describe_unless_cancelled(&runner, &name, cancelled) {
                        let _ = tx.send(answer);
                        if let Some(wake) = wake {
                            wake();
                        }
                    }
                }));
            self.by_name.insert(long_name.to_string(), Entry::Asked(rx));
        }
        let entry = self.by_name.get_mut(long_name).expect("just inserted");
        if let Entry::Asked(rx) = entry {
            match rx.try_recv() {
                Ok(answer) => *entry = Entry::Answered(answer),
                Err(TryRecvError::Empty) => return DescriptionState::Pending,
                Err(TryRecvError::Disconnected) => {
                    *entry = Entry::Answered(Err(format!(
                        "the ask for {long_name} stopped without an answer"
                    )));
                }
            }
        }
        match entry {
            Entry::Answered(Ok(d)) => DescriptionState::Ready(d),
            Entry::Answered(Err(e)) => DescriptionState::Failed(e),
            Entry::Asked(_) => DescriptionState::Pending,
        }
    }

    /// The state of `op_ref`'s operator description (keyed by bare operator
    /// name), starting the worker ask on the first call.
    pub fn get_operator(
        &mut self,
        runner: &Runner,
        op_ref: &str,
    ) -> DescriptionState<'_, OperatorDescription> {
        let bare = op_ref.split('@').next().unwrap_or(op_ref);
        if !self.operators_by_name.contains_key(bare) {
            let (tx, rx) = mpsc::channel();
            let runner = runner.clone();
            let name = bare.to_string();
            let wake = self.wake.clone();
            self.pool
                .get_or_insert_with(DescriptionPool::new)
                .enqueue(Box::new(move |cancelled| {
                    if let Some(answer) =
                        describe_operator_unless_cancelled(&runner, &name, cancelled)
                    {
                        let _ = tx.send(answer);
                        if let Some(wake) = wake {
                            wake();
                        }
                    }
                }));
            self.operators_by_name
                .insert(bare.to_string(), Entry::Asked(rx));
        }
        let entry = self.operators_by_name.get_mut(bare).expect("just inserted");
        if let Entry::Asked(rx) = entry {
            match rx.try_recv() {
                Ok(answer) => *entry = Entry::Answered(answer),
                Err(TryRecvError::Empty) => return DescriptionState::Pending,
                Err(TryRecvError::Disconnected) => {
                    *entry = Entry::Answered(Err(format!(
                        "the ask for {bare} stopped without an answer"
                    )));
                }
            }
        }
        match entry {
            Entry::Answered(Ok(d)) => DescriptionState::Ready(d),
            Entry::Answered(Err(e)) => DescriptionState::Failed(e),
            Entry::Asked(_) => DescriptionState::Pending,
        }
    }
}

struct StepEntry {
    revision: u64,
    state: Entry<StepValues>,
}

/// The operator step descriptions fetched for open Protocols, keyed by
/// `(dir, step)` and tagged with the revision they were asked under.
///
/// Unlike [`Descriptions`], a step's values change when the manifest is edited
/// or a run finishes, so each call passes a `revision` the window bumps on
/// those events. An entry asked under any other revision, whether still in
/// flight or already settled, is dropped and asked again
/// (`an_answer_for_an_older_revision_is_not_given` in
/// `tests/step_values_read.rs`).
#[derive(Default)]
pub struct StepDescriptions {
    entries: BTreeMap<(PathBuf, String), StepEntry>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    pool: Option<DescriptionPool>,
}

impl std::fmt::Debug for StepDescriptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepDescriptions")
            .field(
                "asked",
                &self
                    .entries
                    .iter()
                    .map(|((dir, step), entry)| (dir, step, entry.revision))
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl StepDescriptions {
    /// A cache that calls `wake` from the worker when an answer arrives.
    #[must_use]
    pub fn with_wake(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            entries: BTreeMap::new(),
            wake: Some(Arc::new(wake)),
            pool: None,
        }
    }

    /// Signal queued and in-flight step description asks to stop without blocking.
    pub fn cancel(&mut self) {
        if let Some(pool) = &self.pool {
            pool.cancel();
        }
    }

    /// The state of `step`'s values in `dir` at `revision`, starting a worker
    /// ask when no entry matches that revision.
    pub fn get(
        &mut self,
        runner: &Runner,
        dir: &Path,
        step: &str,
        revision: u64,
    ) -> DescriptionState<'_, StepValues> {
        let key = (dir.to_path_buf(), step.to_string());
        let stale = self
            .entries
            .get(&key)
            .is_none_or(|entry| entry.revision != revision);
        if stale {
            self.entries.remove(&key);
            let (tx, rx) = mpsc::channel();
            let runner = runner.clone();
            let dir = dir.to_path_buf();
            let name = step.to_string();
            let wake = self.wake.clone();
            self.pool
                .get_or_insert_with(DescriptionPool::new)
                .enqueue(Box::new(move |cancelled| {
                    if let Some(answer) =
                        describe_step_unless_cancelled(&runner, &dir, &name, cancelled)
                    {
                        if let (Ok(()), Some(wake)) = (tx.send(answer), wake) {
                            wake();
                        }
                    }
                }));
            self.entries.insert(
                key,
                StepEntry {
                    revision,
                    state: Entry::Asked(rx),
                },
            );
            return DescriptionState::Pending;
        }
        let entry = self.entries.get_mut(&key).expect("checked present");
        if let Entry::Asked(rx) = &entry.state {
            match rx.try_recv() {
                Ok(answer) => entry.state = Entry::Answered(answer),
                Err(TryRecvError::Empty) => return DescriptionState::Pending,
                Err(TryRecvError::Disconnected) => {
                    entry.state = Entry::Answered(Err(format!(
                        "the ask for step {step} stopped without an answer"
                    )));
                }
            }
        }
        match &entry.state {
            Entry::Answered(Ok(values)) => DescriptionState::Ready(values),
            Entry::Answered(Err(err)) => DescriptionState::Failed(err),
            Entry::Asked(_) => DescriptionState::Pending,
        }
    }

    /// Drop every cached and in-flight step description.
    pub fn forget(&mut self) {
        self.entries.clear();
        self.pool = None;
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;

    #[test]
    fn a_path_read_and_a_path_written_are_two_shapes() {
        let shape = |kind: &str| shape_of(&serde_json::json!({"type": "string", "x-kind": kind}));
        assert_eq!(shape("path"), ValueShape::Path);
        assert_eq!(shape("output_path"), ValueShape::OutputPath);
        assert_eq!(shape("a_later_kind"), ValueShape::Text);
    }
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_string()).collect()
    }

    #[test]
    fn a_single_edits_two_entries_are_found_after_the_history_is_pruned() {
        let before = ids(&["a", "b", "c", "d"]);
        // Nothing pruned.
        assert_eq!(
            delete_entries(&before, &ids(&["a", "b", "c", "d", "x", "y"])),
            Some(("x", "y"))
        );
        // The bound reached: the oldest two pruned to make room.
        assert_eq!(
            delete_entries(&before, &ids(&["c", "d", "x", "y"])),
            Some(("x", "y"))
        );
        // A history that started empty.
        assert_eq!(delete_entries(&[], &ids(&["x", "y"])), Some(("x", "y")));
    }

    #[test]
    fn any_other_history_shows_no_single_edit() {
        let before = ids(&["a", "b", "c", "d"]);
        // Another edit's entries too, with and without pruning.
        assert_eq!(
            delete_entries(&before, &ids(&["a", "b", "c", "d", "p", "q", "x", "y"])),
            None
        );
        assert_eq!(
            delete_entries(&before, &ids(&["c", "d", "p", "q", "x", "y"])),
            None
        );
        // One entry new, or none.
        assert_eq!(delete_entries(&before, &ids(&["b", "c", "d", "y"])), None);
        assert_eq!(delete_entries(&before, &before), None);
        // An entry gone from the middle is not pruning.
        assert_eq!(
            delete_entries(&before, &ids(&["a", "c", "d", "x", "y"])),
            None
        );
    }

    #[test]
    fn delete_checkpoint_handles_deduplicated_checkpoint() {
        let before = ids(&["a", "b", "c", "d"]);
        // Two new entries: checkpoint then save.
        assert_eq!(
            delete_checkpoint(&before, &ids(&["a", "b", "c", "d", "x", "y"])),
            Some("x")
        );
        // Deduplicated checkpoint: one new save entry, without and with pruning.
        assert_eq!(
            delete_checkpoint(&before, &ids(&["a", "b", "c", "d", "y"])),
            Some("d")
        );
        assert_eq!(
            delete_checkpoint(&before, &ids(&["b", "c", "d", "y"])),
            Some("d")
        );
        // Empty prior history cannot deduplicate a checkpoint.
        assert_eq!(delete_checkpoint(&[], &ids(&["y"])), None);
        // Nothing new, extra edits, or an entry gone from the middle are refused.
        assert_eq!(delete_checkpoint(&before, &before), None);
        assert_eq!(
            delete_checkpoint(&before, &ids(&["a", "b", "c", "d", "p", "q", "y"])),
            None
        );
        assert_eq!(
            delete_checkpoint(&before, &ids(&["a", "c", "d", "y"])),
            None
        );
    }
}

#[cfg(test)]
mod step_values_tests {
    use super::*;

    const UMAP_STEP_JSON: &str = r#"{
        "step": "project",
        "operator": "umap_project",
        "version": "1.0.0",
        "description": {
            "long_name": "umap_project",
            "summary": "Reduce numeric columns to a 2D map with UMAP.",
            "reads": [
                { "name": "input", "kind": "file", "required": true, "description": "Input Parquet." },
                { "name": "columns", "kind": "column", "list": true, "required": true, "description": "Columns to project." },
                { "name": "fit", "kind": "file", "required": false, "description": "Existing fit." }
            ],
            "writes": [
                { "name": "out", "kind": "file", "required": true, "description": "Output Parquet." },
                { "name": "fit", "kind": "file", "required": false, "description": "Saved fit." }
            ],
            "parameters": {
                "properties": {
                    "neighbors": {
                        "type": "integer",
                        "minimum": 2,
                        "default": 15,
                        "x-at-most": { "rows_of": "input", "minus": 1, "bounds_default": true },
                        "x-ends": ["local", "global"],
                        "description": "UMAP n_neighbors: low reads local structure, high reads global. At most one below the input's row count."
                    },
                    "min_dist": {
                        "type": "number",
                        "minimum": 0,
                        "exclusiveMaximum": 1,
                        "default": 0.1,
                        "x-ends": ["packed", "spread"],
                        "description": "UMAP min_dist: how tightly points may pack."
                    },
                    "metric": {
                        "type": "string",
                        "enum": ["euclidean", "cosine"],
                        "default": "euclidean",
                        "description": "How the distance between two rows is measured. Cosine suits L2-normalised vectors."
                    }
                }
            }
        },
        "roles": {
            "input": "build/in.parquet",
            "columns": ["x", "y"],
            "out": "maps/out.parquet",
            "fit": null
        },
        "values": {
            "neighbors": {
                "set": null,
                "in_force": 15,
                "bound": {
                    "at_most": 47,
                    "role": "input",
                    "path": "build/in.parquet",
                    "rows": 48,
                    "writer": "write_input",
                    "writer_stale": false,
                    "reason": null
                },
                "past_bound": null
            },
            "min_dist": {
                "set": null,
                "in_force": 0.1,
                "bound": null,
                "past_bound": null
            },
            "metric": {
                "set": "cosine",
                "in_force": "cosine",
                "bound": null,
                "past_bound": null
            }
        }
    }"#;

    #[test]
    fn a_umap_steps_values_read_from_arcs_answer() {
        let parsed = parse_step_values("project", UMAP_STEP_JSON).expect("answer parses");
        assert_eq!(parsed.step, "project");
        assert_eq!(parsed.operator, "umap_project");
        assert_eq!(
            parsed.summary,
            "Reduce numeric columns to a 2D map with UMAP."
        );

        let keys: Vec<&str> = parsed.values.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["neighbors", "min_dist", "metric"]);

        let neighbors = &parsed.values[0];
        assert_eq!(
            neighbors.sentence,
            "UMAP n_neighbors: low reads local structure, high reads global."
        );
        assert_eq!(
            neighbors.more.as_deref(),
            Some("At most one below the input's row count.")
        );
        assert_eq!(neighbors.set, None);
        assert_eq!(neighbors.in_force, Some(serde_json::json!(15)));
        assert_eq!(
            neighbors.range,
            Some(Range {
                lower: 2.0,
                upper: None,
                upper_exclusive: false,
            })
        );
        assert_eq!(
            neighbors.ends,
            Some(("local".to_string(), "global".to_string()))
        );
        assert_eq!(
            neighbors.bound,
            Some(Bound {
                at_most: Some(47),
                rows: Some(48),
                path: "build/in.parquet".to_string(),
                writer: Some("write_input".to_string()),
                writer_stale: Some(false),
                reason: None,
            })
        );
        assert_eq!(neighbors.past_bound, None);

        let min_dist = &parsed.values[1];
        assert_eq!(
            min_dist.sentence,
            "UMAP min_dist: how tightly points may pack."
        );
        assert_eq!(min_dist.more, None);
        assert_eq!(min_dist.set, None);
        assert_eq!(min_dist.in_force, Some(serde_json::json!(0.1)));
        assert_eq!(
            min_dist.range,
            Some(Range {
                lower: 0.0,
                upper: Some(1.0),
                upper_exclusive: true,
            })
        );
        assert!(min_dist.choices.is_empty());
        assert_eq!(
            min_dist.ends,
            Some(("packed".to_string(), "spread".to_string()))
        );
        assert_eq!(min_dist.bound, None);

        let metric = &parsed.values[2];
        assert_eq!(
            metric.sentence,
            "How the distance between two rows is measured."
        );
        assert_eq!(
            metric.more.as_deref(),
            Some("Cosine suits L2-normalised vectors.")
        );
        assert_eq!(metric.set, Some(serde_json::json!("cosine")));
        assert_eq!(metric.in_force, Some(serde_json::json!("cosine")));
        assert_eq!(metric.range, None);
        assert_eq!(metric.choices, ["euclidean", "cosine"]);
        assert_eq!(metric.ends, None);
        assert_eq!(metric.bound, None);
        assert_eq!(metric.past_bound, None);
    }

    #[test]
    fn fit_is_read_and_written_and_not_given() {
        let parsed = parse_step_values("project", UMAP_STEP_JSON).expect("answer parses");
        assert_eq!(
            parsed.reads,
            vec![
                RoleGiven {
                    name: "input".to_string(),
                    kind: "file".to_string(),
                    required: true,
                    given: Some(serde_json::json!("build/in.parquet")),
                },
                RoleGiven {
                    name: "columns".to_string(),
                    kind: "column".to_string(),
                    required: true,
                    given: Some(serde_json::json!(["x", "y"])),
                },
                RoleGiven {
                    name: "fit".to_string(),
                    kind: "file".to_string(),
                    required: false,
                    given: None,
                },
            ]
        );
        assert_eq!(
            parsed.writes,
            vec![
                RoleGiven {
                    name: "out".to_string(),
                    kind: "file".to_string(),
                    required: true,
                    given: Some(serde_json::json!("maps/out.parquet")),
                },
                RoleGiven {
                    name: "fit".to_string(),
                    kind: "file".to_string(),
                    required: false,
                    given: None,
                },
            ]
        );
    }

    #[test]
    fn bound_reads_undecided_writer_stale_and_past_bound() {
        let raw = r#"{
            "step": "project",
            "operator": "umap_project",
            "version": "1.0.0",
            "description": {
                "summary": "UMAP.",
                "reads": [],
                "writes": [],
                "parameters": {
                    "properties": {
                        "neighbors": {
                            "type": "integer",
                            "minimum": 2,
                            "description": "Count of neighbors, e.g. 15. Past-bound values are refused."
                        }
                    }
                }
            },
            "roles": {},
            "values": {
                "neighbors": {
                    "set": 48,
                    "in_force": 48,
                    "bound": {
                        "at_most": 47,
                        "role": "input",
                        "path": "build/in.parquet",
                        "rows": 48,
                        "writer": "write_input",
                        "writer_stale": null,
                        "reason": null
                    },
                    "past_bound": "neighbors is 48, at most 47 for 48 rows"
                }
            }
        }"#;
        let parsed = parse_step_values("project", raw).expect("answer parses");
        let neighbors = &parsed.values[0];
        assert_eq!(neighbors.sentence, "Count of neighbors, e.g. 15.");
        assert_eq!(
            neighbors.more.as_deref(),
            Some("Past-bound values are refused.")
        );
        assert_eq!(neighbors.bound.as_ref().and_then(|b| b.writer_stale), None);
        assert_eq!(
            neighbors.past_bound.as_deref(),
            Some("neighbors is 48, at most 47 for 48 rows")
        );
    }

    #[test]
    fn yaml_scalar_quotes_numbers_keywords_and_punctuation_while_keeping_plain_names_bare() {
        assert_eq!(yaml_scalar("check_housing_age"), "check_housing_age");
        assert_eq!(yaml_scalar("checks/check_x.sql"), "checks/check_x.sql");
        assert_eq!(yaml_scalar("2024"), "'2024'");
        assert_eq!(yaml_scalar("1.5"), "'1.5'");
        assert_eq!(yaml_scalar("0x10"), "'0x10'");
        assert_eq!(yaml_scalar("1e3"), "'1e3'");
        assert_eq!(yaml_scalar("2024-05-01"), "'2024-05-01'");
        assert_eq!(yaml_scalar("+1"), "'+1'");
        assert_eq!(yaml_scalar("-1"), "'-1'");
        assert_eq!(yaml_scalar(".inf"), "'.inf'");
        assert_eq!(yaml_scalar("true"), "'true'");
        assert_eq!(yaml_scalar("y"), "'y'");
        assert_eq!(yaml_scalar("n"), "'n'");
        assert_eq!(
            yaml_scalar("don't drop rows: check"),
            "'don''t drop rows: check'"
        );
        for raw in [
            "test -f a\ntest -f b",
            "a\tb\rc\\\"d",
            "line\u{2028}sep\u{0007}",
        ] {
            let encoded = yaml_scalar(raw);
            assert!(
                !encoded.contains('\n') && !encoded.contains('\r'),
                "single-line YAML scalar: {encoded:?}"
            );
            let decoded: String = serde_yaml::from_str(&encoded).expect("valid YAML scalar");
            assert_eq!(decoded, raw, "round-trips {encoded:?}");
        }
    }

    #[test]
    fn operator_description_parses_with_schema_roles_wraps_and_example() {
        let raw = r#"{
            "long_name": "parquet_export",
            "kind": "operator",
            "stage": "publish",
            "version": "1",
            "title": "Export to Parquet",
            "sentence": "Write a table or view to a Parquet file.",
            "aliases": [
                { "word": "write_parquet", "source": "Polars" },
                { "word": "Write Parquet" }
            ],
            "summary": "Write a table or view of the pipeline database to a Parquet file.",
            "reads": [
                { "name": "input", "kind": "table", "required": true, "description": "Table to export.", "list": false, "min_items": 0 }
            ],
            "writes": [
                { "name": "dest", "kind": "file", "required": true, "description": "Destination Parquet file.", "list": false, "min_items": 0 }
            ],
            "with_schema": {
                "type": "object",
                "required": ["input", "dest"],
                "properties": {
                    "input": { "type": "string", "description": "Table to export." },
                    "dest": { "type": "string", "description": "Destination Parquet file." },
                    "compression": { "type": "string", "enum": ["zstd", "snappy", "uncompressed"], "default": "zstd" }
                }
            },
            "wraps": [
                { "id": "duckdb", "name": "DuckDB", "url": "https://duckdb.org", "use": "COPY TO PARQUET" }
            ],
            "example": "op: parquet_export@1\nwith:\n  input: orders\n  dest: build/orders.parquet\n"
        }"#;
        let desc = OperatorDescription::parse(raw).expect("operator description parses");
        assert_eq!(desc.long_name, "parquet_export");
        assert_eq!(desc.kind, "operator");
        assert_eq!(desc.stage, "publish");
        assert_eq!(desc.version, "1");
        assert_eq!(desc.title, "Export to Parquet");
        assert_eq!(desc.sentence, "Write a table or view to a Parquet file.");
        assert_eq!(desc.aliases.len(), 2);
        assert_eq!(desc.reads.len(), 1);
        assert_eq!(desc.reads[0].name, "input");
        assert_eq!(desc.reads[0].kind, "table");
        assert!(desc.reads[0].required);
        assert_eq!(desc.writes.len(), 1);
        assert_eq!(desc.writes[0].name, "dest");
        assert_eq!(desc.writes[0].kind, "file");
        assert!(desc.with_schema.pointer("/properties/input").is_some());
        assert!(desc.with_schema.pointer("/properties/dest").is_some());
        assert!(desc
            .with_schema
            .pointer("/properties/compression")
            .is_some());
        assert_eq!(desc.wraps.len(), 1);
        assert_eq!(desc.wraps[0].id, "duckdb");
        assert_eq!(desc.wraps[0].use_text, "COPY TO PARQUET");
        assert!(desc.example.contains("parquet_export@1"));

        let sql_raw = r#"{"long_name":"filter-rows","kind":"operation","summary":"Keep rows."}"#;
        let err = OperatorDescription::parse(sql_raw)
            .expect_err("SQL operation must be refused by OperatorDescription::parse");
        assert!(err.contains("expected an operator description"), "{err}");
    }
}

#[cfg(test)]
mod recognise_deadline_tests {
    use super::*;

    const FILTER: &str = "select * from t where a > 1";
    const LATE: &str = "arc did not say what the statement is in time";

    /// A reading past its deadline is given up on, so the read that asked for
    /// it goes on.
    #[test]
    fn a_reading_past_its_deadline_is_given_up_on() {
        assert_eq!(
            recognise_until(FILTER, Duration::ZERO, || false),
            Err(LATE.to_string())
        );
    }

    /// A stop raised while arc is reading ends the reading there: it is asked
    /// for between parses, and what was read so far is not taken as an answer.
    #[test]
    fn a_stop_raised_part_way_ends_the_reading() {
        // Each `-` is a place the condition could end, so arc has many parses
        // to make before the whole condition reads as the statement.
        // They are inside a string, so the statement is long and not deeply nested.
        let sql = format!("select * from t where note <> '{}'", "-".repeat(50));
        assert!(matches!(recognise(&sql), Ok(Recognised::FilterRows { .. })));
        let asked = std::cell::Cell::new(0);
        let answer = recognise_until(&sql, RECOGNISE_DEADLINE, || {
            asked.set(asked.get() + 1);
            asked.get() > 5
        });
        assert_eq!(answer, Err(LATE.to_string()));
        assert!(asked.get() < 20, "asked {} times", asked.get());
    }
}
